//! WHAT: Safe `FFmpeg` remuxing, soft-subtitle muxing, `FFprobe` verification, and atomic publish.
//! WHY:  Enforces protocol/format whitelists, prevents orphan processes, and avoids overwrites.
//! FLOW: Raw video + subtitles -> `ffmpeg -c copy` -> `ffprobe -of json` -> noclobber publish.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use app_domain::download::{FfmpegCapabilities, MediaInspection};
use app_domain::error::DomainError;
use app_domain::ports::MuxerPort;
use app_domain::subtitle::{
    build_ffmpeg_mux_args, ExternalSubtitleInput, OutputContainer, StreamSubtitleInfo,
};
use app_domain::value_objects::QualityHeight;
use async_trait::async_trait;
use serde::Deserialize;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const DURATION_TOLERANCE_SECS: f64 = 2.5;

#[derive(Debug, Clone)]
pub struct FfmpegMuxer {
    ffmpeg_bin: Option<PathBuf>,
    ffprobe_bin: Option<PathBuf>,
}

impl FfmpegMuxer {
    #[must_use]
    pub fn from_path() -> Self {
        Self {
            ffmpeg_bin: find_working_binary("ffmpeg"),
            ffprobe_bin: find_working_binary("ffprobe"),
        }
    }

    #[must_use]
    pub fn new(ffmpeg_bin: Option<PathBuf>, ffprobe_bin: Option<PathBuf>) -> Self {
        Self {
            ffmpeg_bin,
            ffprobe_bin,
        }
    }

    fn require_ffmpeg(&self) -> Result<&Path, DomainError> {
        self.ffmpeg_bin.as_deref().ok_or_else(|| {
            DomainError::MissingFfmpeg(format!(
                "install with: {}",
                FfmpegCapabilities::install_hint()
            ))
        })
    }

    fn require_ffprobe(&self) -> Result<&Path, DomainError> {
        self.ffprobe_bin.as_deref().ok_or_else(|| {
            DomainError::MissingFfmpeg(format!(
                "install with: {}",
                FfmpegCapabilities::install_hint()
            ))
        })
    }
}

