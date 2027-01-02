//! WHAT: Headless CLI command dispatcher backed directly by `app-core` services.
//! WHY:  Shares 100% of domain/app logic with the TUI while keeping secrets off process argv.
//! FLOW: `Cli` -> `ProviderService` / `ConnectionTester` / `CatalogService` / `DownloadManager`.

use std::io::{BufRead, IsTerminal, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_core::catalog_service::CatalogService;
use app_core::connection_tester::{ConnectionTester, ConnectionTesterConfig, TestTarget};
use app_core::download_manager::DownloadManager;
use app_core::provider_service::ProviderService;
use app_core::subtitle_service::{SubtitleService, SubtitleVideoMeta};
use app_domain::device_profile::{DevicePreset, DeviceProfile, DeviceSecrets, SecretPatch};
use app_domain::download::{DownloadEvent, DownloadRequest};
use app_domain::error::DomainError;
use app_domain::ports::{
    DownloadHistoryStorePort, MediaDownloaderPort, MuxerPort, ProviderPatch, ProviderStorePort,
    SecretStorePort, StalkerPortalPort,
};
use app_domain::provider::{
    DiagnosticStepUpdate, ProviderDraft, ProviderProfile, SecretBackend, TestStatus,
    DEFAULT_CHUNK_SIZE_MB, DEFAULT_MAX_CONCURRENT_JOBS, DEFAULT_MAX_CONNECTIONS,
};
use app_domain::subtitle::{format_subtitle_summary, parse_language_list_csv};
use app_domain::value_objects::{EpisodeSelection, MacAddress, MediaUrl, PortalUrl, QualityHeight};
use app_domain::vod::{CatalogQuery, SortDirection, SortSpec, VodItem, VodKind};
use app_infra::media_downloader::{build_media_clients_with_headers, ParallelMediaDownloader};
use app_infra::paths;
use app_infra::stalker_http::StalkerHttpAdapter;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use secrecy::SecretString;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::headless_args::{
    AttachSubtitlesArgs, ClearableSecret, Cli, Commands, ConfigSubcommand, DownloadArgs,
    DownloadsSubcommand, GetArgs, IdentityFlags, ListArgs, OpenSubtitlesAction, OpenSubtitlesArgs,
    ProviderAddArgs, ProviderEditArgs, ProviderSubcommand, SearchArgs, SubtitlesSubcommand,
    UpdateArgs,
};
use crate::tui_backend::build_portal_adapter;

#[derive(Default)]
struct ParsedSecrets {
    mac: Option<SecretString>,
    password: Option<SecretString>,
    serial_number: Option<SecretString>,
    device_id: Option<SecretString>,
    device_id2: Option<SecretString>,
    signature: Option<SecretString>,
}

/// Executes any headless subcommand using injected ports and IO streams for clean tests.
#[allow(clippy::too_many_arguments)]
pub async fn run_with_deps(
    cli: Cli,
    store: Arc<dyn ProviderStorePort>,
    history: Arc<dyn DownloadHistoryStorePort>,
    secrets: Arc<dyn SecretStorePort>,
    muxer: Arc<dyn MuxerPort>,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    run_with_subtitles(cli, store, history, secrets, muxer, None, stdin, stdout).await
}

/// Executes any headless subcommand with optional `SubtitleService` for OpenSubtitles/attach flows.
#[allow(clippy::too_many_arguments)]
pub async fn run_with_subtitles(
    cli: Cli,
    store: Arc<dyn ProviderStorePort>,
    history: Arc<dyn DownloadHistoryStorePort>,
    secrets: Arc<dyn SecretStorePort>,
    muxer: Arc<dyn MuxerPort>,
    subtitles: Option<Arc<SubtitleService>>,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let Some(command) = cli.command else {
        return Ok(0);
    };
    let providers = Arc::new(ProviderService::new(store.clone(), secrets.clone()));
    let tester = Arc::new(ConnectionTester::new(
        Arc::new(build_portal_adapter),
        Some(store.clone()),
        ConnectionTesterConfig::default(),
    ));

    match command {
        Commands::Providers(args) => {
            handle_providers(args.action, &providers, &tester, stdin, stdout).await
        }
        Commands::Search(args) => handle_search(args, &providers, stdout).await,
        Commands::Get(args) => handle_get(args, &providers, stdout).await,
        Commands::List(args) => handle_list(args, &providers, stdout).await,
        Commands::Download(args) => {
            handle_download(args, &providers, history, muxer, subtitles, stdout).await
        }
        Commands::Downloads(args) => {
            handle_downloads_cmd(args.action, &providers, history, muxer, stdout).await
        }
        Commands::Config(args) => match args.target {
            ConfigSubcommand::Opensubtitles(os_args) => {
                handle_config_opensubtitles(os_args, subtitles.as_ref(), stdin, stdout).await
            }
        },
        Commands::Subtitles(args) => match args.action {
            SubtitlesSubcommand::Attach(attach) => {
                handle_subtitles_attach(attach, muxer, subtitles, stdout).await
            }
        },
        Commands::Update(u_args) => handle_update(u_args, stdin, stdout).await,
        Commands::Uninstall(u_args) => {
            crate::uninstall::handle_uninstall(u_args, &store, &secrets, stdin, stdout).await
        }
    }
}

#[allow(clippy::too_many_lines)]
async fn handle_update(
    args: UpdateArgs,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let exe_path = std::env::current_exe()
        .map_err(|e| DomainError::Update(format!("cannot locate current executable: {e}")))?;
    let receipt = exe_path
        .parent()
        .is_some_and(|dir| dir.join("fedelm-receipt.json").exists());
    let method = app_domain::update::detect_install_method(&exe_path, receipt);
    let repo = std::env::var("FEDELM_UPDATE_REPO")
        .unwrap_or_else(|_| app_domain::update::DEFAULT_UPDATE_REPO.to_owned());
    let current = env!("CARGO_PKG_VERSION");
    let target = app_domain::update::current_target_triple();
    let updater = app_infra::updater::ReleaseUpdater::new()?;

    let info = match args.version.as_deref() {
        Some(tag) => {
            updater
                .check_release_tag(&repo, tag, current, target)
                .await?
        }
        None => updater.check_latest_release(&repo, current, target).await?,
    };

    if args.check {
        if args.json {
            let body = serde_json::json!({
                "current": info.current_version,
                "latest": info.latest_version,
                "update_available": info.update_available,
                "install_method": method.as_str(),
                "upgrade_command": method.upgrade_command(),
                "release_url": info.release_url,
            });
            writeln_io(stdout, &encode_json(serde_json::to_string_pretty(&body))?)?;
        } else if info.update_available {
            writeln_io(
                stdout,
                &format!(
                    "Update available: v{} -> v{} ({})\nUpgrade: {}",
                    info.current_version,
                    info.latest_version,
                    info.release_url,
                    method.upgrade_command()
                ),
            )?;
        } else {
            writeln_io(
                stdout,
                &format!("Fedelm v{} is up to date.", info.current_version),
            )?;
        }
        return Ok(0);
    }

    if method.is_package_managed() && !args.force {
        writeln_io(
            stdout,
            &format!(
                "Fedelm is managed by {}. Upgrade with:\n  {}",
                method.as_str(),
                method.upgrade_command()
            ),
        )?;
        return Ok(0);
    }

    if !info.update_available && args.version.is_none() && !args.force {
        writeln_io(
            stdout,
            &format!("Fedelm v{} is already up to date.", info.current_version),
        )?;
        return Ok(0);
    }

    let (Some(archive_url), Some(checksum_url)) = (info.archive_url, info.checksum_url) else {
        return Err(DomainError::Update(format!(
            "release {} is missing archive or SHA-256 asset for target {target}",
            info.version_tag
        )));
    };

    if !args.yes && std::io::stdin().is_terminal() {
        write!(
            stdout,
            "Download and install Fedelm v{} -> v{}? [y/N]: ",
            info.current_version, info.latest_version
        )
        .map_err(|e| DomainError::Storage(e.to_string()))?;
        stdout
            .flush()
            .map_err(|e| DomainError::Storage(e.to_string()))?;
        let mut answer = String::new();
        let _ = stdin.read_line(&mut answer);
        if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
            writeln_io(stdout, "Update cancelled.")?;
            return Ok(0);
        }
    }

    let parent = exe_path
        .parent()
        .ok_or_else(|| DomainError::Update("executable has no parent directory".to_owned()))?;
    let temp_dir = parent.join(format!(".fedelm-update-{}", Uuid::new_v4()));
    let extracted = updater
        .download_and_extract_to_temp(&archive_url, &checksum_url, &info.plan, &temp_dir)
        .await;
    let extracted = match extracted {
        Ok(bin) => bin,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&temp_dir);
            return Err(err);
        }
    };
    let swap_res = app_infra::updater::replace_current_exe(&extracted);
    let _ = std::fs::remove_dir_all(&temp_dir);
    swap_res?;
    writeln_io(
        stdout,
        &format!(
            "Updated Fedelm v{} -> v{}",
            info.current_version, info.latest_version
        ),
    )?;
    Ok(0)
}

