//! WHAT: Tests for pure HLS manifest validation and variant selection.
//! WHY:  Rejects unsupported/encrypted/live playlists early and resolves exact segment lists.
//! FLOW: Raw M3U8 text + base URL -> `parse_hls_playlist` -> Variant URL or segments + duration.

use app_domain::hls::{parse_hls_playlist, HlsPlaylist};
use app_domain::value_objects::{MediaUrl, QualityHeight};

const MASTER_M3U8: &str = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720
720/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=4500000,RESOLUTION=1920x1080
1080_low/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=6000000,RESOLUTION=1920x1080
1080_high/index.m3u8
";

const VALID_MEDIA_M3U8: &str = "\
#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:6
#EXTINF:5.5,
seg_001.ts
#EXTINF:4.25,
https://cdn.example.test/seg_002.ts
#EXT-X-ENDLIST
";

#[test]
fn master_playlist_selects_highest_bandwidth_for_requested_height() {
    let base = MediaUrl::parse("https://media.example.test/stream/master.m3u8").unwrap();
    let parsed =
        parse_hls_playlist(MASTER_M3U8, &base, Some(QualityHeight::new(1080).unwrap())).unwrap();
    match parsed {
        HlsPlaylist::MasterVariant {
            url,
            bandwidth,
            height,
            ..
        } => {
            assert_eq!(
                url.as_str(),
                "https://media.example.test/stream/1080_high/index.m3u8"
            );
            assert_eq!(bandwidth, 6_000_000);
            assert_eq!(height, 1080);
        }
        other @ HlsPlaylist::Media { .. } => {
            panic!("expected MasterVariant, got {other:?}")
        }
    }
}

#[test]
fn media_playlist_resolves_relative_urls_and_sums_extinf() {
    let base = MediaUrl::parse("https://media.example.test/stream/1080/index.m3u8").unwrap();
    let parsed = parse_hls_playlist(VALID_MEDIA_M3U8, &base, None).unwrap();
    match parsed {
        HlsPlaylist::Media {
            segments,
            total_duration_secs,
        } => {
            assert_eq!(segments.len(), 2);
            assert_eq!(
                segments[0].as_str(),
                "https://media.example.test/stream/1080/seg_001.ts"
            );
            assert_eq!(segments[1].as_str(), "https://cdn.example.test/seg_002.ts");
            assert!((total_duration_secs - 9.75).abs() < 1e-4);
        }
        other @ HlsPlaylist::MasterVariant { .. } => {
            panic!("expected Media, got {other:?}")
        }
    }
}

#[test]
fn rejects_non_extm3u_and_unsupported_directives() {
    let base = MediaUrl::parse("https://media.example.test/stream/index.m3u8").unwrap();
    let cases = [
        "<html>not a playlist</html>",
        "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"key.bin\"\n#EXTINF:5,\nseg.ts\n#EXT-X-ENDLIST\n",
        "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:5,\nseg.ts\n#EXT-X-ENDLIST\n",
        "#EXTM3U\n#EXT-X-BYTERANGE:100@0\n#EXTINF:5,\nseg.ts\n#EXT-X-ENDLIST\n",
        "#EXTM3U\n#EXT-X-DISCONTINUITY\n#EXTINF:5,\nseg.ts\n#EXT-X-ENDLIST\n",
        "#EXTM3U\n#EXTINF:5,\nseg.ts\n",
        "#EXTM3U\n#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"a\",NAME=\"eng\"\n#EXT-X-STREAM-INF:BANDWIDTH=1000,RESOLUTION=1920x1080,AUDIO=\"a\"\nv.m3u8\n",
    ];
    for body in cases {
        assert!(
            parse_hls_playlist(body, &base, None).is_err(),
            "should reject: {body}"
        );
    }
}

#[test]
fn rejects_key_method_none_being_false_positive() {
    let base = MediaUrl::parse("https://media.example.test/stream/index.m3u8").unwrap();
    let body = "\
#EXTM3U
#EXT-X-KEY:METHOD=NONE
#EXTINF:4.0,
seg_001.ts
#EXT-X-ENDLIST
";
    assert!(parse_hls_playlist(body, &base, None).is_ok());
}

