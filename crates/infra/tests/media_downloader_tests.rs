//! WHAT: `wiremock` tests for IDM parallel Range downloads, resume, AIMD, and parallel HLS.
//! WHY:  Verifies zero-copy offset integrity, 200 fallback, 429/458 step-down, and HLS order.
//! FLOW: Local `wiremock` server -> `ParallelMediaDownloader` -> Exact byte & behavior checks.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use app_domain::chunk_planner::ParallelDownloadConfig;
use app_domain::download::DownloadProgress;
use app_domain::error::DomainError;
use app_domain::ports::MediaDownloaderPort;
use app_domain::value_objects::{MediaUrl, QualityHeight};
use app_infra::media_downloader::{build_media_clients, ParallelMediaDownloader};
use sha1::{Digest, Sha1};
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn make_payload(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| u8::try_from((i * 31 + 17) % 251).expect("fits u8"))
        .collect()
}

fn sha1_hex(bytes: &[u8]) -> String {
    let mut h = Sha1::new();
    h.update(bytes);
    hex::encode(h.finalize())
}

fn parse_req_range(req: &Request, total: usize) -> Option<(usize, usize)> {
    let raw = req.headers.get("range")?.to_str().ok()?;
    let spec = raw.strip_prefix("bytes=")?;
    let (s, e) = spec.split_once('-')?;
    let start = s.parse::<usize>().ok()?;
    let end = if e.is_empty() {
        total - 1
    } else {
        e.parse::<usize>().ok()?.min(total - 1)
    };
    (start <= end && start < total).then_some((start, end))
}

fn downloader() -> ParallelMediaDownloader {
    let (std_client, loopback_client) = build_media_clients().expect("media clients");
    ParallelMediaDownloader::new(std_client, loopback_client)
        .with_retry_delays(Duration::from_millis(2), Duration::from_millis(10))
}

struct RangeResponder {
    payload: Arc<Vec<u8>>,
    delay_first_chunk: bool,
    etag: String,
}

impl Respond for RangeResponder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let total = self.payload.len();
        if let Some((start, end)) = parse_req_range(req, total) {
            let mut resp = ResponseTemplate::new(206)
                .insert_header("Content-Range", format!("bytes {start}-{end}/{total}"))
                .insert_header("ETag", self.etag.as_str())
                .set_body_bytes(self.payload[start..=end].to_vec());
            if self.delay_first_chunk && start == 4096 {
                resp = resp.set_delay(Duration::from_millis(55));
            }
            resp
        } else {
            ResponseTemplate::new(200)
                .insert_header("ETag", self.etag.as_str())
                .set_body_bytes((*self.payload).clone())
        }
    }
}

#[tokio::test]
async fn direct_range_parallel_downloads_chunks_out_of_order_and_assembles_exact_bytes() {
    let payload = Arc::new(make_payload(256 * 1024));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/movie.mp4"))
        .respond_with(RangeResponder {
            payload: Arc::clone(&payload),
            delay_first_chunk: true,
            etag: "\"v1\"".to_owned(),
        })
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let url = MediaUrl::parse(&format!("{}/movie.mp4", server.uri())).unwrap();
    let (tx, mut rx) = mpsc::channel::<DownloadProgress>(128);
    let cfg = ParallelDownloadConfig {
        max_connections: 4,
        min_parallel_bytes: 32 * 1024,
        min_chunk_bytes: 16 * 1024,
        max_chunk_bytes: 32 * 1024,
        max_chunk_retries: 4,
    };

    let result = downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let mut saw_progress = false;
    while rx.try_recv().is_ok() {
        saw_progress = true;
    }
    assert!(saw_progress);
    assert_eq!(result.bytes_written, payload.len() as u64);

    let disk = std::fs::read(&dest).unwrap();
    assert_eq!(sha1_hex(&disk), sha1_hex(&payload));
}

#[tokio::test]
async fn direct_range_falls_back_cleanly_when_server_returns_200_ignoring_range() {
    let payload = make_payload(64 * 1024);
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = Arc::clone(&hits);
    let p_clone = payload.clone();
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/stream.mp4"))
        .respond_with(move |_: &Request| {
            hits_c.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_bytes(p_clone.clone())
        })
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let url = MediaUrl::parse(&format!("{}/stream.mp4", server.uri())).unwrap();
    let (tx, _rx) = mpsc::channel(32);

    downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            ParallelDownloadConfig::default(),
            Uuid::new_v4(),
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(hits.load(Ordering::SeqCst), 1);
    assert_eq!(std::fs::read(&dest).unwrap(), payload);
}

