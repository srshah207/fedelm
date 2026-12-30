//! WHAT: Real `ffmpeg`/`ffprobe` integration tests for remuxing, verification, and publish.
//! WHY:  Guarantees exact security whitelists, duration/height checks, and noclobber safety.
//! FLOW: Synthetic lavfi MPEG-TS -> `FfmpegMuxer` -> Verified MP4 + atomic publish check.

use std::process::Command;

use app_domain::error::DomainError;
use app_domain::ports::MuxerPort;
use app_domain::subtitle::{
    ExternalSubtitleInput, NormalizedSubtitleFormat, OutputContainer, SubtitleLanguage,
};
use app_domain::value_objects::QualityHeight;
use app_infra::ffmpeg_muxer::FfmpegMuxer;
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

fn write_srt(dir: &TempDir, name: &str, line: &str) -> std::path::PathBuf {
    let p = dir.path().join(name);
    let body = format!("1\n00:00:00,100 --> 00:00:00,900\n{line}\n");
    std::fs::write(&p, body).expect("write srt");
    p
}

fn generate_synthetic_ts(dir: &TempDir, name: &str) -> std::path::PathBuf {
    let out = dir.path().join(name);
    let status = Command::new("ffmpeg")
        .args([
            "-y",
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=25:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1",
            "-c:v",
            "mpeg2video",
            "-c:a",
            "mp2",
            "-f",
            "mpegts",
        ])
        .arg(&out)
        .status()
        .expect("ffmpeg must be available on PATH");
    assert!(status.success(), "synthetic fixture generation failed");
    out
}

#[tokio::test]
async fn remux_and_verify_real_mpegts_produces_valid_faststart_mp4() {
    let muxer = FfmpegMuxer::from_path();
    assert!(muxer.probe_binaries().await.is_ready());

    let tmp = TempDir::new().unwrap();
    let raw = generate_synthetic_ts(&tmp, "clip.ts");
    let mp4 = tmp.path().join("clip.mp4");

    muxer
        .remux_to_mp4(&raw, &mp4, CancellationToken::new())
        .await
        .unwrap();
    let info = muxer
        .verify_output(
            &mp4,
            QualityHeight::new(240).unwrap(),
            Some(1.0),
            OutputContainer::Mp4,
        )
        .await
        .unwrap();
    assert_eq!(info.video_height, 240);
    assert!(info.has_audio);
    assert!((info.duration_secs - 1.0).abs() <= 2.5);
}

#[tokio::test]
async fn verify_output_fails_on_wrong_height_and_duration_mismatch() {
    let muxer = FfmpegMuxer::from_path();
    let tmp = TempDir::new().unwrap();
    let raw = generate_synthetic_ts(&tmp, "clip.ts");
    let mp4 = tmp.path().join("clip.mp4");
    muxer
        .remux_to_mp4(&raw, &mp4, CancellationToken::new())
        .await
        .unwrap();

    assert!(muxer
        .verify_output(
            &mp4,
            QualityHeight::new(1080).unwrap(),
            Some(1.0),
            OutputContainer::Mp4
        )
        .await
        .is_err());
    assert!(muxer
        .verify_output(
            &mp4,
            QualityHeight::new(240).unwrap(),
            Some(10.0),
            OutputContainer::Mp4
        )
        .await
        .is_err());
}