async fn handle_config_opensubtitles(
    args: OpenSubtitlesArgs,
    subtitles: Option<&Arc<SubtitleService>>,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let svc = subtitles.ok_or_else(|| {
        DomainError::SubtitleProvider("OpenSubtitles service unavailable".to_owned())
    })?;
    if let Some(OpenSubtitlesAction::Test { json }) = args.action {
        return match svc.test_opensubtitles(None, None, None).await {
            Ok(status) => {
                if json {
                    writeln_io(stdout, &encode_json(serde_json::to_string_pretty(&status))?)?;
                } else {
                    writeln_io(stdout, &status.message)?;
                }
                Ok(i32::from(!status.ok))
            }
            Err(err) => {
                if json {
                    let body = serde_json::json!({ "ok": false, "message": err.to_string() });
                    writeln_io(stdout, &encode_json(serde_json::to_string_pretty(&body))?)?;
                } else {
                    writeln_io(stdout, &format!("OpenSubtitles test failed: {err}"))?;
                }
                Ok(1)
            }
        };
    }

    let mut settings = svc.load_settings().await?;
    if let Some(en) = args.enabled {
        settings.opensubtitles_enabled = en;
    }
    if let Some(user) = args.username {
        settings.opensubtitles_username = (!user.trim().is_empty()).then_some(user);
    }
    if let Some(c) = args.container {
        settings.default_container = c.into();
    }
    if let Some(p) = args.policy {
        settings.policy = p.into();
    }
    if let Some(csv) = args.languages {
        settings.preferred_languages = parse_language_list_csv(&csv)?;
    }
    if let Some(v) = args.default_track_on {
        settings.default_track_on = v;
    }
    if let Some(v) = args.exclude_mt {
        settings.exclude_machine_translated = v;
    }
    if let Some(v) = args.exclude_hi {
        settings.exclude_hearing_impaired = v;
    }

    let api_key_patch = resolve_os_secret_patch(
        args.clear_api_key,
        args.api_key_stdin,
        args.prompt_api_key,
        "--prompt-api-key",
        "--api-key-stdin",
        "OpenSubtitles API key: ",
        stdin,
        stdout,
    )?;
    let password_patch = resolve_os_secret_patch(
        args.clear_password,
        args.password_stdin,
        args.prompt_password,
        "--prompt-password",
        "--password-stdin",
        "OpenSubtitles password: ",
        stdin,
        stdout,
    )?;
    let saved = svc
        .save_settings(&settings, api_key_patch, password_patch)
        .await?;
    writeln_io(
        stdout,
        &format!(
            "Saved OpenSubtitles settings (enabled={}, container={}, policy={}, has_api_key={})",
            saved.opensubtitles_enabled,
            saved.default_container.as_str(),
            saved.policy.as_str(),
            saved.opensubtitles_has_api_key
        ),
    )?;
    Ok(0)
}

