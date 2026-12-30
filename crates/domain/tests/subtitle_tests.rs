//! WHAT: TDD unit tests for subtitle domain models, encoding normalization, ranking, and `FFmpeg` args.
//! WHY:  Verifies BOM-first UTF-16 handling, SSRF host guards, hash math, and V4 `ResumeSpec` compat.
//! FLOW: Pure fixtures -> `app_domain::subtitle` functions -> Exact invariant assertions.

use std::ffi::OsString;
use std::path::Path;

use app_domain::download::ResumeSpec;
use app_domain::subtitle::{
    build_ffmpeg_mux_args, compute_movie_hash, normalize_subtitle_to_utf8,
    rank_subtitle_candidates, sanitize_track_title, validate_opensubtitles_base_host,
    ExternalSubtitleInput, NormalizedSubtitleFormat, OutputContainer, StreamSubtitleInfo,
    SubtitleCandidate, SubtitleLanguage, SubtitlePolicy, SubtitleSearchQuery, SubtitleSource,
};
use rstest::rstest;

fn os_vec(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn compute_movie_hash_rejects_files_under_64k_and_computes_deterministic_hex() {
    let head = vec![0u8; 65_536];
    let tail = vec![0u8; 65_536];
    assert_eq!(compute_movie_hash(65_535, &head, &tail), None);
    assert_eq!(compute_movie_hash(131_072, &head[..100], &tail), None);
    assert_eq!(compute_movie_hash(131_072, &head, &tail[..100]), None);

    // Known simple vector: all zeros except file_size = 131_072 (0x20000).
    let zero_hash = compute_movie_hash(131_072, &head, &tail).expect("hash");
    assert_eq!(zero_hash.len(), 16);
    assert_eq!(zero_hash, "0000000000020000");

    // Add 1 (little-endian u64) in head and 2 in tail.
    let mut h2 = head.clone();
    h2[0] = 1;
    let mut t2 = tail.clone();
    t2[0] = 2;
    assert_eq!(
        compute_movie_hash(131_072, &h2, &t2).expect("hash"),
        "0000000000020003"
    );
}

#[test]
fn normalize_subtitle_handles_utf8_bom_utf16le_utf16be_and_windows1252() {
    let srt_text = "1\r\n00:00:01,000 --> 00:00:02,000\r\nCaf\u{00e9} \u{2014} hello\r\n";

    // UTF-8 BOM.
    let mut utf8_bom = vec![0xEF, 0xBB, 0xBF];
    utf8_bom.extend_from_slice(srt_text.as_bytes());
    let (fmt, out) = normalize_subtitle_to_utf8(&utf8_bom, 10 * 1024 * 1024).expect("utf8 bom");
    assert_eq!(fmt, NormalizedSubtitleFormat::Srt);
    assert!(!out.starts_with('\u{feff}'));
    assert!(!out.contains('\r'));
    assert!(out.contains("Caf\u{00e9}"));

    // UTF-16LE BOM.
    let mut utf16le = vec![0xFF, 0xFE];
    for u in srt_text.encode_utf16() {
        utf16le.extend_from_slice(&u.to_le_bytes());
    }
    let (fmt, out) = normalize_subtitle_to_utf8(&utf16le, 10 * 1024 * 1024).expect("utf16le");
    assert_eq!(fmt, NormalizedSubtitleFormat::Srt);
    assert!(out.contains("Caf\u{00e9} \u{2014} hello"));

    // UTF-16BE BOM.
    let mut big_endian_16 = vec![0xFE, 0xFF];
    for u in srt_text.encode_utf16() {
        big_endian_16.extend_from_slice(&u.to_be_bytes());
    }
    let (fmt, out) = normalize_subtitle_to_utf8(&big_endian_16, 10 * 1024 * 1024).expect("utf16be");
    assert_eq!(fmt, NormalizedSubtitleFormat::Srt);
    assert!(out.contains("Caf\u{00e9} \u{2014} hello"));

    // Windows-1252 (0xE9 = é, 0x93/0x94 = smart quotes, repeated so chardetng is confident).
    let win1252_sample = b"1\r\n00:00:01,000 --> 00:00:03,000\r\n\x93Caf\xe9 au lait\x94\r\n\r\n\
2\r\n00:00:04,000 --> 00:00:06,000\r\nTres bien, mon ami, c\x92est \xe9l\xe9gant.\r\n";
    let (fmt, out) =
        normalize_subtitle_to_utf8(win1252_sample, 10 * 1024 * 1024).expect("windows-1252");
    assert_eq!(fmt, NormalizedSubtitleFormat::Srt);
    assert!(out.contains("Caf\u{00e9}"));
    assert!(!out.contains('\r'));
}

#[test]
fn normalize_subtitle_detects_webvtt_ass_and_rejects_bad_payloads() {
    let vtt = b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHi there\n";
    assert_eq!(
        normalize_subtitle_to_utf8(vtt, 1024).expect("vtt").0,
        NormalizedSubtitleFormat::WebVtt
    );

    let ass = b"[Script Info]\nTitle: Demo\n\n[Events]\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Hi\n";
    assert_eq!(
        normalize_subtitle_to_utf8(ass, 1024).expect("ass").0,
        NormalizedSubtitleFormat::Ass
    );

    assert!(normalize_subtitle_to_utf8(b"", 1024).is_err());
    assert!(normalize_subtitle_to_utf8(b"<!DOCTYPE html><html>error</html>", 1024).is_err());
    assert!(normalize_subtitle_to_utf8(b"<html><body>429</body></html>", 1024).is_err());
    assert!(normalize_subtitle_to_utf8(b"00:00:01,000 --> 00:00:02,000\0bad", 1024).is_err());
    assert!(normalize_subtitle_to_utf8(b"plain text without cues", 1024).is_err());
    assert!(normalize_subtitle_to_utf8(vtt, 10).is_err());
}

#[rstest]
#[case("en", "eng", "en", "English")]
#[case("eng", "eng", "en", "English")]
#[case("hi", "hin", "hi", "Hindi")]
#[case("HIN", "hin", "hi", "Hindi")]
#[case("es", "spa", "es", "Spanish")]
#[case("de", "deu", "de", "German")]
#[case("ta", "tam", "ta", "Tamil")]
fn subtitle_language_normalizes_iso_codes(
    #[case] input: &str,
    #[case] iso2: &str,
    #[case] os_code: &str,
    #[case] display: &str,
) {
    let lang = SubtitleLanguage::parse(input).expect("valid lang");
    assert_eq!(lang.iso639_2(), iso2);
    assert_eq!(lang.opensubtitles_code(), os_code);
    assert_eq!(lang.display_name(), display);
}

#[test]
fn subtitle_language_rejects_invalid_tokens() {
    assert!(SubtitleLanguage::parse("").is_err());
    assert!(SubtitleLanguage::parse("e").is_err());
    assert!(SubtitleLanguage::parse("engl").is_err());
    assert!(SubtitleLanguage::parse("12").is_err());
    assert!(SubtitleLanguage::parse("e!").is_err());
}

#[rstest]
#[case("api.opensubtitles.com", true)]
#[case("vip-api.opensubtitles.com", true)]
#[case("eu.opensubtitles.com", true)]
#[case("evil.com", false)]
#[case("opensubtitles.com.evil.com", false)]
#[case("https://api.opensubtitles.com", false)]
#[case("api.opensubtitles.com:8080", false)]
#[case("api.opensubtitles.com/api/v1", false)]
#[case("user@api.opensubtitles.com", false)]
#[case("api.opensubtitles.com ", false)]
fn validate_opensubtitles_base_host_blocks_ssrf(#[case] host: &str, #[case] ok: bool) {
    assert_eq!(validate_opensubtitles_base_host(host).is_ok(), ok);
}

#[test]
fn rank_subtitle_candidates_orders_hash_episode_trusted_human_rating_downloads() {
    let en = SubtitleLanguage::parse("eng").expect("lang");
    let query = SubtitleSearchQuery {
        moviehash: Some("0000000000020000".to_owned()),
        moviebytesize: Some(131_072),
        imdb_id: None,
        tmdb_id: None,
        title: Some("Show".to_owned()),
        year: Some(2024),
        is_episode: true,
        season_number: Some(1),
        episode_number: Some(2),
        languages: vec![en.clone()],
        exclude_hearing_impaired: false,
        exclude_machine_translated: false,
    };
    let mk = |id: u64,
              hash_match: bool,
              ep: Option<u32>,
              trusted: bool,
              mt: bool,
              rating: f32,
              dls: u64| SubtitleCandidate {
        file_id: id,
        language: en.clone(),
        release: format!("rel-{id}"),
        source: SubtitleSource::OpenSubtitles,
        moviehash_match: hash_match,
        season_number: Some(1),
        episode_number: ep,
        from_trusted: trusted,
        machine_translated: mt,
        ai_translated: false,
        hearing_impaired: false,
        ratings: rating,
        download_count: dls,
    };
    let ranked = rank_subtitle_candidates(
        vec![
            mk(1, false, Some(2), false, true, 9.0, 1000),
            mk(2, false, Some(2), false, false, 7.0, 50),
            mk(3, false, Some(2), true, false, 5.0, 10),
            mk(4, false, Some(1), true, false, 9.9, 9999),
            mk(5, true, Some(2), false, false, 1.0, 1),
        ],
        &query,
    );
    let ids: Vec<u64> = ranked.iter().map(|c| c.file_id).collect();
    assert_eq!(ids, vec![5, 3, 2, 1, 4]);
}

#[test]
fn sanitize_track_title_strips_controls_and_caps_64_chars() {
    let en = SubtitleLanguage::parse("en").expect("lang");
    assert_eq!(sanitize_track_title(" \r\n\t ", &en), "English");
    let long = format!("Line1\nLine2 {}", "A".repeat(80));
    let cleaned = sanitize_track_title(&long, &en);
    assert!(!cleaned.contains('\n'));
    assert!(cleaned.chars().count() <= 64);
}

#[test]
fn build_ffmpeg_mux_args_mp4_skips_bitmap_sets_mov_text_metadata_and_faststart() {
    let en = SubtitleLanguage::parse("en").expect("en");
    let hi = SubtitleLanguage::parse("hi").expect("hi");
    let embedded = vec![
        StreamSubtitleInfo {
            stream_index: 2,
            codec_name: "subrip".to_owned(),
            language: Some("eng".to_owned()),
            title: Some("Provider Eng".to_owned()),
            is_bitmap: false,
        },
        StreamSubtitleInfo {
            stream_index: 3,
            codec_name: "dvb_subtitle".to_owned(),
            language: Some("fra".to_owned()),
            title: None,
            is_bitmap: true,
        },
    ];
    let external = vec![ExternalSubtitleInput {
        path: Path::new("sub_hi.srt").to_path_buf(),
        language: hi,
        title: "Hindi (OpenSubtitles)".to_owned(),
        format: NormalizedSubtitleFormat::Srt,
        offset_ms: -1500,
    }];

    let (args, warnings) = build_ffmpeg_mux_args(
        Path::new("raw.part"),
        &embedded,
        &external,
        Path::new("out.mp4"),
        OutputContainer::Mp4,
        false,
    );
    let s = os_vec(&args);
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].contains("dvb_subtitle"));
    assert!(s.windows(2).any(|w| w == ["-protocol_whitelist", "file"]));
    assert!(s.windows(2).any(|w| w == ["-itsoffset", "-1.500"]));
    assert!(s.windows(2).any(|w| w == ["-c:v", "copy"]));
    assert!(s.windows(2).any(|w| w == ["-c:a", "copy"]));
    assert!(s.windows(2).any(|w| w == ["-movflags", "+faststart"]));
    assert!(s.windows(2).any(|w| w == ["-c:s:0", "mov_text"]));
    assert!(s.windows(2).any(|w| w == ["-c:s:1", "mov_text"]));
    assert!(s.windows(2).any(|w| w == ["-disposition:s:0", "0"]));
    assert!(s.windows(2).any(|w| w == ["-disposition:s:1", "0"]));
    assert!(s
        .windows(2)
        .any(|w| w == ["-metadata:s:s:1", "language=hin"]));
    assert!(!s.iter().any(|a| a == "-vf"));
    let _ = en;
}

