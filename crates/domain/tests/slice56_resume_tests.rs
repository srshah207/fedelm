//! WHAT: Unit tests for Slice 5.6 pause/resume domain contracts and port object safety.
//! WHY:  Guards `ResumeSpec` JSON roundtrips, secret freedom, and `Paused` status semantics.
//! FLOW: `ResumeSpec` / `DownloadStatus` / `PortalResolverPort` -> Asserted invariants.

use std::path::PathBuf;

use app_domain::download::{CancelMode, DownloadStatus, ResumeSpec};
use app_domain::ports::PortalResolverPort;
use app_domain::value_objects::QualityHeight;
use app_domain::vod::MediaFile;

#[test]
fn paused_status_and_cancel_modes_behave_consistently() {
    assert_eq!(DownloadStatus::Paused.as_str(), "paused");
    assert_ne!(CancelMode::Pause, CancelMode::SoftCancel);
    assert_ne!(CancelMode::Pause, CancelMode::Discard);
}

#[test]
fn resume_spec_roundtrips_json_without_signed_urls_or_secrets() {
    let spec = ResumeSpec {
        vod_id: "v1".to_owned(),
        show_title: "Shaque".to_owned(),
        season_number: Some(1),
        episode_number: Some(2),
        language: Some("English".to_owned()),
        quality: QualityHeight::new(1080).expect("valid quality"),
        source_file: MediaFile {
            id: "f1".to_owned(),
            video_id: "v1".to_owned(),
            series_id: "e2".to_owned(),
            name: "1080p".to_owned(),
            cmd: "ffmpeg /media/ep2".to_owned(),
            protocol: "hls".to_owned(),
            quality: Some(QualityHeight::new(1080).expect("valid quality")),
        },
        output_root: PathBuf::from("D:/Downloads"),
        max_connections: 6,
        chunk_size_mb: 4,
        container: app_domain::subtitle::OutputContainer::Mp4,
        subtitle_policy: app_domain::subtitle::SubtitlePolicy::FallbackToOpenSubtitles,
        subtitle_languages: vec![],
        imdb_id: None,
        tmdb_id: None,
        year: None,
    };
    let json = serde_json::to_string(&spec).expect("serialize");
    assert!(!json.contains("token="), "must never serialize tokens");
    assert!(!json.contains("mac"), "must never serialize MAC");
    let decoded: ResumeSpec = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, spec);
}

#[test]
fn portal_resolver_port_is_object_safe() {
    fn assert_obj_safe<T: ?Sized>() {}
    assert_obj_safe::<dyn PortalResolverPort>();
}