#[test]
fn master_playlist_allows_subtitle_renditions_as_metadata() {
    let base = MediaUrl::parse("https://media.example.test/stream/master.m3u8").unwrap();
    let body = "\
#EXTM3U
#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"English\",LANGUAGE=\"en\",URI=\"subs_en.m3u8\"
#EXT-X-STREAM-INF:BANDWIDTH=4500000,RESOLUTION=1920x1080,SUBTITLES=\"subs\"
1080/index.m3u8
";
    let parsed =
        parse_hls_playlist(body, &base, Some(QualityHeight::new(1080).unwrap())).expect("ok");
    match parsed {
        HlsPlaylist::MasterVariant { subtitles, .. } => {
            assert_eq!(subtitles.len(), 1);
            assert_eq!(subtitles[0].name, "English");
            assert_eq!(
                subtitles[0]
                    .language
                    .as_ref()
                    .map(app_domain::subtitle::SubtitleLanguage::iso639_2),
                Some("eng")
            );
        }
        other @ HlsPlaylist::Media { .. } => panic!("expected MasterVariant, got {other:?}"),
    }
}

#[test]
fn parse_hls_subtitle_payload_handles_playlist_and_direct_webvtt() {
    use app_domain::hls::{parse_hls_subtitle_payload, HlsSubtitlePayload};

    let base = MediaUrl::parse("https://media.example.test/subs/en.m3u8").unwrap();
    let playlist = "\
#EXTM3U
#EXT-X-TARGETDURATION:10
#EXTINF:5.0,
seg_0.vtt
#EXTINF:5.0,
seg_1.vtt
#EXT-X-ENDLIST
";
    match parse_hls_subtitle_payload(playlist, &base).unwrap() {
        HlsSubtitlePayload::Segments(urls) => {
            assert_eq!(urls.len(), 2);
            assert_eq!(
                urls[0].as_str(),
                "https://media.example.test/subs/seg_0.vtt"
            );
            assert_eq!(
                urls[1].as_str(),
                "https://media.example.test/subs/seg_1.vtt"
            );
        }
        other @ HlsSubtitlePayload::Direct(_) => panic!("expected Segments, got {other:?}"),
    }

    let direct = "\u{feff}WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nHello\n";
    match parse_hls_subtitle_payload(direct, &base).unwrap() {
        HlsSubtitlePayload::Direct(body) => assert!(body.starts_with("WEBVTT")),
        other @ HlsSubtitlePayload::Segments(_) => panic!("expected Direct, got {other:?}"),
    }
}

#[test]
fn concat_webvtt_segments_strips_repeated_headers_and_timestamp_maps() {
    use app_domain::hls::concat_webvtt_segments;

    let s1 = "\u{feff}WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:900000\n\n00:00:01.000 --> 00:00:02.000\nLine 1\n".to_owned();
    let s2 = "WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:900000\n\n00:00:03.000 --> 00:00:04.000\nLine 2\n".to_owned();
    let merged = concat_webvtt_segments(&[s1, s2]);
    assert!(merged.starts_with("WEBVTT\n"));
    assert_eq!(merged.matches("WEBVTT").count(), 1);
    assert!(merged.contains("Line 1"));
    assert!(merged.contains("Line 2"));
    assert!(!merged.starts_with('\u{feff}'));
}

#[test]
fn master_playlist_falls_back_to_best_available_variant_when_target_missing() {
    let base = MediaUrl::parse("https://media.example.test/stream/master.m3u8").unwrap();
    let only_720 = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=1510000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\"
720/index.m3u8
";
    match parse_hls_playlist(only_720, &base, Some(QualityHeight::new(1080).unwrap())).unwrap() {
        HlsPlaylist::MasterVariant { height, url, .. } => {
            assert_eq!(height, 720);
            assert_eq!(
                url.as_str(),
                "https://media.example.test/stream/720/index.m3u8"
            );
        }
        other @ HlsPlaylist::Media { .. } => panic!("expected MasterVariant, got {other:?}"),
    }

    let mixed = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=900000,RESOLUTION=1024x576
576/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=1500000,RESOLUTION=1280x720
720/index.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=9000000,RESOLUTION=3840x2160
2160/index.m3u8
";
    match parse_hls_playlist(mixed, &base, Some(QualityHeight::new(1080).unwrap())).unwrap() {
        HlsPlaylist::MasterVariant { height, .. } => assert_eq!(height, 720),
        other @ HlsPlaylist::Media { .. } => panic!("expected MasterVariant, got {other:?}"),
    }

    let only_4k = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=9000000,RESOLUTION=3840x2160
2160/index.m3u8
";
    match parse_hls_playlist(only_4k, &base, Some(QualityHeight::new(1080).unwrap())).unwrap() {
        HlsPlaylist::MasterVariant { height, .. } => assert_eq!(height, 2160),
        other @ HlsPlaylist::Media { .. } => panic!("expected MasterVariant, got {other:?}"),
    }
}
