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
