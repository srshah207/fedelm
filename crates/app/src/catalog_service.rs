//! WHAT: VOD catalog discovery, sorting fallback, and series/legacy episode hierarchy.
//! WHY:  Shields TUI and CLI from portal sorting quirks and legacy flat `series` arrays.
//! FLOW: `CatalogQuery` / `VodItem` -> `StalkerPortalPort` + `selection::pick_file`.

use std::sync::Arc;

use app_domain::error::DomainError;
use app_domain::ports::StalkerPortalPort;
use app_domain::selection::pick_file;
use app_domain::value_objects::QualityHeight;
use app_domain::vod::{
    sort_vod_items, CatalogPage, CatalogQuery, Category, Episode, MediaFile, Season, VodItem,
};

pub struct CatalogService {
    portal: Arc<dyn StalkerPortalPort>,
}

impl CatalogService {
    #[must_use]
    pub fn new(portal: Arc<dyn StalkerPortalPort>) -> Self {
        Self { portal }
    }

    pub async fn list_categories(&self) -> Result<Vec<Category>, DomainError> {
        self.portal.list_categories().await
    }

    /// Fetches one lazy catalog page and applies deterministic client-side sorting.
    pub async fn browse(&self, query: CatalogQuery) -> Result<CatalogPage, DomainError> {
        let sort = query.sort;
        let mut page = self.portal.get_catalog_page(query).await?;
        sort_vod_items(&mut page.items, sort);
        Ok(page)
    }

    pub async fn list_seasons(&self, vod: &VodItem) -> Result<Vec<Season>, DomainError> {
        if !vod.legacy_series_episodes.is_empty() {
            return Ok(vec![Season {
                id: "legacy-s1".to_owned(),
                video_id: vod.id.clone(),
                name: "Season 1".to_owned(),
                number: 1,
            }]);
        }
        self.portal.list_seasons(vod.id.clone()).await
    }

    pub async fn list_episodes(
        &self,
        vod: &VodItem,
        season: &Season,
    ) -> Result<Vec<Episode>, DomainError> {
        if !vod.legacy_series_episodes.is_empty() && season.id == "legacy-s1" {
            let cmd = vod.cmd.clone().unwrap_or_default();
            return Ok(vod
                .legacy_series_episodes
                .iter()
                .map(|&num| Episode {
                    id: format!("legacy-e{num}"),
                    video_id: vod.id.clone(),
                    season_id: season.id.clone(),
                    number: num,
                    name: format!("Episode {num}"),
                    cmd: cmd.clone(),
                    protocol: "custom".to_owned(),
                })
                .collect());
        }
        self.portal
            .list_episodes(vod.id.clone(), season.id.clone())
            .await
    }

    pub async fn list_files(
        &self,
        season: &Season,
        episode: &Episode,
    ) -> Result<Vec<MediaFile>, DomainError> {
        self.portal
            .list_files(
                season.video_id.clone(),
                season.id.clone(),
                episode.id.clone(),
            )
            .await
    }

    pub fn resolve_episode_file(
        &self,
        files: &[MediaFile],
        language: Option<&str>,
        quality: QualityHeight,
    ) -> Result<MediaFile, DomainError> {
        let _ = self;
        pick_file(files, language, quality).cloned()
    }
}