struct EtagFlipResponder {
    payload: Arc<Vec<u8>>,
    range_calls: AtomicUsize,
}

impl Respond for EtagFlipResponder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let total = self.payload.len();
        if let Some((start, end)) = parse_req_range(req, total) {
            if start == 0 {
                return ResponseTemplate::new(206)
                    .insert_header("Content-Range", format!("bytes {start}-{end}/{total}"))
                    .insert_header("ETag", "\"v1\"")
                    .set_body_bytes(self.payload[start..=end].to_vec());
            }
            let n = self.range_calls.fetch_add(1, Ordering::SeqCst);
            if n == 1 {
                // Simulate file changed on server: If-Range mismatch triggers 200 OK full body.
                return ResponseTemplate::new(200)
                    .insert_header("ETag", "\"v2\"")
                    .set_body_bytes((*self.payload).clone());
            }
            ResponseTemplate::new(206)
                .insert_header("Content-Range", format!("bytes {start}-{end}/{total}"))
                .insert_header("ETag", "\"v1\"")
                .set_body_bytes(self.payload[start..=end].to_vec())
        } else {
            ResponseTemplate::new(200).set_body_bytes((*self.payload).clone())
        }
    }
}

#[tokio::test]
async fn direct_range_restarts_sequentially_if_etag_changes_mid_download() {
    let payload = Arc::new(make_payload(128 * 1024));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/changing.mp4"))
        .respond_with(EtagFlipResponder {
            payload: Arc::clone(&payload),
            range_calls: AtomicUsize::new(0),
        })
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let url = MediaUrl::parse(&format!("{}/changing.mp4", server.uri())).unwrap();
    let (tx, _rx) = mpsc::channel(64);
    let cfg = ParallelDownloadConfig {
        max_connections: 2,
        min_parallel_bytes: 32 * 1024,
        min_chunk_bytes: 16 * 1024,
        max_chunk_bytes: 32 * 1024,
        max_chunk_retries: 4,
    };

    downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(std::fs::read(&dest).unwrap(), *payload);
}

struct ThrottleResponder {
    payload: Arc<Vec<u8>>,
    throttle_count: AtomicUsize,
}

impl Respond for ThrottleResponder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let total = self.payload.len();
        if let Some((start, end)) = parse_req_range(req, total) {
            if start > 0 {
                let n = self.throttle_count.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    return ResponseTemplate::new(429).insert_header("Retry-After", "0");
                }
                if n == 1 {
                    return ResponseTemplate::new(458);
                }
            }
            ResponseTemplate::new(206)
                .insert_header("Content-Range", format!("bytes {start}-{end}/{total}"))
                .insert_header("ETag", "\"t1\"")
                .set_body_bytes(self.payload[start..=end].to_vec())
        } else {
            ResponseTemplate::new(200).set_body_bytes((*self.payload).clone())
        }
    }
}

#[tokio::test]
async fn adaptive_limiter_steps_down_on_http_429_and_458_and_completes_download() {
    let payload = Arc::new(make_payload(160 * 1024));
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/limited.mp4"))
        .respond_with(ThrottleResponder {
            payload: Arc::clone(&payload),
            throttle_count: AtomicUsize::new(0),
        })
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let url = MediaUrl::parse(&format!("{}/limited.mp4", server.uri())).unwrap();
    let (tx, mut rx) = mpsc::channel(128);
    let cfg = ParallelDownloadConfig {
        max_connections: 4,
        min_parallel_bytes: 32 * 1024,
        min_chunk_bytes: 16 * 1024,
        max_chunk_bytes: 32 * 1024,
        max_chunk_retries: 4,
    };

    downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let mut saw_throttle = false;
    while let Ok(p) = rx.try_recv() {
        if p.throttle_notice.is_some() {
            saw_throttle = true;
        }
    }
    assert!(saw_throttle);
    assert_eq!(std::fs::read(&dest).unwrap(), *payload);
}

