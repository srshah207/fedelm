//! WHAT: Bounded FIFO poster art cache decoupling `ratatui-image` from snapshot tests.
//! WHY:  Keeps `TestBackend` snapshots deterministic and bounds decoded image RAM to 24 posters.
//! FLOW: URL + raw bytes (`spawn_blocking`, bounded decode) -> `StatefulProtocol` in `PosterCache`.

use std::collections::{HashMap, HashSet, VecDeque};

use app_domain::value_objects::MediaUrl;

pub const MAX_CACHED_POSTERS: usize = 24;
pub const MAX_FAILED_POSTERS: usize = 256;
pub const MAX_POSTER_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_POSTER_DIMENSION: u32 = 2048;
pub const MAX_POSTER_ALLOC_BYTES: u64 = 32 * 1024 * 1024;

/// Pre-decoded poster image passed across threads so the UI thread never decodes bytes.
#[cfg(feature = "poster-preview")]
#[derive(Clone)]
pub struct DecodedPoster(std::sync::Arc<image::DynamicImage>);

#[cfg(feature = "poster-preview")]
impl DecodedPoster {
    #[must_use]
    pub fn new(image: image::DynamicImage) -> Self {
        Self(std::sync::Arc::new(image))
    }

    #[must_use]
    pub fn into_image(self) -> image::DynamicImage {
        std::sync::Arc::try_unwrap(self.0).unwrap_or_else(|shared| (*shared).clone())
    }
}

#[cfg(feature = "poster-preview")]
impl std::fmt::Debug for DecodedPoster {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DecodedPoster({}x{})", self.0.width(), self.0.height())
    }
}

#[cfg(not(feature = "poster-preview"))]
#[derive(Debug, Clone)]
pub struct DecodedPoster;

/// Decodes untrusted poster bytes with strict size, dimension, and allocation limits.
#[cfg(feature = "poster-preview")]
pub fn decode_poster_bounded(bytes: &[u8]) -> Result<image::DynamicImage, String> {
    use std::io::Cursor;

    if bytes.is_empty() {
        return Err("empty poster payload".to_owned());
    }
    if bytes.len() > MAX_POSTER_BYTES {
        return Err("poster exceeds 4 MiB byte cap".to_owned());
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("poster format sniff failed: {e}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_POSTER_DIMENSION);
    limits.max_image_height = Some(MAX_POSTER_DIMENSION);
    limits.max_alloc = Some(MAX_POSTER_ALLOC_BYTES);
    reader.limits(limits);
    reader
        .decode()
        .map_err(|e| format!("poster decode failed: {e}"))
}

#[cfg(feature = "poster-preview")]
pub struct PosterCache {
    max_entries: usize,
    picker: Option<ratatui_image::picker::Picker>,
    order: VecDeque<String>,
    entries: HashMap<String, ratatui_image::protocol::StatefulProtocol>,
    failed: HashSet<String>,
}

#[cfg(feature = "poster-preview")]
impl std::fmt::Debug for PosterCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PosterCache")
            .field("max_entries", &self.max_entries)
            .field("has_picker", &self.picker.is_some())
            .field("cached_count", &self.entries.len())
            .finish_non_exhaustive()
    }
}

#[cfg(feature = "poster-preview")]
impl Default for PosterCache {
    fn default() -> Self {
        Self::placeholder()
    }
}

#[cfg(feature = "poster-preview")]
impl PosterCache {
    /// Deterministic placeholder mode used for unit tests and `TestBackend` snapshots.
    #[must_use]
    pub fn placeholder() -> Self {
        Self {
            max_entries: MAX_CACHED_POSTERS,
            picker: None,
            order: VecDeque::new(),
            entries: HashMap::new(),
            failed: HashSet::new(),
        }
    }

    /// Deterministic halfblocks picker without stdio queries (for tests).
    #[must_use]
    pub fn halfblocks_for_test() -> Self {
        Self {
            max_entries: MAX_CACHED_POSTERS,
            picker: Some(ratatui_image::picker::Picker::halfblocks()),
            order: VecDeque::new(),
            entries: HashMap::new(),
            failed: HashSet::new(),
        }
    }

    /// Queries terminal graphics protocol once at live startup, falling back to halfblocks.
    #[must_use]
    pub fn detect_live() -> Self {
        let picker = ratatui_image::picker::Picker::from_query_stdio()
            .unwrap_or_else(|_| ratatui_image::picker::Picker::halfblocks());
        Self {
            max_entries: MAX_CACHED_POSTERS,
            picker: Some(picker),
            order: VecDeque::new(),
            entries: HashMap::new(),
            failed: HashSet::new(),
        }
    }

    #[must_use]
    pub const fn is_live(&self) -> bool {
        self.picker.is_some()
    }

    #[must_use]
    pub fn cached_len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn contains(&self, url: &MediaUrl) -> bool {
        self.entries.contains_key(url.as_str())
    }

    #[must_use]
    pub fn is_failed(&self, url: &MediaUrl) -> bool {
        self.failed.contains(url.as_str())
    }

    pub fn mark_failed(&mut self, url: &MediaUrl) {
        if self.failed.len() >= MAX_FAILED_POSTERS {
            self.failed.clear();
        }
        self.failed.insert(url.as_str().to_owned());
    }

    pub fn insert_decoded(&mut self, url: &MediaUrl, dyn_img: image::DynamicImage) {
        let Some(picker) = &self.picker else {
            return;
        };
        let key = url.as_str().to_owned();
        if self.entries.contains_key(&key) {
            return;
        }
        while self.order.len() >= self.max_entries {
            if let Some(evicted) = self.order.pop_front() {
                self.entries.remove(&evicted);
            }
        }
        let protocol = picker.new_resize_protocol(dyn_img);
        self.order.push_back(key.clone());
        self.entries.insert(key, protocol);
    }

    pub fn get_mut(
        &mut self,
        url: &MediaUrl,
    ) -> Option<&mut ratatui_image::protocol::StatefulProtocol> {
        self.entries.get_mut(url.as_str())
    }
}

#[cfg(not(feature = "poster-preview"))]
#[derive(Debug, Default)]
pub struct PosterCache;

#[cfg(not(feature = "poster-preview"))]
impl PosterCache {
    #[must_use]
    pub fn placeholder() -> Self {
        Self
    }

    #[must_use]
    pub fn detect_live() -> Self {
        Self
    }

    #[must_use]
    pub const fn is_live(&self) -> bool {
        false
    }

    #[must_use]
    pub const fn cached_len(&self) -> usize {
        0
    }

    #[must_use]
    pub const fn contains(&self, _url: &MediaUrl) -> bool {
        false
    }

    #[must_use]
    pub const fn is_failed(&self, _url: &MediaUrl) -> bool {
        false
    }

    pub fn mark_failed(&mut self, _url: &MediaUrl) {}
}
