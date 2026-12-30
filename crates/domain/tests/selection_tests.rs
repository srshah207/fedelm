//! WHAT: Tests for cross-OS filename sanitization and media file selection.
//! WHY:  Guards Windows reserved names, path traversal, and ambiguous rendition picks.
//! FLOW: Raw titles & file lists -> `clean_name` / `pick_file` -> Safe name or chosen `MediaFile`.

use app_domain::error::DomainError;
use app_domain::selection::{clean_name, pick_file};
use app_domain::value_objects::QualityHeight;
use app_domain::vod::MediaFile;
use proptest::prelude::*;
use rstest::rstest;

fn file(id: &str, name: &str) -> MediaFile {
    MediaFile {
        id: id.to_owned(),
        video_id: "1".to_owned(),
        series_id: "1".to_owned(),
        name: name.to_owned(),
        cmd: format!("/media/file_{id}.mpg"),
        protocol: "custom".to_owned(),
        quality: None,
    }
}

#[rstest]
#[case("CON", "_CON")]
#[case("prn.txt", "_prn.txt")]
#[case("AUX", "_AUX")]
#[case("nul", "_nul")]
#[case("COM1", "_COM1")]
#[case("lpt9", "_lpt9")]
#[case("   ...   ", "Untitled")]
#[case("Foo/Bar:Baz*Qux?<>|\"", "FooBarBazQux")]
fn clean_name_handles_reserved_illegal_and_empty(#[case] raw: &str, #[case] expected: &str) {
    assert_eq!(clean_name(raw), expected);
}

#[test]
fn clean_name_caps_length_at_120_chars() {
    let long = "A".repeat(200);
    let cleaned = clean_name(&long);
    assert_eq!(cleaned.chars().count(), 120);
}

proptest! {
    #[test]
    fn clean_name_is_never_empty_or_contains_separators(raw in ".*") {
        let cleaned = clean_name(&raw);
        prop_assert!(!cleaned.is_empty());
        prop_assert!(!cleaned.contains('/'));
        prop_assert!(!cleaned.contains('\\'));
        prop_assert!(cleaned.chars().count() <= 120);
    }
}

#[test]
fn pick_file_matches_language_word_boundary_and_quality_suffixes() {
    let files = vec![
        file("1", "Show.Hindi.720p.mkv"),
        file("2", "Show.Hindi.1080i.ts"),
        file("3", "Show.English.1080p.mkv"),
        file("4", "Show.Hindish.1080p.mkv"),
    ];
    let q = QualityHeight::new(1080).unwrap();
    let picked = pick_file(&files, Some("hindi"), q).unwrap();
    assert_eq!(picked.id, "2");
}

#[test]
fn pick_file_allows_single_unlabeled_fallback() {
    let files = vec![file("1", "Episode 1")];
    let q = QualityHeight::new(1080).unwrap();
    let picked = pick_file(&files, Some("Hindi"), q).unwrap();
    assert_eq!(picked.id, "1");
}

#[test]
fn pick_file_reports_ambiguous_and_missing_with_available_labels() {
    let q = QualityHeight::new(1080).unwrap();

    let ambiguous = vec![
        file("1", "Movie.Hindi.1080p.v1.mkv"),
        file("2", "Movie.Hindi.1080.v2.mkv"),
    ];
    match pick_file(&ambiguous, Some("Hindi"), q) {
        Err(DomainError::AmbiguousMediaFile { available }) => {
            assert_eq!(available.len(), 2);
        }
        other => panic!("expected AmbiguousMediaFile, got {other:?}"),
    }

    let missing = vec![file("1", "Movie.English.720p.mkv")];
    match pick_file(&missing, Some("Hindi"), q) {
        Err(DomainError::NoMatchingMediaFile { available }) => {
            assert_eq!(available, vec!["Movie.English.720p.mkv"]);
        }
        other => panic!("expected NoMatchingMediaFile, got {other:?}"),
    }
}
