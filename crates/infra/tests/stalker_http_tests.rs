//! WHAT: `wiremock` integration tests for the full Stalker HTTP portal adapter.
//! WHY:  Verifies login, single-flight 401 reauth, catalog hierarchy, encoding, and errors.
//! FLOW: Local `wiremock` portal -> `StalkerHttpAdapter` -> Domain outcomes or typed errors.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use app_domain::error::DomainError;
use app_domain::ports::StalkerPortalPort;
use app_domain::value_objects::{MacAddress, PortalUrl};
use app_domain::vod::{CatalogQuery, MediaFile, VodKind};
use app_infra::stalker_http::StalkerHttpAdapter;
use secrecy::SecretString;
use serde_json::json;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn adapter_for(server: &MockServer) -> StalkerHttpAdapter {
    let url = PortalUrl::parse(&format!("{}/server/load.php", server.uri()), true)
        .expect("valid mock portal URL");
    let mac = MacAddress::parse("00:1A:79:00:00:01").expect("valid dummy MAC");
    StalkerHttpAdapter::new(url, mac).expect("adapter builds")
}

#[tokio::test]
async fn cookie_only_portal_succeeds_without_handshake() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/server/load.php"))
        .and(query_param("type", "itv"))
        .and(query_param("action", "get_genres"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"js": [{"id": "1", "title": "All"}]})),
        )
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    let info = adapter.handshake().await.unwrap();
    assert!(info.cookie_only);
    assert!(!info.token_present);
}

#[tokio::test]
async fn full_mag250_handshake_and_profile_succeed() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(query_param("action", "get_genres"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Authorization failed"))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(query_param("type", "stb"))
        .and(query_param("action", "handshake"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({"js": {"token": "tok-demo-1"}})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(query_param("type", "stb"))
        .and(query_param("action", "get_profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"js": {"status": "0"}})))
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    let hs = adapter.handshake().await.unwrap();
    assert!(!hs.cookie_only);
    assert!(hs.token_present);
    assert!(
        !adapter
            .verify_profile(None, None)
            .await
            .unwrap()
            .requires_second_step
    );
}

#[tokio::test]
async fn two_step_auth_completes_when_credentials_supplied() {
    let server = MockServer::start().await;
    Mock::given(query_param("action", "get_profile"))
        .and(query_param("auth_second_step", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"js": {"status": "2"}})))
        .mount(&server)
        .await;
    Mock::given(query_param("action", "do_auth"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"js": true})))
        .mount(&server)
        .await;
    Mock::given(query_param("action", "get_profile"))
        .and(query_param("auth_second_step", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"js": {"status": "0"}})))
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    assert_eq!(
        adapter.verify_profile(None, None).await.unwrap_err(),
        DomainError::RequiresAccountAuth
    );
    assert!(
        adapter
            .verify_profile(
                Some("demo_user".to_owned()),
                Some(SecretString::from("demo_pass".to_owned())),
            )
            .await
            .unwrap()
            .requires_second_step
    );
}

