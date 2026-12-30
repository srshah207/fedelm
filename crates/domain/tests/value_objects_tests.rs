//! WHAT: Unit and property tests for validated domain value objects.
//! WHY:  Rejects malformed MACs, unsafe URLs, and invalid episode ranges at the boundary.
//! FLOW: Raw strings -> Value object constructors -> Normalized types or redacted errors.

use std::collections::BTreeSet;

use app_domain::value_objects::{EpisodeSelection, MacAddress, MediaUrl, PortalUrl, QualityHeight};
use proptest::prelude::*;
use rstest::rstest;

#[rstest]
#[case("00:1a:79:00:00:01", "00:1A:79:00:00:01")]
#[case("00-1a-79-aa-bb-cc", "00:1A:79:AA:BB:CC")]
#[case("  00:1A:79:00:00:0f  ", "00:1A:79:00:00:0F")]
fn mac_address_parses_and_normalizes(#[case] raw: &str, #[case] expected: &str) {
    let mac = MacAddress::parse(raw).unwrap();
    assert_eq!(mac.expose(), expected);
}

#[test]
fn mac_address_redacts_debug_and_display() {
    let mac = MacAddress::parse("00:1A:79:00:00:01").unwrap();
    assert_eq!(format!("{mac:?}"), "MacAddress([REDACTED])");
    assert_eq!(format!("{mac}"), "[REDACTED]");
    assert!(!format!("{mac:?}").contains("1A:79"));
}

#[rstest]
#[case("")]
#[case("00:1A:79:00:00")]
#[case("00:1A:79:00:00:01:02")]
#[case("00:1A:79:00:00:ZZ")]
#[case("00:1A-79:00:00:01")]
#[case("001A79000001")]
fn mac_address_rejects_invalid_inputs(#[case] raw: &str) {
    assert!(MacAddress::parse(raw).is_err());
}

proptest! {
    #[test]
    fn mac_address_roundtrips_any_six_bytes(bytes in prop::array::uniform6(any::<u8>()), sep in prop_oneof![Just(":"), Just("-")]) {
        let lower = bytes.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(sep);
        let expected = bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":");
        let parsed = MacAddress::parse(&lower).unwrap();
        prop_assert_eq!(parsed.expose(), expected.as_str());
    }
}

#[test]
fn portal_url_requires_https_unless_explicitly_allowed() {
    let https = PortalUrl::parse("https://portal.example.test/server/load.php", false).unwrap();
    assert_eq!(
        https.as_str(),
        "https://portal.example.test/server/load.php"
    );

    assert!(PortalUrl::parse("http://portal.example.test/server/load.php", false).is_err());

    let http = PortalUrl::parse("http://portal.example.test/server/load.php", true).unwrap();
    assert_eq!(http.as_str(), "http://portal.example.test/server/load.php");
}

#[rstest]
#[case("ftp://portal.example.test/server/load.php")]
#[case("file:///etc/passwd")]
#[case("https://user:pass@portal.example.test/server/load.php")]
#[case("https://portal.example.test/server/load.php?type=stb")]
#[case("https://portal.example.test/server/load.php#frag")]
#[case("not-a-url")]
fn portal_url_rejects_unsafe_or_malformed_urls(#[case] raw: &str) {
    assert!(PortalUrl::parse(raw, true).is_err());
}

#[test]
fn media_url_accepts_http_https_and_rejects_others() {
    assert!(MediaUrl::parse("https://media.example.test/live/index.m3u8").is_ok());
    assert!(MediaUrl::parse("http://media.example.test/file_1.mpg?token=abc").is_ok());
    assert!(MediaUrl::parse("file:///tmp/video.mp4").is_err());
    assert!(MediaUrl::parse("ftp://media.example.test/video.mp4").is_err());
    assert!(MediaUrl::parse("https://user:pass@media.example.test/video.mp4").is_err());
}

#[test]
fn episode_selection_parses_singles_and_ranges() {
    let sel = EpisodeSelection::parse("1, 3-5, 3").unwrap();
    let expected: BTreeSet<u32> = [1, 3, 4, 5].into_iter().collect();
    assert_eq!(sel.episodes(), &expected);
    assert!(sel.contains(4));
    assert!(!sel.contains(2));
}

#[rstest]
#[case("")]
#[case("0")]
#[case("5-3")]
#[case("100001")]
#[case("1-100001")]
#[case("abc")]
#[case("1,,2")]
#[case("1-2-3")]
fn episode_selection_rejects_invalid_specs(#[case] raw: &str) {
    assert!(EpisodeSelection::parse(raw).is_err());
}

proptest! {
    #[test]
    fn episode_selection_accepts_valid_ordered_subranges(start in 1u32..500, span in 0u32..25) {
        let end = start + span;
        let spec = if start == end { format!("{start}") } else { format!("{start}-{end}") };
        let parsed = EpisodeSelection::parse(&spec).unwrap();
        prop_assert_eq!(parsed.episodes().len(), (span + 1) as usize);
        prop_assert!(parsed.contains(start));
        prop_assert!(parsed.contains(end));
    }
}

#[test]
fn quality_height_validates_positive_reasonable_values() {
    assert_eq!(QualityHeight::new(1080).unwrap().get(), 1080);
    assert!(QualityHeight::new(0).is_err());
    assert!(QualityHeight::new(20_000).is_err());
}
