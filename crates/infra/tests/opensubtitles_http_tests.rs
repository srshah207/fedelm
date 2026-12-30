//! WHAT: `wiremock` tests for `OpenSubtitlesHttpAdapter` security, auth, search, and CDN isolation.
//! WHY:  Guarantees zero-credit key check, SSRF host blocking, no 401 retry, and zero header leaks.
//! FLOW: Local `wiremock` servers -> `OpenSubtitlesHttpAdapter` -> Strict header/behavior asserts.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use app_domain::ports::SubtitleProviderPort;
use app_domain::subtitle::{SubtitleLanguage, SubtitleSearchQuery};
use app_infra::opensubtitles_http::OpenSubtitlesHttpAdapter;
use secrecy::SecretString;
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

#[tokio::test]
async fn test_connection_api_key_only_hits_infos_languages_with_zero_download_cost() {
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/infos/languages"))
        .and(header("api-key", "test-api-key-placeholder"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{ "language_code": "en", "language_name": "English" }]
        })))
        .expect(1)
        .mount(&api)
        .await;

    let adapter =
        OpenSubtitlesHttpAdapter::with_base_url_for_test(&format!("{}/api/v1", api.uri()))
            .expect("adapter");
    let status = adapter
        .test_connection(
            &SecretString::from("test-api-key-placeholder".to_owned()),
            None,
            None,
        )
        .await
        .expect("test ok");
    assert!(status.ok);
    assert!(status.remaining_quota.is_none());
}

#[tokio::test]
async fn login_rejects_unsafe_base_url_and_never_retries_on_401() {
    let api = MockServer::start().await;
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = Arc::clone(&hits);
    Mock::given(method("POST"))
        .and(path("/api/v1/login"))
        .respond_with(move |_: &Request| {
            hits_c.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(401).set_body_json(json!({ "message": "Invalid credentials" }))
        })
        .mount(&api)
        .await;

    let adapter =
        OpenSubtitlesHttpAdapter::with_base_url_for_test(&format!("{}/api/v1", api.uri()))
            .expect("adapter");
    let err = adapter
        .test_connection(
            &SecretString::from("test-api-key-placeholder".to_owned()),
            Some("demo".to_owned()),
            Some(SecretString::from("bad-pass".to_owned())),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("401") || err.to_string().to_lowercase().contains("auth"));
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "must never auto-retry 401 login"
    );

    // SSRF host rejection.
    api.reset().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/login"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "token": "FAKE_JWT",
            "base_url": "evil.example.test",
            "user": { "remaining_downloads": 18, "allowed_downloads": 20 }
        })))
        .mount(&api)
        .await;
    let ssrf_err = adapter
        .test_connection(
            &SecretString::from("test-api-key-placeholder".to_owned()),
            Some("demo".to_owned()),
            Some(SecretString::from("demo-pass".to_owned())),
        )
        .await
        .unwrap_err();
    assert!(
        ssrf_err.to_string().contains("evil.example.test")
            || ssrf_err.to_string().to_lowercase().contains("host")
    );
}