#[tokio::test]
async fn direct_range_resumes_from_checkpoint_skipping_completed_chunks() {
    let payload = Arc::new(make_payload(160 * 1024));
    let server = MockServer::start().await;
    let cancel = CancellationToken::new();
    let cancel_c = cancel.clone();
    let completed_before_cancel = Arc::new(AtomicUsize::new(0));
    let cbc = Arc::clone(&completed_before_cancel);

    let p_clone = Arc::clone(&payload);
    Mock::given(method("GET"))
        .and(path("/resume.mp4"))
        .respond_with(move |req: &Request| {
            let total = p_clone.len();
            if let Some((start, end)) = parse_req_range(req, total) {
                if start > 0 {
                    let count = cbc.fetch_add(1, Ordering::SeqCst);
                    if count == 2 {
                        cancel_c.cancel();
                    }
                }
                ResponseTemplate::new(206)
                    .insert_header("Content-Range", format!("bytes {start}-{end}/{total}"))
                    .insert_header("ETag", "\"resume-v1\"")
                    .set_body_bytes(p_clone[start..=end].to_vec())
            } else {
                ResponseTemplate::new(200).set_body_bytes((*p_clone).clone())
            }
        })
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let url = MediaUrl::parse(&format!("{}/resume.mp4", server.uri())).unwrap();
    let cfg = ParallelDownloadConfig {
        max_connections: 1,
        min_parallel_bytes: 32 * 1024,
        min_chunk_bytes: 32 * 1024,
        max_chunk_bytes: 32 * 1024,
        max_chunk_retries: 4,
    };

    let (tx1, _rx1) = mpsc::channel(64);
    let err = downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx1,
            cancel,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        DomainError::Paused {
            resumable: true,
            ..
        }
    ));
    assert!(tmp.path().join("checkpoint.json").exists());

    // Clear received requests before resuming.
    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/resume.mp4"))
        .respond_with(RangeResponder {
            payload: Arc::clone(&payload),
            delay_first_chunk: false,
            etag: "\"resume-v1\"".to_owned(),
        })
        .mount(&server)
        .await;

    let (tx2, _rx2) = mpsc::channel(64);
    downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx2,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let resumed_ranges: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter_map(|r| r.headers.get("range")?.to_str().ok().map(ToOwned::to_owned))
        .collect();
    // Probe (0-4095) + ONLY remaining chunks (must NOT re-fetch completed chunk at 4096-36863).
    assert!(!resumed_ranges.iter().any(|r| r.starts_with("bytes=4096-")));
    assert_eq!(std::fs::read(&dest).unwrap(), *payload);
}

fn ts_segment(tag: u8) -> Vec<u8> {
    let mut bytes = vec![tag; 188];
    bytes[0] = 0x47;
    bytes
}

