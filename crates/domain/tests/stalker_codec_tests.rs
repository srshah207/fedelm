//! WHAT: Tests for Stalker query encoding, link resolution, and mixed-type JSON helpers.
//! WHY:  Prevents double-encoding traps, SSRF/scheme bypasses, and PHP JSON chaos crashes.
//! FLOW: Portal params/JSON payloads -> Codec helpers -> Encoded URLs or typed values.

use app_domain::stalker_codec::{
    encode_stalker_query, resolve_create_link_url, resolve_custom_cmd, serde_stalker,
};
use app_domain::value_objects::PortalUrl;
use rstest::rstest;
use serde::Deserialize;

#[test]
fn encode_stalker_query_preserves_cmd_delimiters_only() {
    let encoded = encode_stalker_query(&[
        ("type", "vod"),
        ("action", "create_link"),
        ("cmd", "/media/file_123.mpg?a=1&b=2%20ok+x:y"),
        ("note", "hello world/a:b?c=d%e+f"),
    ]);

    assert!(encoded.contains("cmd=/media/file_123.mpg?a=1%26b=2%20ok+x:y"));
    assert!(encoded.contains("note=hello%20world%2Fa%3Ab%3Fc%3Dd%25e%2Bf"));
    assert!(encoded.starts_with("type=vod&action=create_link&"));
}

#[rstest]
#[case(
    "ffmpeg https://media.example.test/v/1.m3u8",
    "https://media.example.test/v/1.m3u8"
)]
#[case(
    "FFRT3 http://media.example.test/v/2.mpg",
    "http://media.example.test/v/2.mpg"
)]
#[case(
    "Auto https://media.example.test/v/3.mp4",
    "https://media.example.test/v/3.mp4"
)]
#[case("/media/file_42.mpg", "https://portal.example.test/media/file_42.mpg")]
#[case(
    "?token=abc123",
    "https://portal.example.test/media/file_42.mpg?token=abc123"
)]
fn resolve_create_link_url_handles_stalker_prefixes_and_relative_forms(
    #[case] returned_cmd: &str,
    #[case] expected: &str,
) {
    let portal = PortalUrl::parse("https://portal.example.test/server/load.php", false).unwrap();
    let resolved = resolve_create_link_url(&portal, "/media/file_42.mpg", returned_cmd).unwrap();
    assert_eq!(resolved.as_str(), expected);
}

#[test]
fn resolve_create_link_url_rejects_disallowed_schemes() {
    let portal = PortalUrl::parse("https://portal.example.test/server/load.php", false).unwrap();
    assert!(
        resolve_create_link_url(&portal, "/media/file_1.mpg", "ffmpeg file:///etc/passwd").is_err()
    );
    assert!(resolve_create_link_url(&portal, "/media/file_1.mpg", "   ").is_err());
}

#[test]
fn resolve_custom_cmd_synthesizes_media_path_for_positive_integer_ids() {
    assert_eq!(
        resolve_custom_cmd("custom", "12345").unwrap().as_deref(),
        Some("/media/file_12345.mpg")
    );
    assert_eq!(resolve_custom_cmd("nfs", "12345").unwrap(), None);
    assert!(resolve_custom_cmd("custom", "0").is_err());
    assert!(resolve_custom_cmd("custom", "12;rm").is_err());
}

#[derive(Debug, Deserialize, PartialEq)]
struct MixedPayload {
    #[serde(deserialize_with = "serde_stalker::deserialize_flag")]
    enabled: bool,
    #[serde(deserialize_with = "serde_stalker::deserialize_id")]
    id: String,
    #[serde(deserialize_with = "serde_stalker::deserialize_opt_u32")]
    year: Option<u32>,
    #[serde(deserialize_with = "serde_stalker::deserialize_opt_f32")]
    rating: Option<f32>,
}

#[rstest]
#[case(
    r#"{"enabled":1,"id":42,"year":"2024","rating":"8.5"}"#,
    true,
    "42",
    Some(2024),
    Some(8.5)
)]
#[case(
    r#"{"enabled":"1","id":"99","year":2021,"rating":7}"#,
    true,
    "99",
    Some(2021),
    Some(7.0)
)]
#[case(
    r#"{"enabled":true,"id":7,"year":"","rating":""}"#,
    true,
    "7",
    None,
    None
)]
#[case(
    r#"{"enabled":"true","id":"ab","year":null,"rating":null}"#,
    true,
    "ab",
    None,
    None
)]
#[case(r#"{"enabled":0,"id":1,"year":0,"rating":0}"#, false, "1", None, None)]
#[case(
    r#"{"enabled":"0","id":2,"year":"bad","rating":"bad"}"#,
    false,
    "2",
    None,
    None
)]
#[case(
    r#"{"enabled":false,"id":3,"year":null,"rating":null}"#,
    false,
    "3",
    None,
    None
)]
fn serde_stalker_handles_php_mixed_types(
    #[case] json: &str,
    #[case] enabled: bool,
    #[case] id: &str,
    #[case] year: Option<u32>,
    #[case] rating: Option<f32>,
) {
    let parsed: MixedPayload = serde_json::from_str(json).unwrap();
    assert_eq!(
        parsed,
        MixedPayload {
            enabled,
            id: id.to_owned(),
            year,
            rating,
        }
    );
}