#[test]
fn build_ffmpeg_mux_args_mkv_preserves_bitmap_uses_copy_no_faststart_and_default_track() {
    let embedded = vec![StreamSubtitleInfo {
        stream_index: 2,
        codec_name: "hdmv_pgs_subtitle".to_owned(),
        language: Some("jpn".to_owned()),
        title: Some("PGS".to_owned()),
        is_bitmap: true,
    }];
    let (args, warnings) = build_ffmpeg_mux_args(
        Path::new("raw.part"),
        &embedded,
        &[],
        Path::new("out.mkv"),
        OutputContainer::Mkv,
        true,
    );
    let s = os_vec(&args);
    assert_eq!(warnings, Vec::<String>::new());
    assert!(s.windows(2).any(|w| w == ["-c:s:0", "copy"]));
    assert!(s.windows(2).any(|w| w == ["-disposition:s:0", "default"]));
    assert!(!s.iter().any(|a| a == "+faststart"));
}

#[test]
fn v4_resume_spec_without_subtitle_fields_deserializes_with_defaults() {
    let legacy_json = serde_json::json!({
        "vod_id": "v1",
        "show_title": "Legacy Show",
        "season_number": 1,
        "episode_number": 2,
        "language": "English",
        "quality": 1080,
        "source_file": {
            "id": "f1",
            "video_id": "v1",
            "series_id": "e2",
            "name": "1080p",
            "cmd": "cmd1",
            "protocol": "hls",
            "quality": 1080
        },
        "output_root": "D:/Downloads",
        "max_connections": 8,
        "chunk_size_mb": 4
    });
    let spec: ResumeSpec = serde_json::from_value(legacy_json).expect("v4 compat");
    assert_eq!(spec.container, OutputContainer::Mp4);
    assert_eq!(
        spec.subtitle_policy,
        SubtitlePolicy::FallbackToOpenSubtitles
    );
    assert_eq!(spec.subtitle_languages, vec![]);
}

#[rstest]
#[case("movie.mkv", None, Some(OutputContainer::Mkv))]
#[case("movie.MP4", None, Some(OutputContainer::Mp4))]
#[case("movie.m4v", None, Some(OutputContainer::Mp4))]
#[case("movie.mkv", Some(OutputContainer::Mkv), Some(OutputContainer::Mkv))]
#[case("movie.mp4", Some(OutputContainer::Mp4), Some(OutputContainer::Mp4))]
#[case("movie.mkv", Some(OutputContainer::Mp4), None)]
#[case("movie.mp4", Some(OutputContainer::Mkv), None)]
#[case("movie.avi", None, None)]
fn resolve_attach_container_infers_and_rejects_mismatches(
    #[case] path: &str,
    #[case] requested: Option<OutputContainer>,
    #[case] expected: Option<OutputContainer>,
) {
    let result = app_domain::subtitle::resolve_attach_container(Path::new(path), requested);
    match expected {
        Some(c) => assert_eq!(result.expect("matching container"), c),
        None => assert!(result.is_err(), "expected error for {path} / {requested:?}"),
    }
}