fn find_working_binary(name: &str) -> Option<PathBuf> {
    // WHY: Skip inaccessible shims/aliases when multiple installs exist on PATH.
    let mut candidates = which::which_all(name).ok()?;
    candidates.find(|candidate| {
        std::process::Command::new(candidate)
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

#[derive(Debug, Deserialize)]
struct ProbeOutput {
    #[serde(default)]
    streams: Vec<ProbeStream>,
    format: Option<ProbeFormat>,
}

#[derive(Debug, Deserialize)]
struct ProbeStream {
    #[serde(default)]
    index: Option<u32>,
    codec_type: Option<String>,
    #[serde(default)]
    codec_name: Option<String>,
    height: Option<u32>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
}

fn extract_subtitle_streams(streams: &[ProbeStream]) -> Vec<StreamSubtitleInfo> {
    streams
        .iter()
        .filter(|s| s.codec_type.as_deref() == Some("subtitle"))
        .filter_map(|s| {
            let codec_name = s.codec_name.clone()?;
            let is_bitmap = StreamSubtitleInfo::is_bitmap_codec(&codec_name);
            Some(StreamSubtitleInfo {
                stream_index: s.index.unwrap_or(0),
                codec_name,
                language: s.tags.get("language").cloned(),
                title: s
                    .tags
                    .get("title")
                    .or_else(|| s.tags.get("handler_name"))
                    .cloned(),
                is_bitmap,
            })
        })
        .collect()
}

#[async_trait]
impl MuxerPort for FfmpegMuxer {
    async fn probe_binaries(&self) -> FfmpegCapabilities {
        FfmpegCapabilities {
            ffmpeg_path: self.ffmpeg_bin.clone(),
            ffprobe_path: self.ffprobe_bin.clone(),
        }
    }

    async fn probe_source_streams(
        &self,
        path: &Path,
    ) -> Result<Vec<StreamSubtitleInfo>, DomainError> {
        let ffprobe = self.require_ffprobe()?;
        let output = Command::new(ffprobe)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-show_entries",
                "stream=index,codec_type,codec_name:stream_tags=language,title,handler_name",
                "-of",
                "json",
            ])
            .arg(path)
            .output()
            .await
            .map_err(|e| DomainError::VerificationFailed(format!("spawn ffprobe failed: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(DomainError::VerificationFailed(format!(
                "ffprobe failed: {stderr}"
            )));
        }
        let probe: ProbeOutput = serde_json::from_slice(&output.stdout)
            .map_err(|e| DomainError::VerificationFailed(format!("invalid ffprobe JSON: {e}")))?;
        Ok(extract_subtitle_streams(&probe.streams))
    }

    async fn remux_to_mp4(
        &self,
        raw_path: &Path,
        mp4_path: &Path,
        cancel: CancellationToken,
    ) -> Result<(), DomainError> {
        let _ = self
            .mux_with_subtitles(
                raw_path,
                &[],
                &[],
                mp4_path,
                OutputContainer::Mp4,
                false,
                cancel,
            )
            .await?;
        Ok(())
    }

    async fn mux_with_subtitles(
        &self,
        raw_path: &Path,
        embedded_subs: &[StreamSubtitleInfo],
        external_subs: &[ExternalSubtitleInput],
        output_path: &Path,
        container: OutputContainer,
        default_track_on: bool,
        cancel: CancellationToken,
    ) -> Result<Vec<String>, DomainError> {
        let ffmpeg = self.require_ffmpeg()?;
        let (args, warnings) = build_ffmpeg_mux_args(
            raw_path,
            embedded_subs,
            external_subs,
            output_path,
            container,
            default_track_on,
        );
        let mut cmd = Command::new(ffmpeg);
        // INVARIANT: kill_on_drop avoids orphaned ffmpeg.exe locking temp files on Windows cancel.
        cmd.kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .args(&args);

        let child = cmd
            .spawn()
            .map_err(|e| DomainError::MuxFailed(format!("spawn ffmpeg failed: {e}")))?;
        let output = tokio::select! {
            () = cancel.cancelled() => return Err(DomainError::Cancelled),
            res = child.wait_with_output() => {
                res.map_err(|e| DomainError::MuxFailed(format!("ffmpeg wait failed: {e}")))?
            }
        };

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(DomainError::MuxFailed(if stderr.is_empty() {
                format!("ffmpeg exited with {}", output.status)
            } else {
                stderr
            }));
        }
        Ok(warnings)
    }

    async fn probe_video_info(
        &self,
        path: &Path,
        container: OutputContainer,
    ) -> Result<MediaInspection, DomainError> {
        let ffprobe = self.require_ffprobe()?;
        let output = Command::new(ffprobe)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .args([
                "-v",
                "error",
                "-protocol_whitelist",
                "file",
                "-f",
                container.ffprobe_format(),
                "-show_entries",
                "stream=index,codec_type,codec_name,height:stream_tags=language,title,handler_name:format=duration",
                "-of",
                "json",
            ])
            .arg(path)
            .output()
            .await
            .map_err(|e| DomainError::VerificationFailed(format!("spawn ffprobe failed: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(DomainError::VerificationFailed(format!(
                "ffprobe failed: {stderr}"
            )));
        }

        let probe: ProbeOutput = serde_json::from_slice(&output.stdout)
            .map_err(|e| DomainError::VerificationFailed(format!("invalid ffprobe JSON: {e}")))?;
        let video_height = probe
            .streams
            .iter()
            .find(|s| s.codec_type.as_deref() == Some("video"))
            .and_then(|s| s.height)
            .ok_or_else(|| DomainError::VerificationFailed("missing video stream".to_owned()))?;
        let has_audio = probe
            .streams
            .iter()
            .any(|s| s.codec_type.as_deref() == Some("audio"));
        if !has_audio {
            return Err(DomainError::VerificationFailed(
                "missing audio stream".to_owned(),
            ));
        }
        let duration_secs = probe
            .format
            .and_then(|f| f.duration)
            .and_then(|d| d.trim().parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d > 0.0)
            .ok_or_else(|| DomainError::VerificationFailed("invalid media duration".to_owned()))?;
        Ok(MediaInspection {
            video_height,
            has_audio,
            duration_secs,
            subtitles: extract_subtitle_streams(&probe.streams),
        })
    }

    async fn verify_output(
        &self,
        output_path: &Path,
        expected_height: QualityHeight,
        expected_duration: Option<f64>,
        container: OutputContainer,
    ) -> Result<MediaInspection, DomainError> {
        let info = self.probe_video_info(output_path, container).await?;
        if info.video_height != expected_height.get() {
            return Err(DomainError::VerificationFailed(format!(
                "expected height {}p, got {}p",
                expected_height.get(),
                info.video_height
            )));
        }
        if let Some(exp) = expected_duration {
            if (info.duration_secs - exp).abs() > DURATION_TOLERANCE_SECS {
                return Err(DomainError::VerificationFailed(format!(
                    "duration mismatch: expected {exp:.2}s, got {:.2}s",
                    info.duration_secs
                )));
            }
        }
        Ok(info)
    }

    async fn remux_add_subtitles(
        &self,
        existing_video: &Path,
        external_subs: &[ExternalSubtitleInput],
        output_temp: &Path,
        container: OutputContainer,
        default_track_on: bool,
        cancel: CancellationToken,
    ) -> Result<Vec<String>, DomainError> {
        let embedded = self.probe_source_streams(existing_video).await?;
        self.mux_with_subtitles(
            existing_video,
            &embedded,
            external_subs,
            output_temp,
            container,
            default_track_on,
            cancel,
        )
        .await
    }

    async fn atomic_publish_noclobber(
        &self,
        src_mp4: &Path,
        final_target: &Path,
    ) -> Result<(), DomainError> {
        let src = src_mp4.to_path_buf();
        let target = final_target.to_path_buf();
        tokio::task::spawn_blocking(move || publish_noclobber_sync(&src, &target))
            .await
            .map_err(|e| DomainError::Storage(format!("publish task failed: {e}")))?
    }
}