#[tokio::test]
async fn portal_redirect_is_blocked() {
    let server = MockServer::start().await;
    Mock::given(path("/server/load.php"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("Location", "https://evil.example.test/"),
        )
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    assert_eq!(
        adapter.probe_reachability().await.unwrap_err(),
        DomainError::PortalRedirected { status: 302 }
    );
}

#[tokio::test]
async fn blocked_profile_and_authorization_failed_map_cleanly() {
    let server = MockServer::start().await;
    Mock::given(query_param("action", "get_profile"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"js": {"block_msg": "Account expired"}})),
        )
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    assert!(matches!(
        adapter.verify_profile(None, None).await,
        Err(DomainError::ProfileRefused(msg)) if msg.contains("Account expired")
    ));

    let unauth_server = MockServer::start().await;
    Mock::given(query_param("action", "get_genres"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Authorization failed"))
        .mount(&unauth_server)
        .await;
    Mock::given(query_param("action", "handshake"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Authorization failed"))
        .mount(&unauth_server)
        .await;

    assert_eq!(
        adapter_for(&unauth_server).handshake().await.unwrap_err(),
        DomainError::Unauthorized
    );
}

struct AuthOnceResponder {
    valid_token: String,
}

impl Respond for AuthOnceResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let auth = request
            .headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if auth == format!("Bearer {}", self.valid_token) {
            ResponseTemplate::new(200)
                .set_body_json(json!({"js": [{"id": "1", "title": "Drama", "alias": "drama"}]}))
        } else {
            ResponseTemplate::new(401).set_body_string("Unauthorized")
        }
    }
}

#[tokio::test]
async fn reauth_single_flight_retries_once_on_401() {
    let server = MockServer::start().await;
    let handshake_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&handshake_hits);

    Mock::given(query_param("action", "get_genres"))
        .respond_with(ResponseTemplate::new(200).set_body_string("Authorization failed"))
        .mount(&server)
        .await;
    Mock::given(query_param("action", "handshake"))
        .respond_with(move |_: &Request| {
            hits_clone.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200)
                .set_delay(std::time::Duration::from_millis(30))
                .set_body_json(json!({"js": {"token": "fresh-tok"}}))
        })
        .mount(&server)
        .await;
    Mock::given(query_param("action", "get_profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"js": {"status": "0"}})))
        .mount(&server)
        .await;
    Mock::given(query_param("action", "get_categories"))
        .respond_with(AuthOnceResponder {
            valid_token: "fresh-tok".to_owned(),
        })
        .mount(&server)
        .await;

    let adapter = Arc::new(adapter_for(&server));
    let a1 = Arc::clone(&adapter);
    let a2 = Arc::clone(&adapter);
    let (r1, r2) = tokio::join!(a1.list_categories(), a2.list_categories());

    assert_eq!(r1.unwrap()[0].title, "Drama");
    assert_eq!(r2.unwrap()[0].title, "Drama");
    assert_eq!(handshake_hits.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn get_catalog_page_parses_series_movies_and_has_more() {
    let server = MockServer::start().await;
    Mock::given(query_param("type", "vod"))
        .and(query_param("action", "get_ordered_list"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {
                "total_items": "42",
                "max_page_items": 10,
                "data": [
                    {
                        "id": 7,
                        "name": "Example Movie",
                        "cmd": "/media/file_7.mpg",
                        "is_series": "0",
                        "year": "2024",
                        "rating_imdb": "8.1"
                    },
                    {
                        "id": 8,
                        "name": "Example Series",
                        "is_series": "1",
                        "year": "2025",
                        "rating_kinopoisk": "9.0"
                    }
                ]
            }
        })))
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    let page = adapter
        .get_catalog_page(CatalogQuery {
            page: 1,
            page_size: 10,
            ..CatalogQuery::default()
        })
        .await
        .unwrap();
    assert_eq!(page.total_items, 42);
    assert!(page.has_more);
    assert_eq!(page.items[0].kind, VodKind::Movie);
    assert_eq!(page.items[1].kind, VodKind::Series);
}

#[tokio::test]
async fn list_seasons_episodes_files_filters_and_detects_duplicates() {
    let server = MockServer::start().await;
    Mock::given(query_param("movie_id", "10"))
        .and(query_param("season_id", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {
                "total_items": 2,
                "data": [
                    {"id": "s2", "name": "Season 2", "season_number": "2", "is_season": "1"},
                    {"id": "s1", "name": "Season 1", "season_number": "1", "is_season": "1"}
                ]
            }
        })))
        .mount(&server)
        .await;
    Mock::given(query_param("movie_id", "10"))
        .and(query_param("season_id", "s1"))
        .and(query_param("episode_id", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {
                "total_items": 2,
                "data": [
                    {"id": "e1", "name": "Ep 1", "series_number": "1", "is_episode": "1", "cmd": "/e1"},
                    {"id": "e2", "name": "Ep 1 dup", "series_number": "1", "is_episode": "1", "cmd": "/e2"}
                ]
            }
        })))
        .mount(&server)
        .await;
    Mock::given(query_param("movie_id", "10"))
        .and(query_param("season_id", "s1"))
        .and(query_param("episode_id", "e1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {
                "total_items": 2,
                "data": [
                    {"id": "f1", "video_id": "10", "series_id": "e1", "name": "Show.Hindi.1080p", "cmd": "", "protocol": "custom", "is_file": "1", "file_type": "video"},
                    {"id": "sub1", "video_id": "10", "series_id": "e1", "name": "sub.srt", "cmd": "", "protocol": "custom", "is_file": "1", "file_type": "subtitle"}
                ]
            }
        })))
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    let seasons = adapter.list_seasons("10".to_owned()).await.unwrap();
    assert_eq!(
        seasons.iter().map(|s| s.number).collect::<Vec<_>>(),
        vec![1, 2]
    );

    assert_eq!(
        adapter
            .list_episodes("10".to_owned(), "s1".to_owned())
            .await
            .unwrap_err(),
        DomainError::DuplicateEpisode(1)
    );

    let files = adapter
        .list_files("10".to_owned(), "s1".to_owned(), "e1".to_owned())
        .await
        .unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].name, "Show.Hindi.1080p");
}