#[allow(clippy::too_many_arguments)]
fn resolve_os_secret_patch(
    clear: bool,
    from_stdin: bool,
    prompt_tty: bool,
    prompt_flag: &str,
    stdin_flag: &str,
    label: &str,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<SecretPatch, DomainError> {
    if clear {
        return Ok(SecretPatch::Clear);
    }
    if from_stdin {
        return read_secret_line(stdin);
    }
    if prompt_tty {
        if !std::io::stdin().is_terminal() {
            return Err(DomainError::InvalidProviderSetting(format!(
                "{prompt_flag} requires an interactive terminal (use {stdin_flag} for pipes)"
            )));
        }
        let val = prompt_masked(label, stdout)?;
        return Ok(opt_secret(&val).map_or(SecretPatch::Keep, SecretPatch::Replace));
    }
    Ok(SecretPatch::Keep)
}

fn read_secret_line(stdin: &mut impl BufRead) -> Result<SecretPatch, DomainError> {
    let mut line = String::new();
    stdin
        .read_line(&mut line)
        .map_err(|e| DomainError::InvalidProviderSetting(format!("stdin read failed: {e}")))?;
    let trimmed = line.trim();
    if trimmed.is_empty() {
        Ok(SecretPatch::Keep)
    } else {
        Ok(SecretPatch::Replace(SecretString::from(trimmed.to_owned())))
    }
}

async fn handle_subtitles_attach(
    args: AttachSubtitlesArgs,
    muxer: Arc<dyn MuxerPort>,
    subtitles: Option<Arc<SubtitleService>>,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let sub_svc = subtitles
        .ok_or_else(|| DomainError::SubtitleProvider("subtitle service unavailable".to_owned()))?;
    let languages = match args.lang.as_deref() {
        Some(csv) => parse_language_list_csv(csv)?,
        None => {
            sub_svc
                .default_settings_or_fallback()
                .await
                .preferred_languages
        }
    };
    let (mc, lmc) = build_media_clients_with_headers("KSPlayer", None)?;
    let downloader: Arc<dyn MediaDownloaderPort> = Arc::new(ParallelMediaDownloader::new(mc, lmc));
    let dummy_portal = Arc::new(StalkerHttpAdapter::new(
        PortalUrl::parse("https://portal.example.test/server/load.php", false)?,
        MacAddress::parse("00:1A:79:00:00:01")?,
    )?);
    let dummy_history: Arc<dyn DownloadHistoryStorePort> =
        Arc::new(app_infra::sqlite_store::SqliteProviderStore::open_in_memory()?);
    let manager = DownloadManager::new(dummy_portal, downloader, muxer, dummy_history, 1)
        .with_subtitle_service(sub_svc);
    let meta = SubtitleVideoMeta {
        title: args.title,
        year: args.year,
        is_episode: args.season.is_some() && args.episode.is_some(),
        season_number: args.season,
        episode_number: args.episode,
        imdb_id: None,
        tmdb_id: None,
    };
    let (info, warnings) = manager
        .attach_subtitles_to_existing(
            &args.video_path,
            meta,
            languages,
            args.offset_ms,
            args.container.map(Into::into),
            CancellationToken::new(),
        )
        .await?;
    let summary = format_subtitle_summary(&info.subtitles).unwrap_or_else(|| "none".to_owned());
    writeln_io(stdout, &format!("Attached subtitles: {summary}"))?;
    for w in warnings {
        writeln_io(stdout, &format!("warning: {w}"))?;
    }
    Ok(0)
}

async fn handle_providers(
    action: ProviderSubcommand,
    providers: &Arc<ProviderService>,
    tester: &Arc<ConnectionTester>,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    match action {
        ProviderSubcommand::List { json } => {
            let list = providers.list_providers().await?;
            if json {
                writeln_io(stdout, &encode_json(serde_json::to_string_pretty(&list))?)?;
            } else if list.is_empty() {
                writeln_io(stdout, "No providers configured.")?;
            } else {
                for p in list {
                    let marker = if p.is_active { "●" } else { "○" };
                    writeln_io(
                        stdout,
                        &format!("{marker} {}  {}  ({})", p.name, p.portal_url.as_str(), p.id),
                    )?;
                }
            }
            Ok(0)
        }
        ProviderSubcommand::Add(args) => {
            let draft = build_add_draft(*args, stdin, stdout)?;
            let created = providers.add_provider(draft).await?;
            writeln_io(
                stdout,
                &format!("Added provider '{}' ({})", created.name, created.id),
            )?;
            Ok(0)
        }
        ProviderSubcommand::Edit(args) => {
            let target = resolve_provider(providers, Some(&args.target)).await?;
            let patch = build_edit_patch(&target, &args, stdin, stdout)?;
            let updated = providers.update_provider(target.id, patch).await?;
            writeln_io(stdout, &format!("Updated provider '{}'", updated.name))?;
            Ok(0)
        }
        ProviderSubcommand::Test { target, json } => {
            run_provider_test(providers, tester, &target, json, stdout).await
        }
        ProviderSubcommand::Use { target } => {
            let found = resolve_provider(providers, Some(&target)).await?;
            providers.set_active_provider(found.id).await?;
            writeln_io(stdout, &format!("Active provider: {}", found.name))?;
            Ok(0)
        }
        ProviderSubcommand::Remove { target, yes } => {
            let found = resolve_provider(providers, Some(&target)).await?;
            if !yes {
                writeln_io(stdout, &format!("Pass --yes to delete '{}'.", found.name))?;
                return Ok(1);
            }
            providers.delete_provider(found.id).await?;
            writeln_io(stdout, &format!("Deleted provider '{}'", found.name))?;
            Ok(0)
        }
    }
}

async fn run_provider_test(
    providers: &Arc<ProviderService>,
    tester: &Arc<ConnectionTester>,
    target: &str,
    json: bool,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let found = resolve_provider(providers, Some(target)).await?;
    let draft = providers.build_test_draft(found.id, None).await?;
    let (tx, mut rx) = mpsc::channel::<DiagnosticStepUpdate>(32);
    let cancel = CancellationToken::new();
    let tester_clone = Arc::clone(tester);
    let job = tokio::spawn(async move {
        tester_clone
            .run(
                TestTarget {
                    provider_id: Some(found.id),
                    draft,
                },
                tx,
                cancel,
            )
            .await
    });
    while let Some(step) = rx.recv().await {
        if !json {
            let ms = step
                .latency_ms
                .map_or_else(String::new, |v| format!(" ({v}ms)"));
            let detail = step.detail.as_deref().unwrap_or("");
            writeln_io(
                stdout,
                &format!("[{:?}] {}{ms} {detail}", step.status, step.stage.label()),
            )?;
        }
    }
    let report = job
        .await
        .map_err(|e| DomainError::Storage(format!("test task failed: {e}")))??;
    if json {
        writeln_io(stdout, &encode_json(serde_json::to_string_pretty(&report))?)?;
    } else {
        writeln_io(stdout, &report.summary)?;
    }
    Ok(i32::from(report.overall_status != TestStatus::Ok))
}

async fn handle_search(
    args: SearchArgs,
    providers: &Arc<ProviderService>,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let (catalog, _profile) = open_catalog(providers, args.provider.as_deref()).await?;
    let page = catalog
        .browse(CatalogQuery {
            search: Some(args.query),
            category_id: "*".to_owned(),
            genre_id: "0".to_owned(),
            sort: SortSpec {
                field: args.sort.into(),
                direction: if args.desc {
                    SortDirection::Desc
                } else {
                    SortDirection::Asc
                },
            },
            page: 1,
            page_size: args.limit.clamp(1, 100),
        })
        .await?;
    if args.json {
        writeln_io(stdout, &encode_json(serde_json::to_string_pretty(&page))?)?;
    } else {
        for item in &page.items {
            writeln_io(
                stdout,
                &format!("{} [{}] ({:?})", item.name, item.id, item.kind),
            )?;
        }
    }
    Ok(0)
}

async fn handle_get(
    args: GetArgs,
    providers: &Arc<ProviderService>,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let (catalog, _profile) = open_catalog(providers, args.provider.as_deref()).await?;
    let item = find_title(&catalog, &args.title).await?;
    if args.json {
        writeln_io(stdout, &encode_json(serde_json::to_string_pretty(&item))?)?;
    } else {
        writeln_io(
            stdout,
            &format!(
                "{} ({:?}, year={:?}, rating={:?})",
                item.name, item.kind, item.year, item.rating
            ),
        )?;
    }
    Ok(0)
}

async fn handle_list(
    args: ListArgs,
    providers: &Arc<ProviderService>,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let (catalog, _profile) = open_catalog(providers, args.provider.as_deref()).await?;
    let item = find_title(&catalog, &args.title).await?;
    let seasons = catalog.list_seasons(&item).await?;
    let season = seasons
        .into_iter()
        .find(|s| s.number == args.season)
        .ok_or_else(|| {
            DomainError::InvalidEpisodeSelection(format!("season {} not found", args.season))
        })?;
    let episodes = catalog.list_episodes(&item, &season).await?;
    if args.json {
        writeln_io(
            stdout,
            &encode_json(serde_json::to_string_pretty(&episodes))?,
        )?;
    } else {
        for ep in &episodes {
            writeln_io(
                stdout,
                &format!("S{:02}E{:02} — {}", season.number, ep.number, ep.name),
            )?;
        }
    }
    Ok(0)
}

async fn handle_download(
    args: DownloadArgs,
    providers: &Arc<ProviderService>,
    history: Arc<dyn DownloadHistoryStorePort>,
    muxer: Arc<dyn MuxerPort>,
    subtitles: Option<Arc<SubtitleService>>,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let (catalog, profile) = open_catalog(providers, args.provider.as_deref()).await?;
    let item = find_title(&catalog, &args.title).await?;
    let quality = QualityHeight::new(args.quality)?;
    let output_root = args
        .output
        .clone()
        .or_else(|| profile.default_output_dir.clone())
        .unwrap_or_else(paths::default_download_dir);
    let sub_defaults = match &subtitles {
        Some(svc) => svc.default_settings_or_fallback().await,
        None => app_domain::subtitle::SubtitleSettings::default(),
    };
    let requests = build_cli_download_requests(
        &catalog,
        &profile,
        &item,
        &args,
        quality,
        &output_root,
        &sub_defaults,
    )
    .await?;

    let (_, mac, _, device_secrets) = providers.load_runtime_credentials(profile.id).await?;
    let dp = &profile.device_profile;
    let portal: Arc<dyn StalkerPortalPort> = Arc::new(StalkerHttpAdapter::with_identity(
        profile.portal_url.clone(),
        mac,
        dp.clone(),
        device_secrets,
    )?);
    let (mc, lmc) = build_media_clients_with_headers(
        dp.effective_media_user_agent(),
        dp.media_referer.as_ref(),
    )?;
    let downloader: Arc<dyn MediaDownloaderPort> = Arc::new(ParallelMediaDownloader::new(mc, lmc));
    let mut manager = DownloadManager::new(portal, downloader, muxer, history, 1);
    if let Some(sub) = subtitles {
        manager = manager.with_subtitle_service(sub);
    }
    let _ = manager.recover_interrupted_jobs().await;
    let mut rx = manager.subscribe();

    let mut pending = std::collections::HashSet::new();
    for req in requests {
        let job = manager.enqueue(req).await?;
        pending.insert(job.id);
    }

    let mut last_print: Option<Instant> = None;
    let mut failed = false;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                let _ = manager.pause_all().await;
                writeln_io(
                    stdout,
                    "\nPaused cleanly. Run 'fedelm downloads resume <ID>' or 'fedelm downloads resume --all' to continue.",
                )?;
                return Ok(130);
            }
            ev = rx.recv() => match ev {
                Ok(DownloadEvent::Progress(p))
                    if last_print.is_none_or(|t| t.elapsed() >= Duration::from_millis(250)) =>
                {
                    last_print = Some(Instant::now());
                    writeln_io(
                        stdout,
                        &format!(
                            "{} B · {}/{} conns · {:.1} MB/s",
                            p.bytes_downloaded,
                            p.active_connections,
                            p.target_connections,
                            speed_mb(p.speed_bytes_per_sec)
                        ),
                    )?;
                }
                Ok(DownloadEvent::Completed { job_id, output_path, .. }) => {
                    writeln_io(stdout, &format!("Completed: {}", output_path.display()))?;
                    pending.remove(&job_id);
                }
                Ok(DownloadEvent::Failed { job_id, error }) => {
                    writeln_io(stdout, &format!("Failed: {error}"))?;
                    failed = true;
                    pending.remove(&job_id);
                }
                Ok(DownloadEvent::Paused { job_id, .. } | DownloadEvent::Cancelled { job_id }) => {
                    pending.remove(&job_id);
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        if pending.is_empty() {
            break;
        }
    }
    Ok(i32::from(failed))
}

async fn build_cli_download_requests(
    catalog: &CatalogService,
    profile: &ProviderProfile,
    item: &VodItem,
    args: &DownloadArgs,
    quality: QualityHeight,
    output_root: &std::path::Path,
    sub_defaults: &app_domain::subtitle::SubtitleSettings,
) -> Result<Vec<DownloadRequest>, DomainError> {
    let container = args
        .container
        .map_or(sub_defaults.default_container, Into::into);
    let subtitle_policy = args.subs.map_or(sub_defaults.policy, Into::into);
    let subtitle_languages = match args.sub_lang.as_deref() {
        Some(csv) => parse_language_list_csv(csv)?,
        None => sub_defaults.preferred_languages.clone(),
    };
    if item.kind == VodKind::Movie {
        let chosen = catalog
            .resolve_movie_file(
                item,
                args.language
                    .as_deref()
                    .or(profile.default_language.as_deref()),
                quality,
            )
            .await?;
        return Ok(vec![DownloadRequest {
            provider_id: profile.id,
            vod_id: item.id.clone(),
            show_title: item.name.clone(),
            season_number: None,
            episode_number: None,
            language: args
                .language
                .clone()
                .or_else(|| profile.default_language.clone()),
            quality,
            source_file: chosen,
            output_root: output_root.to_path_buf(),
            max_connections: args.connections,
            chunk_size_mb: None,
            container,
            subtitle_policy,
            subtitle_languages,
            imdb_id: item.imdb_id.clone(),
            tmdb_id: item.tmdb_id,
            year: item.year,
        }]);
    }
    let seasons = catalog.list_seasons(item).await?;
    let target_seasons: Vec<_> = if args.all_seasons {
        seasons
    } else {
        let season_no = args.season.unwrap_or(1);
        vec![seasons
            .into_iter()
            .find(|s| s.number == season_no)
            .ok_or_else(|| {
                DomainError::InvalidEpisodeSelection(format!("season {season_no} not found"))
            })?]
    };
    let selection = args
        .episodes
        .as_deref()
        .map(EpisodeSelection::parse)
        .transpose()?;
    let lang = args
        .language
        .clone()
        .or_else(|| profile.default_language.clone());
    let mut requests = Vec::new();
    for season in target_seasons {
        let episodes = catalog.list_episodes(item, &season).await?;
        for ep in episodes {
            if selection
                .as_ref()
                .is_some_and(|sel| !sel.contains(ep.number))
            {
                continue;
            }
            let files = catalog.list_files(&season, &ep).await?;
            let chosen = catalog.resolve_playable_file(&files, lang.as_deref(), quality)?;
            requests.push(DownloadRequest {
                provider_id: profile.id,
                vod_id: item.id.clone(),
                show_title: item.name.clone(),
                season_number: Some(season.number),
                episode_number: Some(ep.number),
                language: lang.clone(),
                quality,
                source_file: chosen,
                output_root: output_root.to_path_buf(),
                max_connections: args.connections,
                chunk_size_mb: None,
                container,
                subtitle_policy,
                subtitle_languages: subtitle_languages.clone(),
                imdb_id: item.imdb_id.clone(),
                tmdb_id: item.tmdb_id,
                year: item.year,
            });
        }
    }
    Ok(requests)
}

async fn handle_downloads_cmd(
    action: DownloadsSubcommand,
    providers: &Arc<ProviderService>,
    history: Arc<dyn DownloadHistoryStorePort>,
    muxer: Arc<dyn MuxerPort>,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let resolver = Arc::new(crate::tui_backend::ServicePortalResolver::fresh(
        Arc::clone(providers),
    ));
    let (mc, lmc) = build_media_clients_with_headers("KSPlayer", None)?;
    let downloader: Arc<dyn MediaDownloaderPort> = Arc::new(ParallelMediaDownloader::new(mc, lmc));
    // Placeholder portal only used if resolver is bypassed (resolver handles all provider IDs).
    let dummy_portal = Arc::new(StalkerHttpAdapter::new(
        PortalUrl::parse("https://portal.example.test/server/load.php", false)?,
        MacAddress::parse("00:1A:79:00:00:01")?,
    )?);
    let manager = DownloadManager::new(dummy_portal, downloader, muxer, history, 1)
        .with_portal_resolver(resolver);
    let _ = manager.recover_interrupted_jobs().await;

    match action {
        DownloadsSubcommand::List { provider, json } => {
            let pid = match provider {
                Some(sel) => Some(resolve_provider(providers, Some(&sel)).await?.id),
                None => None,
            };
            let jobs = manager.list_history(pid, 200).await?;
            if json {
                writeln_io(stdout, &encode_json(serde_json::to_string_pretty(&jobs))?)?;
            } else if jobs.is_empty() {
                writeln_io(stdout, "No downloads recorded.")?;
            } else {
                for j in &jobs {
                    writeln_io(
                        stdout,
                        &format!(
                            "[{}] {}  {}  ({} B)",
                            j.status.as_str(),
                            j.title,
                            j.id,
                            j.downloaded_bytes
                        ),
                    )?;
                }
            }
            Ok(0)
        }
        DownloadsSubcommand::Resume { job_id, all } => {
            let mut rx = manager.subscribe();
            let ids: Vec<Uuid> = if all {
                manager
                    .resume_all_paused()
                    .await?
                    .into_iter()
                    .map(|j| j.id)
                    .collect()
            } else {
                let raw = job_id.ok_or_else(|| {
                    DomainError::InvalidProviderSetting("pass <JOB_ID> or --all".to_owned())
                })?;
                let id = Uuid::parse_str(&raw).map_err(|_| {
                    DomainError::InvalidProviderSetting(format!("invalid job UUID: {raw}"))
                })?;
                vec![manager.resume(id).await?.id]
            };
            if ids.is_empty() {
                writeln_io(stdout, "No paused downloads to resume.")?;
                return Ok(0);
            }
            wait_cli_jobs(&manager, &mut rx, ids, stdout).await
        }
        DownloadsSubcommand::Discard { job_id, yes } => {
            if !yes {
                writeln_io(stdout, "Pass --yes to delete partial files.")?;
                return Ok(1);
            }
            let id = Uuid::parse_str(&job_id).map_err(|_| {
                DomainError::InvalidProviderSetting(format!("invalid job UUID: {job_id}"))
            })?;
            manager.cancel(id, true).await?;
            writeln_io(stdout, &format!("Discarded job {id}"))?;
            Ok(0)
        }
    }
}

async fn wait_cli_jobs(
    manager: &DownloadManager,
    rx: &mut tokio::sync::broadcast::Receiver<DownloadEvent>,
    ids: Vec<Uuid>,
    stdout: &mut (impl Write + Send),
) -> Result<i32, DomainError> {
    let mut pending: std::collections::HashSet<Uuid> = ids.into_iter().collect();
    let mut failed = false;
    while !pending.is_empty() {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                let _ = manager.pause_all().await;
                writeln_io(stdout, "\nPaused cleanly. Resume later with 'fedelm downloads resume --all'.")?;
                return Ok(130);
            }
            ev = rx.recv() => match ev {
                Ok(DownloadEvent::Completed { job_id, output_path, .. }) => {
                    writeln_io(stdout, &format!("Completed: {}", output_path.display()))?;
                    pending.remove(&job_id);
                }
                Ok(DownloadEvent::Failed { job_id, error }) => {
                    writeln_io(stdout, &format!("Failed: {error}"))?;
                    failed = true;
                    pending.remove(&job_id);
                }
                Ok(DownloadEvent::Paused { job_id, .. } | DownloadEvent::Cancelled { job_id }) => {
                    pending.remove(&job_id);
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    Ok(i32::from(failed))
}

async fn open_catalog(
    providers: &Arc<ProviderService>,
    selector: Option<&str>,
) -> Result<(CatalogService, ProviderProfile), DomainError> {
    let profile = resolve_provider(providers, selector).await?;
    let (_, mac, _, device_secrets) = providers.load_runtime_credentials(profile.id).await?;
    let adapter = Arc::new(StalkerHttpAdapter::with_identity(
        profile.portal_url.clone(),
        mac,
        profile.device_profile.clone(),
        device_secrets,
    )?);
    Ok((CatalogService::new(adapter), profile))
}

async fn find_title(catalog: &CatalogService, title: &str) -> Result<VodItem, DomainError> {
    let page = catalog
        .browse(CatalogQuery {
            search: Some(title.to_owned()),
            page: 1,
            page_size: 20,
            ..CatalogQuery::default()
        })
        .await?;
    page.items
        .iter()
        .find(|i| i.name.eq_ignore_ascii_case(title))
        .or_else(|| page.items.first())
        .cloned()
        .ok_or_else(|| DomainError::ProviderNotFound(format!("title not found: {title}")))
}

async fn resolve_provider(
    providers: &Arc<ProviderService>,
    selector: Option<&str>,
) -> Result<ProviderProfile, DomainError> {
    let list = providers.list_providers().await?;
    if let Some(target) = selector {
        if let Ok(id) = Uuid::parse_str(target) {
            if let Some(p) = list.into_iter().find(|p| p.id == id) {
                return Ok(p);
            }
            return Err(DomainError::ProviderNotFound(target.to_owned()));
        }
        return list
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(target))
            .ok_or_else(|| DomainError::ProviderNotFound(target.to_owned()));
    }
    list.into_iter()
        .find(|p| p.is_active)
        .ok_or_else(|| DomainError::ProviderNotFound("no active provider selected".to_owned()))
}

fn build_add_draft(
    args: ProviderAddArgs,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<ProviderDraft, DomainError> {
    let parsed_secrets = read_secrets(&args.identity, true, stdin, stdout)?;
    let mac_raw = parsed_secrets
        .mac
        .ok_or_else(|| DomainError::InvalidProviderSetting("MAC address is required".to_owned()))?;
    let mac = MacAddress::parse(secrecy::ExposeSecret::expose_secret(&mac_raw))?;
    let preset: DevicePreset = args
        .identity
        .preset
        .map_or(DevicePreset::Mag250, Into::into);
    let device_profile = merge_device_profile(DeviceProfile::from_preset(preset), &args.identity)?;
    let quality = QualityHeight::new(args.identity.quality.unwrap_or(1080))?;
    Ok(ProviderDraft {
        name: args.name,
        portal_url: PortalUrl::parse(&args.url, args.allow_insecure_http)?,
        allow_insecure_http: args.allow_insecure_http,
        secret_backend: if args.memory_only {
            SecretBackend::Memory
        } else {
            SecretBackend::Keyring
        },
        mac,
        portal_username: args.identity.username,
        portal_password: parsed_secrets.password,
        default_language: args.identity.language,
        default_quality: quality,
        default_output_dir: args.identity.output,
        max_connections: args.identity.connections.unwrap_or(DEFAULT_MAX_CONNECTIONS),
        max_concurrent_jobs: DEFAULT_MAX_CONCURRENT_JOBS,
        chunk_size_mb: args.identity.chunk_size_mb.unwrap_or(DEFAULT_CHUNK_SIZE_MB),
        device_profile,
        device_secrets: DeviceSecrets {
            serial_number: parsed_secrets.serial_number,
            device_id: parsed_secrets.device_id,
            device_id2: parsed_secrets.device_id2,
            signature: parsed_secrets.signature,
        },
    })
}

fn build_edit_patch(
    current: &ProviderProfile,
    args: &ProviderEditArgs,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<ProviderPatch, DomainError> {
    let parsed_secrets = read_secrets(&args.identity, false, stdin, stdout)?;
    let allow_http = args
        .allow_insecure_http
        .unwrap_or(current.allow_insecure_http);
    let portal_url = args
        .url
        .as_deref()
        .map(|u| PortalUrl::parse(u, allow_http))
        .transpose()?;
    let device_profile = merge_device_profile(current.device_profile.clone(), &args.identity)?;
    let clear = |k: ClearableSecret| args.clear_secrets.contains(&k);
    Ok(ProviderPatch {
        name: args.name.clone(),
        portal_url,
        allow_insecure_http: args.allow_insecure_http,
        portal_username: args.identity.username.clone().map(Some),
        default_language: args.identity.language.clone().map(Some),
        default_quality: args.identity.quality.map(QualityHeight::new).transpose()?,
        default_output_dir: args.identity.output.clone().map(Some),
        max_connections: args.identity.connections,
        chunk_size_mb: args.identity.chunk_size_mb,
        device_profile: Some(device_profile),
        mac: opt_patch(parsed_secrets.mac, false),
        portal_password: opt_patch(parsed_secrets.password, clear(ClearableSecret::Password)),
        serial_number: opt_patch(
            parsed_secrets.serial_number,
            clear(ClearableSecret::SerialNumber),
        ),
        device_id: opt_patch(parsed_secrets.device_id, clear(ClearableSecret::DeviceId)),
        device_id2: opt_patch(parsed_secrets.device_id2, clear(ClearableSecret::DeviceId2)),
        signature: opt_patch(parsed_secrets.signature, clear(ClearableSecret::Signature)),
        ..ProviderPatch::default()
    })
}

fn opt_patch(val: Option<SecretString>, clear: bool) -> SecretPatch {
    if clear {
        SecretPatch::Clear
    } else if let Some(v) = val {
        SecretPatch::Replace(v)
    } else {
        SecretPatch::Keep
    }
}

fn merge_device_profile(
    mut dp: DeviceProfile,
    flags: &IdentityFlags,
) -> Result<DeviceProfile, DomainError> {
    if let Some(p) = flags.preset {
        dp.preset = p.into();
    }
    macro_rules! set_opt {
        ($field:ident, $flag:ident) => {
            if let Some(v) = &flags.$flag {
                dp.$field = Some(v.clone());
            }
        };
    }
    set_opt!(stb_type, stb_type);
    set_opt!(portal_user_agent, user_agent);
    set_opt!(x_user_agent, x_user_agent);
    set_opt!(media_user_agent, media_user_agent);
    set_opt!(firmware_ver, firmware_ver);
    set_opt!(hw_version, hw_version);
    set_opt!(hw_version_2, hw_version_2);
    set_opt!(image_version, image_version);
    set_opt!(api_signature, api_signature);
    set_opt!(stb_lang, stb_lang);
    set_opt!(timezone, timezone);
    set_opt!(client_type, client_type);
    set_opt!(num_banks, num_banks);
    set_opt!(video_out, video_out);
    if let Some(hd) = flags.hd {
        dp.hd = hd;
    }
    if let Some(ref raw_ref) = flags.media_referer {
        dp.media_referer = Some(MediaUrl::parse(raw_ref)?);
    }
    dp.validate()?;
    Ok(dp)
}

fn read_secrets(
    flags: &IdentityFlags,
    require_mac: bool,
    stdin: &mut impl BufRead,
    stdout: &mut (impl Write + Send),
) -> Result<ParsedSecrets, DomainError> {
    if flags.secrets_json_stdin {
        let mut raw = String::new();
        stdin
            .read_to_string(&mut raw)
            .map_err(|e| DomainError::InvalidProviderSetting(format!("stdin read failed: {e}")))?;
        let val: Value = serde_json::from_str(&raw).map_err(|e| {
            DomainError::InvalidProviderSetting(format!("invalid secrets JSON: {e}"))
        })?;
        let get_s = |key: &str| {
            val.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| SecretString::from(s.to_owned()))
        };
        return Ok(ParsedSecrets {
            mac: get_s("mac"),
            password: get_s("password"),
            serial_number: get_s("serial_number"),
            device_id: get_s("device_id"),
            device_id2: get_s("device_id2"),
            signature: get_s("signature"),
        });
    }
    if flags.mac_stdin {
        let mut line = String::new();
        stdin
            .read_line(&mut line)
            .map_err(|e| DomainError::InvalidProviderSetting(format!("stdin read failed: {e}")))?;
        let trimmed = line.trim();
        return Ok(ParsedSecrets {
            mac: (!trimmed.is_empty()).then(|| SecretString::from(trimmed.to_owned())),
            ..ParsedSecrets::default()
        });
    }
    if !require_mac {
        return Ok(ParsedSecrets::default());
    }
    let mac = prompt_masked("MAC address: ", stdout)?;
    let password = if flags.username.is_some() {
        opt_secret(&prompt_masked("Portal password (optional): ", stdout)?)
    } else {
        None
    };
    write!(
        stdout,
        "Configure optional device identity (SN, Device ID, Device ID2, Signature)? [y/N]: "
    )
    .map_err(|e| DomainError::Storage(e.to_string()))?;
    stdout
        .flush()
        .map_err(|e| DomainError::Storage(e.to_string()))?;
    let mut answer = String::new();
    let _ = stdin.read_line(&mut answer);
    let mut out = ParsedSecrets {
        mac: Some(SecretString::from(mac)),
        password,
        ..ParsedSecrets::default()
    };
    if matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
        out.serial_number = opt_secret(&prompt_masked("Serial number (optional): ", stdout)?);
        out.device_id = opt_secret(&prompt_masked("Device ID (optional): ", stdout)?);
        out.device_id2 = opt_secret(&prompt_masked("Device ID 2 (optional): ", stdout)?);
        out.signature = opt_secret(&prompt_masked("Signature (optional): ", stdout)?);
    }
    Ok(out)
}

fn opt_secret(raw: &str) -> Option<SecretString> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| SecretString::from(trimmed.to_owned()))
}

