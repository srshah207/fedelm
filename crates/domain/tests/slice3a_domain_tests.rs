//! WHAT: Slice 3A tests for output path builders, VOD JSON parsing, and ISP ports.
//! WHY:  Guards cross-OS naming parity, nasty Stalker JSON shapes, and split port traits.
//! FLOW: Raw fixtures & inputs -> Domain helpers/ports -> Exact path/struct assertions.

use std::path::Path;
use std::sync::Arc;

use app_domain::ports::{
    DownloadHistoryStorePort, MediaDownloaderPort, MuxerPort, ProviderStorePort, SecretStorePort,
    StalkerPortalPort,
};
use app_domain::selection::{build_episode_output_path, build_movie_output_path};
use app_domain::value_objects::QualityHeight;
use app_domain::vod::{parse_vod_item_value, VodKind};
use rstest::rstest;
use serde_json::json;

#[rstest]
#[case(
    "Sample Show",
    1,
    3,
    Some("Hindi"),
    1080,
    "Sample Show (Hindi) - Season 1",
    "Sample Show - S01E03 - Hindi.mp4"
)]
#[case(
    "Sample: Show/2",
    2,
    12,
    None,
    720,
    "Sample Show2 - Season 2",
    "Sample Show2 - S02E12 - 720p.mp4"
)]
#[case(
    "CON",
    1,
    1,
    Some("English"),
    2160,
    "_CON (English) - Season 1",
    "_CON - S01E01 - English - 2160p.mp4"
)]
fn build_episode_output_path_matches_naming_contract(
    #[case] show: &str,
    #[case] season: u32,
    #[case] episode: u32,
    #[case] lang: Option<&str>,
    #[case] height: u32,
    #[case] expected_dir: &str,
    #[case] expected_file: &str,
) {
    let root = Path::new("downloads");
    let q = QualityHeight::new(height).expect("valid height");
    let path = build_episode_output_path(root, show, season, episode, lang, q);
    assert_eq!(path, root.join(expected_dir).join(expected_file));
}

#[test]
fn build_movie_output_path_handles_optional_language_and_non_1080_suffix() {
    let root = Path::new("downloads");
    let q1080 = QualityHeight::new(1080).unwrap();
    let q720 = QualityHeight::new(720).unwrap();

    assert_eq!(
        build_movie_output_path(root, "Example Film", Some("Hindi"), q1080),
        root.join("Example Film").join("Example Film - Hindi.mp4")
    );
    assert_eq!(
        build_movie_output_path(root, "Example Film", None, q720),
        root.join("Example Film").join("Example Film - 720p.mp4")
    );
}

#[test]
fn parse_vod_item_value_handles_mixed_types_legacy_series_and_bad_poster() {
    let legacy = json!({
        "id": 101,
        "name": "Legacy Series",
        "is_series": "0",
        "series": [1, 2, 3],
        "year": "2023",
        "rating_imdb": "",
        "rating_kinopoisk": "7.8",
        "genres_str": "Drama, Sci-Fi",
        "director": "Jane Doe",
        "actors": "Actor A, Actor B",
        "description": "Synopsis text",
        "screenshot_uri": "ftp://bad.example.test/poster.jpg",
        "cmd": "/media/file_101.mpg"
    });
    let item = parse_vod_item_value(&legacy).unwrap();
    assert_eq!(item.id, "101");
    assert_eq!(item.kind, VodKind::Series);
    assert_eq!(item.legacy_series_episodes, vec![1, 2, 3]);
    assert_eq!(item.year, Some(2023));
    assert_eq!(item.rating, Some(7.8));
    assert_eq!(item.genres, vec!["Drama", "Sci-Fi"]);
    assert_eq!(item.poster_url, None);

    let movie = json!({
        "id": "202",
        "name": "Valid Movie",
        "is_series": 0,
        "rating_imdb": "8.4",
        "screenshot_uri": "https://cdn.example.test/poster.jpg"
    });
    let m = parse_vod_item_value(&movie).unwrap();
    assert_eq!(m.kind, VodKind::Movie);
    assert_eq!(m.rating, Some(8.4));
    assert_eq!(
        m.poster_url
            .as_ref()
            .map(app_domain::value_objects::MediaUrl::as_str),
        Some("https://cdn.example.test/poster.jpg")
    );
}

#[test]
fn all_expanded_domain_ports_remain_object_safe() {
    fn check(
        _: Option<Arc<dyn StalkerPortalPort>>,
        _: Option<Arc<dyn ProviderStorePort>>,
        _: Option<Arc<dyn DownloadHistoryStorePort>>,
        _: Option<Arc<dyn SecretStorePort>>,
        _: Option<Arc<dyn MediaDownloaderPort>>,
        _: Option<Arc<dyn MuxerPort>>,
    ) {
    }
    check(None, None, None, None, None, None);
}
