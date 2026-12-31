//! WHAT: Tests for VOD sorting, secret-safe provider debug output, and port object safety.
//! WHY:  Ensures deterministic catalog ordering, zero secret leaks, and mockable DI traits.
//! FLOW: Domain structs & port traits -> Sort/Debug/object-safety assertions.

use std::sync::Arc;

use app_domain::ports::{
    MediaDownloaderPort, MuxerPort, ProviderStorePort, SecretStorePort, StalkerPortalPort,
};
use app_domain::provider::{ProviderDraft, SecretBackend};
use app_domain::value_objects::{MacAddress, PortalUrl, QualityHeight};
use app_domain::vod::{sort_vod_items, SortDirection, SortField, SortSpec, VodItem, VodKind};
use secrecy::SecretString;

fn item(
    id: &str,
    name: &str,
    year: Option<u16>,
    rating: Option<f32>,
    added: Option<&str>,
) -> VodItem {
    VodItem {
        id: id.to_owned(),
        name: name.to_owned(),
        kind: VodKind::Series,
        year,
        rating,
        genres: vec![],
        director: None,
        actors: vec![],
        description: None,
        poster_url: None,
        added_at: added.map(ToOwned::to_owned),
        cmd: Some(format!("/media/file_{id}.mpg")),
        legacy_series_episodes: vec![],
        imdb_id: None,
        tmdb_id: None,
    }
}

#[test]
fn sort_vod_items_handles_all_fields_and_case_insensitive_tie_break() {
    let mut items = vec![
        item("1", "beta", Some(2020), Some(7.5), Some("2026-01-01")),
        item("2", "Alpha", Some(2020), Some(9.0), Some("2026-03-01")),
        item("3", "gamma", Some(2023), Some(7.5), Some("2026-02-01")),
    ];

    sort_vod_items(
        &mut items,
        SortSpec {
            field: SortField::Year,
            direction: SortDirection::Asc,
        },
    );
    assert_eq!(
        items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec!["2", "1", "3"]
    );

    sort_vod_items(
        &mut items,
        SortSpec {
            field: SortField::Rating,
            direction: SortDirection::Desc,
        },
    );
    assert_eq!(
        items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec!["2", "1", "3"]
    );

    sort_vod_items(
        &mut items,
        SortSpec {
            field: SortField::Added,
            direction: SortDirection::Desc,
        },
    );
    assert_eq!(
        items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec!["2", "3", "1"]
    );

    sort_vod_items(
        &mut items,
        SortSpec {
            field: SortField::Name,
            direction: SortDirection::Asc,
        },
    );
    assert_eq!(
        items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec!["2", "1", "3"]
    );
}

#[test]
fn provider_draft_redacts_secrets_in_debug() {
    let draft = ProviderDraft {
        name: "Test Portal".to_owned(),
        portal_url: PortalUrl::parse("https://portal.example.test/server/load.php", false).unwrap(),
        allow_insecure_http: false,
        secret_backend: SecretBackend::Memory,
        mac: MacAddress::parse("00:1A:79:00:00:01").unwrap(),
        portal_username: Some("demo_user".to_owned()),
        portal_password: Some(SecretString::from("super-secret-pass")),
        default_language: Some("English".to_owned()),
        default_quality: QualityHeight::new(1080).unwrap(),
        default_output_dir: None,
        max_connections: 8,
        max_concurrent_jobs: 2,
        chunk_size_mb: 4,
        device_profile: app_domain::device_profile::DeviceProfile::default(),
        device_secrets: app_domain::device_profile::DeviceSecrets::default(),
    };
    let debug = format!("{draft:?}");
    assert!(!debug.contains("1A:79"));
    assert!(!debug.contains("super-secret-pass"));
    assert!(debug.contains("Test Portal"));
}

#[test]
fn all_domain_ports_are_object_safe() {
    #[allow(clippy::too_many_arguments)]
    fn assert_object_safe(
        _: Option<Arc<dyn StalkerPortalPort>>,
        _: Option<Arc<dyn ProviderStorePort>>,
        _: Option<Arc<dyn SecretStorePort>>,
        _: Option<Arc<dyn MediaDownloaderPort>>,
        _: Option<Arc<dyn MuxerPort>>,
        _: Option<Arc<dyn app_domain::ports::SubtitleProviderPort>>,
        _: Option<Arc<dyn app_domain::ports::SettingsStorePort>>,
        _: Option<Arc<dyn app_domain::ports::SubtitleFetcherPort>>,
    ) {
    }
    assert_object_safe(None, None, None, None, None, None, None, None);
}

#[test]
fn parse_vod_item_resolves_relative_and_alternate_poster_fields() {
    use app_domain::vod::parse_vod_item_value_with_base;
    use serde_json::json;

    let base = PortalUrl::parse("https://portal.example.test/server/load.php", false).unwrap();

    let rel = json!({
        "id": 1,
        "name": "Relative Poster",
        "screenshot_uri": "/stalker_portal/screenshots/12/34.jpg"
    });
    assert_eq!(
        parse_vod_item_value_with_base(&rel, Some(&base))
            .unwrap()
            .poster_url
            .unwrap()
            .as_str(),
        "https://portal.example.test/stalker_portal/screenshots/12/34.jpg"
    );

    let proto_rel = json!({
        "id": 2,
        "name": "Proto Rel",
        "pic": "//cdn.example.test/pic.jpg"
    });
    assert_eq!(
        parse_vod_item_value_with_base(&proto_rel, Some(&base))
            .unwrap()
            .poster_url
            .unwrap()
            .as_str(),
        "https://cdn.example.test/pic.jpg"
    );

    for key in ["screenshot", "poster", "poster_uri", "cover", "logo"] {
        let val = json!({
            "id": 3,
            "name": "Alt",
            key: "https://cdn.example.test/alt.webp"
        });
        assert_eq!(
            parse_vod_item_value_with_base(&val, Some(&base))
                .unwrap()
                .poster_url
                .unwrap()
                .as_str(),
            "https://cdn.example.test/alt.webp",
            "failed for key {key}"
        );
    }

    let unsafe_url = json!({
        "id": 4,
        "name": "Bad Scheme",
        "screenshot_uri": "javascript:alert(1)"
    });
    assert!(parse_vod_item_value_with_base(&unsafe_url, Some(&base))
        .unwrap()
        .poster_url
        .is_none());
}