fn prompt_masked(prompt: &str, stdout: &mut impl Write) -> Result<String, DomainError> {
    write!(stdout, "{prompt}").map_err(|e| DomainError::Storage(e.to_string()))?;
    stdout
        .flush()
        .map_err(|e| DomainError::Storage(e.to_string()))?;
    enable_raw_mode().map_err(|e| DomainError::Storage(e.to_string()))?;
    let mut buf = String::new();
    let res = loop {
        match event::read() {
            Ok(Event::Key(key)) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::Enter => break Ok(buf),
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    break Err(DomainError::Cancelled);
                }
                KeyCode::Backspace => {
                    if buf.pop().is_some() {
                        let _ = write!(stdout, "\x08 \x08");
                        let _ = stdout.flush();
                    }
                }
                KeyCode::Char(c) => {
                    buf.push(c);
                    let _ = write!(stdout, "•");
                    let _ = stdout.flush();
                }
                _ => {}
            },
            Ok(_) => {}
            Err(e) => break Err(DomainError::Storage(e.to_string())),
        }
    };
    let _ = disable_raw_mode();
    let _ = writeln!(stdout);
    res
}

fn encode_json(res: serde_json::Result<String>) -> Result<String, DomainError> {
    res.map_err(|e| DomainError::Storage(format!("json encode failed: {e}")))
}

fn writeln_io(stdout: &mut impl Write, line: &str) -> Result<(), DomainError> {
    writeln!(stdout, "{line}").map_err(|e| DomainError::Storage(e.to_string()))
}

#[allow(clippy::cast_precision_loss)]
fn speed_mb(bps: u64) -> f64 {
    bps as f64 / 1_000_000.0
}