fn publish_noclobber_sync(src: &Path, target: &Path) -> Result<(), DomainError> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| DomainError::Storage(format!("create target dir failed: {e}")))?;
    }
    if target.exists() {
        return Err(DomainError::TargetAlreadyExists(
            target.to_string_lossy().into_owned(),
        ));
    }

    match fs::hard_link(src, target) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => Err(
            DomainError::TargetAlreadyExists(target.to_string_lossy().into_owned()),
        ),
        // WHY: exFAT/FAT32/SMB shares reject hard links; fall back to atomic create_new copy.
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::Unsupported | ErrorKind::CrossesDevices | ErrorKind::PermissionDenied
            ) =>
        {
            let mut dst = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(target)
                .map_err(|e| {
                    if e.kind() == ErrorKind::AlreadyExists {
                        DomainError::TargetAlreadyExists(target.to_string_lossy().into_owned())
                    } else {
                        DomainError::Storage(format!("create target failed: {e}"))
                    }
                })?;
            let mut src_file = fs::File::open(src)
                .map_err(|e| DomainError::Storage(format!("open source mp4 failed: {e}")))?;
            if let Err(copy_err) = std::io::copy(&mut src_file, &mut dst) {
                drop(dst);
                let _ = fs::remove_file(target);
                return Err(DomainError::Storage(format!(
                    "fallback copy failed: {copy_err}"
                )));
            }
            if let Err(sync_err) = dst.sync_all() {
                drop(dst);
                let _ = fs::remove_file(target);
                return Err(DomainError::Storage(format!(
                    "sync target failed: {sync_err}"
                )));
            }
            Ok(())
        }
        Err(err) => Err(DomainError::Storage(format!("publish failed: {err}"))),
    }
}