#[tokio::test]
async fn hls_parallel_buffer_unordered_commits_segments_in_strict_order_with_delayed_seg0() {
    let server = MockServer::start().await;
    let playlist = "\
#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:2
#EXTINF:1.0,
seg0.ts
#EXTINF:1.0,
seg1.ts
#EXTINF:1.0,
seg2.ts
#EXTINF:1.0,
seg3.ts
#EXTINF:1.0,
seg4.ts
#EXTINF:1.0,
seg5.ts
#EXT-X-ENDLIST
";
    Mock::given(method("GET"))
        .and(path("/index.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(playlist))
        .mount(&server)
        .await;

    for idx in 0u8..6 {
        let delay = if idx == 0 {
            Duration::from_millis(60)
        } else {
            Duration::from_millis(2)
        };
        Mock::given(method("GET"))
            .and(path(format!("/seg{idx}.ts")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(delay)
                    .set_body_bytes(ts_segment(idx + 1)),
            )
            .mount(&server)
            .await;
    }

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let url = MediaUrl::parse(&format!("{}/index.m3u8", server.uri())).unwrap();
    let (tx, _rx) = mpsc::channel(64);
    let result = downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            ParallelDownloadConfig::default(),
            Uuid::new_v4(),
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let mut expected = Vec::new();
    for idx in 0u8..6 {
        expected.extend_from_slice(&ts_segment(idx + 1));
    }
    assert_eq!(std::fs::read(&dest).unwrap(), expected);
    assert!((result.expected_duration_secs.unwrap() - 6.0).abs() < 1e-4);

    let leftover_ts: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".ts"))
        .collect();
    assert_eq!(leftover_ts.len(), 0);
}

#[tokio::test]
async fn hls_segment_retries_503_and_rejects_bad_sync_byte_without_retry() {
    let server = MockServer::start().await;
    let hits_retry = Arc::new(AtomicUsize::new(0));
    let hr = Arc::clone(&hits_retry);
    let hits_bad = Arc::new(AtomicUsize::new(0));
    let hb = Arc::clone(&hits_bad);

    let playlist_ok = "#EXTM3U\n#EXTINF:1.0,\nseg0.ts\n#EXT-X-ENDLIST\n";
    Mock::given(path("/ok.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(playlist_ok))
        .mount(&server)
        .await;
    Mock::given(path("/seg0.ts"))
        .respond_with(move |_: &Request| {
            if hr.fetch_add(1, Ordering::SeqCst) == 0 {
                ResponseTemplate::new(503)
            } else {
                ResponseTemplate::new(200).set_body_bytes(ts_segment(9))
            }
        })
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("ok.part");
    let url = MediaUrl::parse(&format!("{}/ok.m3u8", server.uri())).unwrap();
    let (tx, _rx) = mpsc::channel(16);
    downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            ParallelDownloadConfig::default(),
            Uuid::new_v4(),
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(hits_retry.load(Ordering::SeqCst), 2);

    let playlist_bad = "#EXTM3U\n#EXTINF:1.0,\nbad.ts\n#EXT-X-ENDLIST\n";
    Mock::given(path("/bad.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(playlist_bad))
        .mount(&server)
        .await;
    Mock::given(path("/bad.ts"))
        .respond_with(move |_: &Request| {
            hb.fetch_add(1, Ordering::SeqCst);
            ResponseTemplate::new(200).set_body_bytes(b"NOT_MPEG_TS".to_vec())
        })
        .mount(&server)
        .await;

    let bad_url = MediaUrl::parse(&format!("{}/bad.m3u8", server.uri())).unwrap();
    let (tx2, _rx2) = mpsc::channel(16);
    let err = downloader()
        .download_to_raw(
            &bad_url,
            &tmp.path().join("bad.part"),
            QualityHeight::new(1080).unwrap(),
            ParallelDownloadConfig::default(),
            Uuid::new_v4(),
            tx2,
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, DomainError::InvalidSegment(_)));
    assert_eq!(hits_bad.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn hls_rejects_encrypted_or_live_manifest() {
    let server = MockServer::start().await;
    Mock::given(path("/enc.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k.bin\"\n#EXTINF:1,\ns.ts\n#EXT-X-ENDLIST\n",
        ))
        .mount(&server)
        .await;
    Mock::given(path("/live.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string("#EXTM3U\n#EXTINF:1,\ns.ts\n"))
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    for route in ["/enc.m3u8", "/live.m3u8"] {
        let url = MediaUrl::parse(&format!("{}{route}", server.uri())).unwrap();
        let (tx, _rx) = mpsc::channel(8);
        assert!(downloader()
            .download_to_raw(
                &url,
                &tmp.path().join("out.part"),
                QualityHeight::new(1080).unwrap(),
                ParallelDownloadConfig::default(),
                Uuid::new_v4(),
                tx,
                CancellationToken::new(),
            )
            .await
            .is_err());
    }
}

#[tokio::test]
async fn direct_range_resumes_without_etag_using_first_4096_sha1_across_rotated_url() {
    let payload = Arc::new(make_payload(160 * 1024));
    let server = MockServer::start().await;
    let cancel = CancellationToken::new();
    let cancel_c = cancel.clone();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = Arc::clone(&hits);
    let p1 = Arc::clone(&payload);
    Mock::given(method("GET"))
        .and(path("/token1/video.mp4"))
        .respond_with(move |req: &Request| {
            let total = p1.len();
            if let Some((start, end)) = parse_req_range(req, total) {
                if start > 0 && hits_c.fetch_add(1, Ordering::SeqCst) == 1 {
                    cancel_c.cancel();
                }
                ResponseTemplate::new(206)
                    .insert_header("Content-Range", format!("bytes {start}-{end}/{total}"))
                    .set_body_bytes(p1[start..=end].to_vec())
            } else {
                ResponseTemplate::new(200).set_body_bytes((*p1).clone())
            }
        })
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let cfg = ParallelDownloadConfig {
        max_connections: 1,
        min_parallel_bytes: 32 * 1024,
        min_chunk_bytes: 32 * 1024,
        max_chunk_bytes: 32 * 1024,
        max_chunk_retries: 4,
    };
    let url1 = MediaUrl::parse(&format!("{}/token1/video.mp4", server.uri())).unwrap();
    let (tx1, _rx1) = mpsc::channel(32);
    let err = downloader()
        .download_to_raw(
            &url1,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx1,
            cancel,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        DomainError::Paused {
            resumable: true,
            ..
        }
    ));

    server.reset().await;
    Mock::given(method("GET"))
        .and(path("/token2/video.mp4"))
        .respond_with(move |req: &Request| {
            let total = payload.len();
            let (start, end) = parse_req_range(req, total).unwrap();
            ResponseTemplate::new(206)
                .insert_header("Content-Range", format!("bytes {start}-{end}/{total}"))
                .set_body_bytes(payload[start..=end].to_vec())
        })
        .mount(&server)
        .await;

    let url2 = MediaUrl::parse(&format!("{}/token2/video.mp4", server.uri())).unwrap();
    let (tx2, _rx2) = mpsc::channel(32);
    let done = downloader()
        .download_to_raw(
            &url2,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx2,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let ranges: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .filter_map(|r| r.headers.get("range")?.to_str().ok().map(ToOwned::to_owned))
        .collect();
    assert!(
        !ranges.iter().any(|r| r.starts_with("bytes=4096-")),
        "completed chunk must be skipped on rotated URL: {ranges:?}"
    );
    assert_eq!(done.bytes_written, 160 * 1024);
}

#[tokio::test]
async fn direct_range_wipes_and_restarts_when_first_4096_sha1_mismatches() {
    let payload_v1 = Arc::new(make_payload(128 * 1024));
    let mut v2 = make_payload(128 * 1024);
    v2[0] ^= 0xFF;
    let payload_v2 = Arc::new(v2);

    let server = MockServer::start().await;
    let cancel = CancellationToken::new();
    let cancel_c = cancel.clone();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_c = Arc::clone(&hits);
    let p1 = Arc::clone(&payload_v1);
    Mock::given(method("GET"))
        .and(path("/movie.mp4"))
        .respond_with(move |req: &Request| {
            let total = p1.len();
            let (start, end) = parse_req_range(req, total).unwrap();
            if start > 0 && hits_c.fetch_add(1, Ordering::SeqCst) == 1 {
                cancel_c.cancel();
            }
            ResponseTemplate::new(206)
                .insert_header("Content-Range", format!("bytes {start}-{end}/{total}"))
                .set_body_bytes(p1[start..=end].to_vec())
        })
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let cfg = ParallelDownloadConfig {
        max_connections: 1,
        min_parallel_bytes: 32 * 1024,
        min_chunk_bytes: 32 * 1024,
        max_chunk_bytes: 32 * 1024,
        max_chunk_retries: 4,
    };
    let url = MediaUrl::parse(&format!("{}/movie.mp4", server.uri())).unwrap();
    let (tx1, _rx1) = mpsc::channel(32);
    assert!(downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx1,
            cancel
        )
        .await
        .is_err());

    server.reset().await;
    let p2 = Arc::clone(&payload_v2);
    Mock::given(method("GET"))
        .and(path("/movie.mp4"))
        .respond_with(move |req: &Request| {
            let total = p2.len();
            let (start, end) = parse_req_range(req, total).unwrap();
            ResponseTemplate::new(206)
                .insert_header("Content-Range", format!("bytes {start}-{end}/{total}"))
                .set_body_bytes(p2[start..=end].to_vec())
        })
        .mount(&server)
        .await;

    let (tx2, _rx2) = mpsc::channel(32);
    downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx2,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(
        sha1_hex(&std::fs::read(&dest).unwrap()),
        sha1_hex(&payload_v2)
    );
}

async fn mount_five_seg_playlist(server: &MockServer, cancel_at: Option<(u8, CancellationToken)>) {
    let playlist = "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:2\n\
#EXTINF:1.0,\nseg0.ts\n#EXTINF:1.0,\nseg1.ts\n#EXTINF:1.0,\nseg2.ts\n\
#EXTINF:1.0,\nseg3.ts\n#EXTINF:1.0,\nseg4.ts\n#EXT-X-ENDLIST\n";
    Mock::given(method("GET"))
        .and(path("/mid.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(playlist))
        .mount(server)
        .await;
    for idx in 0u8..5 {
        let trig = cancel_at.clone();
        Mock::given(method("GET"))
            .and(path(format!("/seg{idx}.ts")))
            .respond_with(move |_: &Request| {
                if let Some((target, ref tok)) = trig {
                    if idx == target {
                        tok.cancel();
                    }
                }
                ResponseTemplate::new(200).set_body_bytes(ts_segment(idx + 10))
            })
            .mount(server)
            .await;
    }
}

#[tokio::test]
async fn hls_resumes_mid_playlist_from_checkpoint_and_truncates_dirty_tail() {
    let server = MockServer::start().await;
    let cancel = CancellationToken::new();
    mount_five_seg_playlist(&server, Some((2, cancel.clone()))).await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let url = MediaUrl::parse(&format!("{}/mid.m3u8", server.uri())).unwrap();
    let cfg = ParallelDownloadConfig {
        max_connections: 1,
        ..ParallelDownloadConfig::default()
    };
    let (tx1, _rx1) = mpsc::channel(32);
    let err = downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx1,
            cancel,
        )
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        DomainError::Paused {
            resumable: true,
            ..
        }
    ));
    assert!(tmp.path().join("hls_checkpoint.json").exists());

    // Append 17 garbage bytes simulating a hard crash mid-write.
    {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&dest)
            .unwrap();
        f.write_all(&[0xEE; 17]).unwrap();
    }

    server.reset().await;
    mount_five_seg_playlist(&server, None).await;

    let (tx2, _rx2) = mpsc::channel(32);
    downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            cfg,
            Uuid::new_v4(),
            tx2,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let paths: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.url.path().to_owned())
        .collect();
    assert!(
        !paths.iter().any(|p| p == "/seg0.ts" || p == "/seg1.ts"),
        "already committed segments must not re-fetch: {paths:?}"
    );
    let mut expected = Vec::new();
    for idx in 0u8..5 {
        expected.extend_from_slice(&ts_segment(idx + 10));
    }
    assert_eq!(std::fs::read(&dest).unwrap(), expected);
}

#[tokio::test]
async fn hls_wipes_and_restarts_when_segment_count_changes() {
    let server = MockServer::start().await;
    let p_short =
        "#EXTM3U\n#EXTINF:1.0,\ns0.ts\n#EXTINF:1.0,\ns1.ts\n#EXTINF:1.0,\ns2.ts\n#EXT-X-ENDLIST\n";
    let p_long = "#EXTM3U\n#EXTINF:1.0,\ns0.ts\n#EXTINF:1.0,\ns1.ts\n#EXTINF:1.0,\ns2.ts\n#EXTINF:1.0,\ns3.ts\n#EXT-X-ENDLIST\n";
    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    std::fs::write(&dest, ts_segment(99)).unwrap();
    let orphan_seg = tmp.path().join("seg_000099.ts");
    std::fs::write(&orphan_seg, ts_segment(77)).unwrap();
    std::fs::write(
        tmp.path().join("hls_checkpoint.json"),
        serde_json::json!({
            "version": 1,
            "quality_height": 1080,
            "segment_count": 3,
            "expected_duration_secs": 3.0,
            "next_segment_index": 1,
            "committed_bytes": 188
        })
        .to_string(),
    )
    .unwrap();
    let _ = p_short;
    Mock::given(path("/changed.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(p_long))
        .mount(&server)
        .await;
    for idx in 0u8..4 {
        Mock::given(path(format!("/s{idx}.ts")))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(ts_segment(idx + 1)))
            .mount(&server)
            .await;
    }

    let url = MediaUrl::parse(&format!("{}/changed.m3u8", server.uri())).unwrap();
    let (tx, _rx) = mpsc::channel(32);
    downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            ParallelDownloadConfig::default(),
            Uuid::new_v4(),
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    let mut expected = Vec::new();
    for idx in 0u8..4 {
        expected.extend_from_slice(&ts_segment(idx + 1));
    }
    assert_eq!(std::fs::read(&dest).unwrap(), expected);
    assert!(
        !orphan_seg.exists(),
        "stale orphan segment must be swept on invalidated HLS restart"
    );
}

#[tokio::test]
async fn hls_master_downloads_and_merges_webvtt_subtitle_tracks() {
    let server = MockServer::start().await;
    let master = "\
#EXTM3U
#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"eng t1\",AUTOSELECT=YES,LANGUAGE=\"eng\",URI=\"subs_en.m3u8\"
#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1920x1080,SUBTITLES=\"subs\"
video.m3u8
";
    let video_m3u8 = "#EXTM3U\n#EXTINF:1.0,\nv0.ts\n#EXT-X-ENDLIST\n";
    let subs_m3u8 = "#EXTM3U\n#EXTINF:2.0,\nsub0.vtt\n#EXTINF:2.0,\nsub1.vtt\n#EXT-X-ENDLIST\n";
    let vtt0 = "WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:900000\n\n00:00:00.500 --> 00:00:02.000\nHello world\n";
    let vtt1 = "WEBVTT\nX-TIMESTAMP-MAP=LOCAL:00:00:00.000,MPEGTS:900000\n\n00:00:02.500 --> 00:00:04.000\nSecond line\n";

    Mock::given(path("/master.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(master))
        .mount(&server)
        .await;
    Mock::given(path("/video.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(video_m3u8))
        .mount(&server)
        .await;
    Mock::given(path("/v0.ts"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(ts_segment(1)))
        .mount(&server)
        .await;
    Mock::given(path("/subs_en.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(subs_m3u8))
        .mount(&server)
        .await;
    Mock::given(path("/sub0.vtt"))
        .respond_with(ResponseTemplate::new(200).set_body_string(vtt0))
        .mount(&server)
        .await;
    Mock::given(path("/sub1.vtt"))
        .respond_with(ResponseTemplate::new(200).set_body_string(vtt1))
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let url = MediaUrl::parse(&format!("{}/master.m3u8", server.uri())).unwrap();
    let (tx, _rx) = mpsc::channel(16);
    let done = downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            ParallelDownloadConfig::default(),
            Uuid::new_v4(),
            tx,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(done.subtitle_tracks.len(), 1);
    let track = &done.subtitle_tracks[0];
    assert_eq!(track.language.iso639_2(), "eng");
    let body = std::fs::read_to_string(&track.path).unwrap();
    assert!(body.contains("Hello world"));
    assert!(body.contains("Second line"));
    assert_eq!(body.matches("WEBVTT").count(), 1);
}

#[tokio::test]
async fn hls_master_records_resolved_variant_height_on_fallback() {
    let server = MockServer::start().await;
    let master = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=1510000,RESOLUTION=1280x720,CODECS=\"avc1.64001f,mp4a.40.2\"
720.m3u8
";
    let media = "#EXTM3U\n#EXTINF:1.0,\nseg0.ts\n#EXT-X-ENDLIST\n";
    Mock::given(path("/master_720.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(master))
        .mount(&server)
        .await;
    Mock::given(path("/720.m3u8"))
        .respond_with(ResponseTemplate::new(200).set_body_string(media))
        .mount(&server)
        .await;
    Mock::given(path("/seg0.ts"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(ts_segment(1)))
        .mount(&server)
        .await;

    let tmp = TempDir::new().unwrap();
    let dest = tmp.path().join("source.part");
    let url = MediaUrl::parse(&format!("{}/master_720.m3u8", server.uri())).unwrap();
    let (tx, _rx) = mpsc::channel(16);
    let done = downloader()
        .download_to_raw(
            &url,
            &dest,
            QualityHeight::new(1080).unwrap(),
            ParallelDownloadConfig::default(),
            Uuid::new_v4(),
            tx,
            CancellationToken::new(),
        )
        .await
        .expect("should fall back to 720p variant");
    assert_eq!(done.resolved_height, Some(720));
}