#[tokio::test]
async fn search_sends_api_key_and_user_agent_and_parses_candidates() {
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/subtitles"))
        .and(header("api-key", "test-api-key-placeholder"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": [{
                "attributes": {
                    "language": "en",
                    "release": "Show.S01E02.1080p",
                    "moviehash_match": true,
                    "from_trusted": true,
                    "machine_translated": false,
                    "ai_translated": false,
                    "hearing_impaired": false,
                    "ratings": 8.5,
                    "download_count": 1200,
                    "feature_details": { "season_number": 1, "episode_number": 2 },
                    "files": [{ "file_id": 9991, "file_name": "show.srt" }]
                }
            }]
        })))
        .mount(&api)
        .await;

    let adapter =
        OpenSubtitlesHttpAdapter::with_base_url_for_test(&format!("{}/api/v1", api.uri()))
            .expect("adapter");
    let res = adapter
        .search(
            &SecretString::from("test-api-key-placeholder".to_owned()),
            None,
            None,
            SubtitleSearchQuery {
                moviehash: Some("0000000000020000".to_owned()),
                moviebytesize: Some(131_072),
                imdb_id: None,
                tmdb_id: None,
                title: Some("Show".to_owned()),
                year: Some(2024),
                is_episode: true,
                season_number: Some(1),
                episode_number: Some(2),
                languages: vec![SubtitleLanguage::parse("eng").expect("lang")],
                exclude_hearing_impaired: false,
                exclude_machine_translated: true,
            },
        )
        .await
        .expect("search ok");
    assert_eq!(res.len(), 1);
    assert_eq!(res[0].file_id, 9991);
    assert!(res[0].moviehash_match);
    assert!(res[0].from_trusted);

    let received = api.received_requests().await.expect("reqs");
    let ua = received[0]
        .headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert_eq!(
        ua,
        format!("Fedelm v{}", env!("CARGO_PKG_VERSION")),
        "unexpected User-Agent: {ua}"
    );
}

#[tokio::test]
async fn download_subtitle_strips_credentials_when_fetching_cdn_link() {
    let api = MockServer::start().await;
    let cdn = MockServer::start().await;
    let srt_body = "1\n00:00:00,100 --> 00:00:00,900\nHello world\n";
    let cdn_link = format!("{}/signed/sub.srt", cdn.uri());

    Mock::given(method("POST"))
        .and(path("/api/v1/download"))
        .and(header("api-key", "test-api-key-placeholder"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "link": cdn_link,
            "file_name": "hello.srt",
            "remaining": 17,
            "reset_time": "2026-12-30T00:00:00Z"
        })))
        .mount(&api)
        .await;

    Mock::given(method("GET"))
        .and(path("/signed/sub.srt"))
        .respond_with(ResponseTemplate::new(200).set_body_string(srt_body))
        .expect(1)
        .mount(&cdn)
        .await;

    let adapter =
        OpenSubtitlesHttpAdapter::with_base_url_for_test(&format!("{}/api/v1", api.uri()))
            .expect("adapter");
    let dl = adapter
        .download_subtitle(
            &SecretString::from("test-api-key-placeholder".to_owned()),
            None,
            None,
            9991,
        )
        .await
        .expect("download ok");
    assert_eq!(dl.bytes, srt_body.as_bytes());
    assert_eq!(dl.remaining_quota, Some(17));
    assert_eq!(dl.file_name.as_deref(), Some("hello.srt"));

    let cdn_reqs = cdn.received_requests().await.expect("cdn reqs");
    assert!(
        cdn_reqs[0].headers.get("api-key").is_none(),
        "Api-Key leaked to CDN!"
    );
    assert!(
        cdn_reqs[0].headers.get("authorization").is_none(),
        "Authorization leaked to CDN!"
    );
}

#[tokio::test]
async fn download_subtitle_maps_406_and_429_cleanly() {
    let api = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/download"))
        .respond_with(ResponseTemplate::new(406).set_body_json(json!({
            "message": "quota exceeded"
        })))
        .mount(&api)
        .await;

    let adapter =
        OpenSubtitlesHttpAdapter::with_base_url_for_test(&format!("{}/api/v1", api.uri()))
            .expect("adapter");
    let err406 = adapter
        .download_subtitle(
            &SecretString::from("test-api-key-placeholder".to_owned()),
            None,
            None,
            1,
        )
        .await
        .unwrap_err();
    assert!(
        err406.to_string().contains("406") || err406.to_string().to_lowercase().contains("quota")
    );

    api.reset().await;
    Mock::given(method("POST"))
        .and(path("/api/v1/download"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "5"))
        .mount(&api)
        .await;
    let err429 = adapter
        .download_subtitle(
            &SecretString::from("test-api-key-placeholder".to_owned()),
            None,
            None,
            1,
        )
        .await
        .unwrap_err();
    assert!(err429.to_string().contains("429"));
}