#[tokio::test]
async fn create_link_preserves_cmd_percent_encoding_and_resolves_url() {
    let server = MockServer::start().await;
    Mock::given(query_param("action", "create_link"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {"cmd": "ffmpeg /media/file_99.mpg?token=abc"}
        })))
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    let source = MediaFile {
        id: "99".to_owned(),
        video_id: "10".to_owned(),
        series_id: "e1".to_owned(),
        name: "Test.1080p".to_owned(),
        cmd: "/media/file_99.mpg?sig=a%20b+c:d".to_owned(),
        protocol: "http".to_owned(),
        quality: None,
    };
    let resolved = adapter.create_link(source, 1).await.unwrap();
    assert_eq!(
        resolved.as_str(),
        format!("{}/media/file_99.mpg?token=abc", server.uri())
    );

    let reqs = server.received_requests().await.unwrap();
    let raw_query = reqs[0].url.query().unwrap_or("");
    assert!(
        raw_query.contains("sig=a%20b+c:d"),
        "got query: {raw_query}"
    );
    assert!(!raw_query.contains("%2520"), "double-encoded: {raw_query}");
}

#[tokio::test]
async fn fetch_all_rows_rejects_stalled_pagination() {
    let server = MockServer::start().await;
    Mock::given(query_param("action", "get_ordered_list"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {
                "total_items": 5,
                "data": [
                    {"id": "s1", "name": "Season 1", "season_number": "1", "is_season": "1"}
                ]
            }
        })))
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    assert!(matches!(
        adapter.list_seasons("10".to_owned()).await,
        Err(DomainError::IncompleteCatalog(_))
    ));
}

fn build_custom_mag254_identity() -> (
    app_domain::device_profile::DeviceProfile,
    app_domain::device_profile::DeviceSecrets,
) {
    use app_domain::device_profile::{DevicePreset, DeviceProfile, DeviceSecrets};
    use app_domain::value_objects::MediaUrl;
    use secrecy::SecretString;

    let profile = DeviceProfile {
        preset: DevicePreset::Mag254,
        stb_type: Some("MAG254".to_owned()),
        portal_user_agent: Some("CustomPortalUA/1.0".to_owned()),
        x_user_agent: Some("Model: MAG254; Link: Ethernet".to_owned()),
        media_user_agent: Some("CustomMediaUA/2.0".to_owned()),
        firmware_ver: Some("FW-254-TEST".to_owned()),
        hw_version: Some("HW-1".to_owned()),
        hw_version_2: Some("HW-2".to_owned()),
        image_version: Some("220".to_owned()),
        api_signature: Some("263".to_owned()),
        stb_lang: Some("en_US".to_owned()),
        timezone: Some("America/New_York".to_owned()),
        client_type: Some("STB".to_owned()),
        num_banks: Some("2".to_owned()),
        video_out: Some("hdmi".to_owned()),
        hd: true,
        media_referer: Some(
            MediaUrl::parse("https://ref.example.test/player").expect("valid referer URL"),
        ),
    };
    let secrets = DeviceSecrets {
        serial_number: Some(SecretString::from("FAKE123456789".to_owned())),
        device_id: Some(SecretString::from("a".repeat(64))),
        device_id2: Some(SecretString::from("b".repeat(64))),
        signature: Some(SecretString::from("c".repeat(64))),
    };
    (profile, secrets)
}

