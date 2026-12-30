//! WHAT: Thin binary composition root for `fedelm` TUI and headless CLI modes.
//! WHY:  Wires SQLite, OS vault/RAM secrets, HTTP adapters, and `FFmpeg` into `app-core` & `app-tui`.
//! FLOW: `Cli::parse()` -> Logging -> Storage/Vault -> `app_tui::run` or `headless::run_with_deps`.

use std::io;
use std::process::ExitCode;
use std::sync::Arc;

use app_cli::demo_backend::DemoBackend;
use app_cli::headless::run_with_subtitles;
use app_cli::headless_args::{validate_demo_args, Cli};
use app_cli::logging::{init_cli_logging, init_tui_logging};
use app_cli::tui_backend::{build_portal_adapter, CoreBackend};
use app_core::connection_tester::{ConnectionTester, ConnectionTesterConfig};
use app_core::provider_service::ProviderService;
use app_core::subtitle_service::SubtitleService;
use app_domain::brand;
use app_domain::ports::{
    DownloadHistoryStorePort, MuxerPort, ProviderStorePort, SecretStorePort, SettingsStorePort,
};
use app_domain::provider::DEFAULT_MAX_CONCURRENT_JOBS;
use app_infra::ffmpeg_muxer::FfmpegMuxer;
use app_infra::opensubtitles_http::{HttpSubtitleFetcher, OpenSubtitlesHttpAdapter};
use app_infra::paths;
use app_infra::secret_store::{MemorySecretStore, OsKeyringSecretStore};
use app_infra::sqlite_store::SqliteProviderStore;
use clap::Parser;

#[allow(clippy::too_many_lines)]
#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    if let Err(err) = validate_demo_args(&cli) {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    if cli.demo {
        return run_demo().await;
    }
    let is_tui = cli.command.is_none();
    let _log_guard = if is_tui {
        match init_tui_logging() {
            Ok(guard) => Some(guard),
            Err(err) => {
                eprintln!("warning: file logging disabled: {err}");
                None
            }
        }
    } else {
        init_cli_logging(cli.verbose);
        None
    };

    let db_path = match cli.db_path.clone() {
        Some(path) => path,
        None => match paths::db_path() {
            Ok(path) => path,
            Err(err) => {
                eprintln!("error: {err}");
                return ExitCode::FAILURE;
            }
        },
    };
    let store = match SqliteProviderStore::open(&db_path) {
        Ok(s) => Arc::new(s),
        Err(err) => {
            eprintln!("error: failed to open database: {err}");
            return ExitCode::FAILURE;
        }
    };
    let secrets: Arc<dyn SecretStorePort> = if cli.memory_secrets {
        Arc::new(MemorySecretStore::new())
    } else {
        Arc::new(OsKeyringSecretStore::new(brand::KEYRING_SERVICE))
    };
    let muxer: Arc<dyn MuxerPort> = Arc::new(FfmpegMuxer::from_path());
    let store_port: Arc<dyn ProviderStorePort> = store.clone();
    let history_port: Arc<dyn DownloadHistoryStorePort> = store.clone();
    let settings_port: Arc<dyn SettingsStorePort> = store.clone();
    let subtitle_service = match (OpenSubtitlesHttpAdapter::new(), HttpSubtitleFetcher::new()) {
        (Ok(os), Ok(fetcher)) => Some(Arc::new(SubtitleService::new(
            Arc::new(os),
            settings_port,
            Arc::clone(&secrets),
            Arc::new(fetcher),
        ))),
        _ => None,
    };

    if is_tui {
        let providers = Arc::new(ProviderService::new(store_port.clone(), secrets));
        let tester = Arc::new(ConnectionTester::new(
            Arc::new(build_portal_adapter),
            Some(store_port),
            ConnectionTesterConfig::default(),
        ));
        let backend = Arc::new(
            CoreBackend::with_subtitle_service(
                providers,
                tester,
                history_port,
                muxer,
                DEFAULT_MAX_CONCURRENT_JOBS as usize,
                subtitle_service,
            )
            .with_update_store(store),
        );
        let _ = backend.startup_init().await;
        if let Err(err) = app_tui::runtime::run_with_options(backend, !cli.no_update_check).await {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mut stdin = io::BufReader::new(io::stdin());
    let mut stdout = io::stdout();
    match run_with_subtitles(
        cli,
        store_port,
        history_port,
        secrets,
        muxer,
        subtitle_service,
        &mut stdin,
        &mut stdout,
    )
    .await
    {
        Ok(code) => ExitCode::from(u8::try_from(code.clamp(0, 255)).unwrap_or(1)),
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run_demo() -> ExitCode {
    let backend = Arc::new(DemoBackend::new());
    if let Err(err) = app_tui::runtime::run_with_options(backend, false).await {
        eprintln!("error: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
