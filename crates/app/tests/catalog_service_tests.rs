//! WHAT: Unit tests for `CatalogService` browsing, sorting, and legacy series fallback.
//! WHY:  Ensures consistent client-side ordering and smooth handling of older Stalker portals.
//! FLOW: Mock `StalkerPortalPort` -> `CatalogService` -> Sorted pages & episode hierarchies.

use std::sync::Arc;

use app_core::catalog_service::CatalogService;
use app_domain::ports::MockStalkerPortalPort;
use app_domain::value_objects::QualityHeight;
use app_domain::vod::{
    CatalogPage, CatalogQuery, MediaFile, SortDirection, SortField, SortSpec, VodItem, VodKind,
};

fn vod(id: &str, name: &str, rating: Option<f32>, legacy: Vec<u32>) -> VodItem {
    VodItem {
        id: id.to_owned(),
        name: name.to_owned(),
        kind: if legacy.is_empty() {
            VodKind::Movie
        } else {
            VodKind::Series
        },
        year: Some(2024),
        rating,
        genres: vec![],
        director: None,
        actors: vec![],
        description: None,
        poster_url: None,
        added_at: None,
        cmd: Some(format!("/media/file_{id}.mpg")),
        legacy_series_episodes: legacy,
        imdb_id: None,
        tmdb_id: None,
    }
}

#[tokio::test]
async fn browse_applies_client_side_sort_fallback() {
    let mut portal = MockStalkerPortalPort::new();
    portal.expect_get_catalog_page().times(1).returning(|_| {
        Ok(CatalogPage {
            items: vec![
                vod("1", "Low", Some(6.0), vec![]),
                vod("2", "High", Some(9.2), vec![]),
                vod("3", "Mid", Some(7.5), vec![]),
            ],
            total_items: 3,
            page: 1,
            page_size: 50,
            has_more: false,
        })
    });

    let svc = CatalogService::new(Arc::new(portal));
    let page = svc
        .browse(CatalogQuery {
            sort: SortSpec {
                field: SortField::Rating,
                direction: SortDirection::Desc,
            },
            ..CatalogQuery::default()
        })
        .await
        .unwrap();

    assert_eq!(
        page.items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
        vec!["2", "3", "1"]
    );
}

#[tokio::test]
async fn legacy_series_synthesizes_season_and_episodes_without_extra_calls() {
    let portal = MockStalkerPortalPort::new();
    let svc = CatalogService::new(Arc::new(portal));
    let legacy = vod("55", "Classic Show", Some(8.0), vec![1, 2, 3]);

    let seasons = svc.list_seasons(&legacy).await.unwrap();
    assert_eq!(seasons.len(), 1);
    assert_eq!(seasons[0].number, 1);

    let episodes = svc.list_episodes(&legacy, &seasons[0]).await.unwrap();
    assert_eq!(
        episodes.iter().map(|e| e.number).collect::<Vec<_>>(),
        vec![1, 2, 3]
    );
}

#[test]
fn resolve_episode_file_delegates_to_pick_file() {
    let portal = MockStalkerPortalPort::new();
    let svc = CatalogService::new(Arc::new(portal));
    let files = vec![
        MediaFile {
            id: "1".to_owned(),
            video_id: "10".to_owned(),
            series_id: "1".to_owned(),
            name: "Show.Hindi.1080p.mkv".to_owned(),
            cmd: "/f1".to_owned(),
            protocol: "custom".to_owned(),
            quality: None,
        },
        MediaFile {
            id: "2".to_owned(),
            video_id: "10".to_owned(),
            series_id: "1".to_owned(),
            name: "Show.English.720p.mkv".to_owned(),
            cmd: "/f2".to_owned(),
            protocol: "custom".to_owned(),
            quality: None,
        },
    ];
    let picked = svc
        .resolve_episode_file(&files, Some("Hindi"), QualityHeight::new(1080).unwrap())
        .unwrap();
    assert_eq!(picked.id, "1");
}