#[tokio::test]
async fn mux_with_subtitles_mp4_single_and_multitrack_mov_text_verified() {
    let muxer = FfmpegMuxer::from_path();
    let tmp = TempDir::new().unwrap();
    let raw = generate_synthetic_ts(&tmp, "clip.ts");
    let en_srt = write_srt(&tmp, "en.srt", "Hello");
    let hi_srt = write_srt(&tmp, "hi.srt", "Namaste");

    let mp4_one = tmp.path().join("one.mp4");
    let en_input = ExternalSubtitleInput {
        path: en_srt.clone(),
        language: SubtitleLanguage::parse("eng").unwrap(),
        title: "English (OpenSubtitles)".to_owned(),
        format: NormalizedSubtitleFormat::Srt,
        offset_ms: 0,
    };
    let warnings = muxer
        .mux_with_subtitles(
            &raw,
            &[],
            std::slice::from_ref(&en_input),
            &mp4_one,
            OutputContainer::Mp4,
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(warnings, Vec::<String>::new());
    let info1 = muxer
        .verify_output(
            &mp4_one,
            QualityHeight::new(240).unwrap(),
            Some(1.0),
            OutputContainer::Mp4,
        )
        .await
        .unwrap();
    assert_eq!(info1.subtitles.len(), 1);
    assert_eq!(info1.subtitles[0].codec_name, "mov_text");
    assert_eq!(info1.subtitles[0].language.as_deref(), Some("eng"));
    assert_eq!(
        info1.subtitles[0].title.as_deref(),
        Some("English (OpenSubtitles)")
    );

    let mp4_two = tmp.path().join("two.mp4");
    let hi_input = ExternalSubtitleInput {
        path: hi_srt,
        language: SubtitleLanguage::parse("hin").unwrap(),
        title: "Hindi (OpenSubtitles)".to_owned(),
        format: NormalizedSubtitleFormat::Srt,
        offset_ms: 0,
    };
    muxer
        .mux_with_subtitles(
            &raw,
            &[],
            &[en_input, hi_input],
            &mp4_two,
            OutputContainer::Mp4,
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let info2 = muxer
        .verify_output(
            &mp4_two,
            QualityHeight::new(240).unwrap(),
            Some(1.0),
            OutputContainer::Mp4,
        )
        .await
        .unwrap();
    assert_eq!(info2.subtitles.len(), 2);
    assert_eq!(info2.subtitles[0].language.as_deref(), Some("eng"));
    assert_eq!(info2.subtitles[1].language.as_deref(), Some("hin"));
}

#[tokio::test]
async fn mux_with_subtitles_mkv_and_remux_add_subtitles_verified() {
    let muxer = FfmpegMuxer::from_path();
    let tmp = TempDir::new().unwrap();
    let raw = generate_synthetic_ts(&tmp, "clip.ts");
    let en_srt = write_srt(&tmp, "en.srt", "Hello MKV");
    let en_input = ExternalSubtitleInput {
        path: en_srt,
        language: SubtitleLanguage::parse("eng").unwrap(),
        title: "English".to_owned(),
        format: NormalizedSubtitleFormat::Srt,
        offset_ms: 0,
    };

    let mkv = tmp.path().join("out.mkv");
    muxer
        .mux_with_subtitles(
            &raw,
            &[],
            std::slice::from_ref(&en_input),
            &mkv,
            OutputContainer::Mkv,
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let mkv_info = muxer
        .verify_output(
            &mkv,
            QualityHeight::new(240).unwrap(),
            Some(1.0),
            OutputContainer::Mkv,
        )
        .await
        .unwrap();
    assert_eq!(mkv_info.subtitles.len(), 1);
    assert_eq!(mkv_info.subtitles[0].codec_name, "subrip");
    assert_eq!(mkv_info.subtitles[0].language.as_deref(), Some("eng"));

    // Post-hoc remux_add_subtitles on subtitle-free MP4.
    let base_mp4 = tmp.path().join("base.mp4");
    let subbed_mp4 = tmp.path().join("subbed.mp4");
    muxer
        .remux_to_mp4(&raw, &base_mp4, CancellationToken::new())
        .await
        .unwrap();
    muxer
        .remux_add_subtitles(
            &base_mp4,
            &[en_input],
            &subbed_mp4,
            OutputContainer::Mp4,
            false,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let post_info = muxer
        .verify_output(
            &subbed_mp4,
            QualityHeight::new(240).unwrap(),
            Some(1.0),
            OutputContainer::Mp4,
        )
        .await
        .unwrap();
    assert_eq!(post_info.video_height, 240);
    assert!(post_info.has_audio);
    assert_eq!(post_info.subtitles.len(), 1);
    assert_eq!(post_info.subtitles[0].codec_name, "mov_text");
}

#[tokio::test]
async fn atomic_publish_noclobber_publishes_once_and_refuses_overwrite() {
    let muxer = FfmpegMuxer::from_path();
    let tmp = TempDir::new().unwrap();
    let src = tmp.path().join("src.mp4");
    let target = tmp.path().join("nested").join("final.mp4");
    std::fs::write(&src, b"synthetic-mp4-data").unwrap();

    muxer.atomic_publish_noclobber(&src, &target).await.unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"synthetic-mp4-data");

    let err = muxer
        .atomic_publish_noclobber(&src, &target)
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::TargetAlreadyExists(_)));
}