#[tokio::test]
async fn custom_mag254_identity_headers_profile_metrics_and_media_referer() {
    use app_domain::value_objects::MediaUrl;

    let server = MockServer::start().await;
    Mock::given(query_param("action", "get_profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "js": { "id": 1 } })))
        .mount(&server)
        .await;
    Mock::given(query_param("action", "media_check"))
        .respond_with(ResponseTemplate::new(200).set_body_string("ok"))
        .mount(&server)
        .await;

    let portal_url = PortalUrl::parse(&format!("{}/server/load.php", server.uri()), true).unwrap();
    let mac = MacAddress::parse("00:1A:79:00:00:01").unwrap();
    let (profile, secrets) = build_custom_mag254_identity();

    let adapter = StalkerHttpAdapter::with_identity(portal_url, mac, profile, secrets).unwrap();
    let _ = adapter.verify_profile(None, None).await.unwrap();

    let media_url = MediaUrl::parse(&format!(
        "{}/server/load.php?action=media_check",
        server.uri()
    ))
    .unwrap();
    let _ = adapter
        .media_client_for(&media_url)
        .get(media_url.as_str())
        .send()
        .await
        .unwrap();

    let reqs = server.received_requests().await.unwrap();
    let prof_req = reqs
        .iter()
        .find(|r| r.url.query().unwrap_or("").contains("get_profile"))
        .unwrap();
    assert_eq!(
        prof_req
            .headers
            .get("user-agent")
            .unwrap()
            .to_str()
            .unwrap(),
        "CustomPortalUA/1.0"
    );
    assert_eq!(
        prof_req
            .headers
            .get("x-user-agent")
            .unwrap()
            .to_str()
            .unwrap(),
        "Model: MAG254; Link: Ethernet"
    );
    let cookie = prof_req.headers.get("cookie").unwrap().to_str().unwrap();
    assert!(cookie.contains("stb_lang=en_US"), "cookie: {cookie}");
    assert!(
        cookie.contains("timezone=America/New_York"),
        "cookie: {cookie}"
    );

    let q = prof_req.url.query().unwrap();
    for expected in [
        "stb_type=MAG254",
        "sn=FAKE123456789",
        &format!("device_id={}", "a".repeat(64)),
        &format!("device_id2={}", "b".repeat(64)),
        &format!("signature={}", "c".repeat(64)),
        "hw_version_2=HW-2",
        "api_signature=263",
    ] {
        assert!(q.contains(expected), "missing {expected} in {q}");
    }

    let media_req = reqs
        .iter()
        .find(|r| r.url.query().unwrap_or("").contains("media_check"))
        .unwrap();
    assert_eq!(
        media_req
            .headers
            .get("user-agent")
            .unwrap()
            .to_str()
            .unwrap(),
        "CustomMediaUA/2.0"
    );
    assert_eq!(
        media_req.headers.get("referer").unwrap().to_str().unwrap(),
        "https://ref.example.test/player"
    );
    assert!(media_req.headers.get("cookie").is_none());
    assert!(media_req.headers.get("authorization").is_none());
}

#[tokio::test]
async fn unset_optional_identity_fields_are_omitted_from_get_profile() {
    let server = MockServer::start().await;
    Mock::given(query_param("action", "get_profile"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "js": { "id": 1 } })))
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    let _ = adapter.verify_profile(None, None).await.unwrap();

    let reqs = server.received_requests().await.unwrap();
    let q = reqs[0].url.query().unwrap();
    for forbidden in [
        "sn=",
        "device_id=",
        "device_id2=",
        "signature=",
        "hw_version_2=",
        "api_signature=",
    ] {
        assert!(!q.contains(forbidden), "unexpected {forbidden} in {q}");
    }
}