#[tokio::test]
async fn resolve_movie_file_prefers_portal_file_row_over_vod_cmd() {
    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_list_files()
        .withf(|vid, sid, eid| vid == "9001" && sid == "0" && eid == "0")
        .times(1)
        .returning(|_, _, _| {
            Ok(vec![MediaFile {
                id: "77777".to_owned(),
                video_id: "9001".to_owned(),
                series_id: "0".to_owned(),
                name: "English / Ultra high quality (4K)".to_owned(),
                cmd: "/media/file_77777.mpg".to_owned(),
                protocol: "custom".to_owned(),
                quality: None,
            }])
        });

    let svc = CatalogService::new(Arc::new(portal));
    let mut movie = vod("9001", "Example 4K Movie", Some(8.0), vec![]);
    movie.cmd = Some("/media/9001.mpg".to_owned());

    let picked = svc
        .resolve_movie_file(&movie, None, QualityHeight::new(1080).unwrap())
        .await
        .unwrap();
    assert_eq!(picked.id, "77777");
    assert_eq!(picked.cmd, "/media/file_77777.mpg");
    assert_eq!(picked.protocol, "custom");
}

#[tokio::test]
async fn resolve_movie_file_falls_back_to_vod_cmd_verbatim_when_no_file_rows() {
    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_list_files()
        .withf(|vid, sid, eid| vid == "131794" && sid == "0" && eid == "0")
        .times(1)
        .returning(|_, _, _| Ok(vec![]));

    let svc = CatalogService::new(Arc::new(portal));
    let mut movie = vod("131794", "Legacy Movie", Some(7.0), vec![]);
    movie.cmd = Some("/media/131794.mpg".to_owned());

    let picked = svc
        .resolve_movie_file(&movie, None, QualityHeight::new(1080).unwrap())
        .await
        .unwrap();
    assert_eq!(picked.cmd, "/media/131794.mpg");
    // Must not use "custom" because resolve_custom_cmd rewrites it to `/media/file_{id}.mpg`.
    assert_eq!(picked.protocol, "hls");
}

#[tokio::test]
async fn resolve_movie_file_returns_error_when_no_rows_and_missing_cmd() {
    let mut portal = MockStalkerPortalPort::new();
    portal
        .expect_list_files()
        .times(1)
        .returning(|_, _, _| Ok(vec![]));

    let svc = CatalogService::new(Arc::new(portal));
    let mut movie = vod("42", "No Cmd Movie", None, vec![]);
    movie.cmd = None;

    let err = svc
        .resolve_movie_file(&movie, None, QualityHeight::new(1080).unwrap())
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        app_domain::error::DomainError::InvalidMediaUrl(_)
    ));
}

#[tokio::test]
async fn resolve_movie_file_uses_pick_file_when_multiple_rows_exist() {
    let mut portal = MockStalkerPortalPort::new();
    portal.expect_list_files().times(1).returning(|_, _, _| {
        Ok(vec![
            MediaFile {
                id: "1".to_owned(),
                video_id: "9002".to_owned(),
                series_id: "0".to_owned(),
                name: "Hindi 1080p".to_owned(),
                cmd: "/media/file_1.mpg".to_owned(),
                protocol: "custom".to_owned(),
                quality: None,
            },
            MediaFile {
                id: "2".to_owned(),
                video_id: "9002".to_owned(),
                series_id: "0".to_owned(),
                name: "English 720p".to_owned(),
                cmd: "/media/file_2.mpg".to_owned(),
                protocol: "custom".to_owned(),
                quality: None,
            },
        ])
    });

    let svc = CatalogService::new(Arc::new(portal));
    let movie = vod("9002", "Multi Audio Movie", Some(8.0), vec![]);

    let picked = svc
        .resolve_movie_file(&movie, Some("Hindi"), QualityHeight::new(1080).unwrap())
        .await
        .unwrap();
    assert_eq!(picked.id, "1");
}