struct ClampedEpisodesResponder {
    total: u64,
    server_page_size: u64,
}

impl wiremock::Respond for ClampedEpisodesResponder {
    fn respond(&self, req: &wiremock::Request) -> ResponseTemplate {
        let page = req
            .url
            .query_pairs()
            .find(|(k, _)| k == "p")
            .and_then(|(_, v)| v.parse::<u64>().ok())
            .unwrap_or(1);
        let start = (page - 1) * self.server_page_size + 1;
        let end = (start + self.server_page_size - 1).min(self.total);
        let data: Vec<_> = if start > self.total {
            Vec::new()
        } else {
            (start..=end)
                .map(|n| {
                    json!({
                        "id": format!("e{n}"),
                        "name": format!("Episode {n}"),
                        "series_number": n.to_string(),
                        "is_episode": "1",
                        "cmd": format!("/e{n}")
                    })
                })
                .collect()
        };
        ResponseTemplate::new(200)
            .set_delay(std::time::Duration::from_millis(10))
            .set_body_json(json!({
                "js": {
                    "total_items": self.total,
                    "max_page_items": self.server_page_size,
                    "data": data
                }
            }))
    }
}

#[tokio::test]
async fn list_episodes_requests_max_page_items_and_loads_over_700_items() {
    let server = MockServer::start().await;
    Mock::given(query_param("action", "get_ordered_list"))
        .respond_with(ClampedEpisodesResponder {
            total: 800,
            server_page_size: 14,
        })
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    let episodes = adapter
        .list_episodes("24344".to_owned(), "s1".to_owned())
        .await
        .expect("loads all 800 episodes past old 50-page cap");

    assert_eq!(episodes.len(), 800);
    assert_eq!(episodes[0].number, 1);
    assert_eq!(episodes[799].number, 800);

    let reqs = server.received_requests().await.unwrap();
    let first_q = reqs[0].url.query().unwrap_or("");
    assert!(
        first_q.contains("max_page_items=100"),
        "expected max_page_items=100 in {first_q}"
    );
}

#[tokio::test]
async fn get_catalog_page_uses_server_max_page_items_for_has_more() {
    let server = MockServer::start().await;
    Mock::given(query_param("type", "vod"))
        .and(query_param("action", "get_ordered_list"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {
                "total_items": 218,
                "max_page_items": 14,
                "data": [
                    {"id": 1, "name": "Item 1", "is_series": "0", "cmd": "/1"}
                ]
            }
        })))
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    let page = adapter
        .get_catalog_page(CatalogQuery {
            page: 6,
            page_size: 50,
            ..CatalogQuery::default()
        })
        .await
        .unwrap();

    // 5 * 14 + 1 = 71 < 218 (old code used 5 * 50 + 1 = 251 >= 218 and returned false).
    assert!(page.has_more);
}

#[tokio::test]
async fn get_catalog_page_resolves_relative_screenshot_uri() {
    let server = MockServer::start().await;
    Mock::given(query_param("type", "vod"))
        .and(query_param("action", "get_ordered_list"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "js": {
                "total_items": 1,
                "max_page_items": 14,
                "data": [
                    {
                        "id": 10,
                        "name": "Poster Movie",
                        "is_series": "0",
                        "cmd": "/10",
                        "screenshot_uri": "/stalker_portal/screenshots/42.jpg"
                    }
                ]
            }
        })))
        .mount(&server)
        .await;

    let adapter = adapter_for(&server);
    let page = adapter
        .get_catalog_page(CatalogQuery::default())
        .await
        .unwrap();

    assert_eq!(
        page.items[0].poster_url.as_ref().unwrap().as_str(),
        format!("{}/stalker_portal/screenshots/42.jpg", server.uri())
    );
}
