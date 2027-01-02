//! WHAT: Hardened `clap` derive argument schema for `fedelm` with zero secret argv flags.
//! WHY:  Prevents credentials from leaking into `ps aux`, Task Manager, or shell history.
//! FLOW: Process argv -> `Cli` / `Commands` -> Dispatched to TUI or `headless::run_with_deps`.

use std::path::PathBuf;

use app_domain::device_profile::DevicePreset;
use app_domain::vod::SortField;
use clap::{ArgAction, Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(
    name = "fedelm",
    version,
    about = "Refined Rust terminal studio and headless CLI for Stalker/Ministra IPTV VOD"
)]
pub struct Cli {
    /// Store provider secrets in RAM only for this session instead of the OS vault.
    #[arg(long, global = true)]
    pub memory_secrets: bool,

    #[arg(long, hide = true)]
    pub demo: bool,

    /// Override the SQLite database file path.
    #[arg(long, global = true)]
    pub db_path: Option<PathBuf>,

    #[arg(
        long,
        global = true,
        env = "FEDELM_NO_UPDATE_CHECK",
        help = "Disable background update checks in the TUI"
    )]
    pub no_update_check: bool,

    #[arg(
        short,
        long,
        global = true,
        action = ArgAction::Count,
        help = "Increase stderr diagnostic verbosity in headless mode (-v info, -vv debug)"
    )]
    pub verbose: u8,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

/// Ensures `--demo` is only used to launch the interactive TUI (never with subcommands).
pub fn validate_demo_args(cli: &Cli) -> Result<(), app_domain::error::DomainError> {
    if cli.demo && cli.command.is_some() {
        return Err(app_domain::error::DomainError::InvalidProviderSetting(
            "--demo launches the interactive TUI and cannot be combined with a subcommand"
                .to_owned(),
        ));
    }
    Ok(())
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    /// Manage saved Stalker/Ministra providers and run 5-stage diagnostics.
    Providers(ProvidersArgs),
    /// Search the active or specified provider's VOD catalog.
    Search(SearchArgs),
    /// Fetch metadata for a single title.
    Get(GetArgs),
    /// List episodes for a series season.
    List(ListArgs),
    #[command(
        about = "Download a movie or series episodes with parallel Range/HLS and FFmpeg remux"
    )]
    Download(DownloadArgs),
    /// Inspect, resume, or discard persisted download jobs across restarts.
    Downloads(DownloadsArgs),
    #[command(about = "Configure external integrations such as OpenSubtitles REST v1")]
    Config(ConfigArgs),
    /// Attach soft VLC-toggleable subtitles to existing local video files.
    Subtitles(SubtitlesArgs),
    #[command(about = "Check for or install a SHA-256-verified Fedelm release update")]
    Update(UpdateArgs),
    #[command(about = "Uninstall Fedelm and clean up PATH and OS integration")]
    Uninstall(UninstallArgs),
}

#[derive(Debug, Args)]
pub struct UninstallArgs {
    #[arg(
        long,
        help = "Also remove saved SQLite DB, logs, and OS keyring credentials"
    )]
    pub purge: bool,
    #[arg(
        short = 'y',
        long,
        help = "Skip confirmation prompt before uninstalling"
    )]
    pub yes: bool,
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Args)]
pub struct UpdateArgs {
    #[arg(
        long,
        help = "Check for updates without downloading or modifying files"
    )]
    pub check: bool,
    #[arg(long, help = "Install a specific release tag (for example v0.3.0)")]
    pub version: Option<String>,
    #[arg(
        short = 'y',
        long,
        help = "Skip confirmation prompt before replacing the binary"
    )]
    pub yes: bool,
    #[arg(long, help = "Update directly even if installed via a package manager")]
    pub force: bool,
    #[arg(long, help = "Emit update check status as JSON")]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub target: ConfigSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum ConfigSubcommand {
    #[command(
        about = "Configure OpenSubtitles settings and OS-vault credentials (no secret argv flags)"
    )]
    Opensubtitles(OpenSubtitlesArgs),
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Args)]
pub struct OpenSubtitlesArgs {
    #[arg(long)]
    pub enabled: Option<bool>,
    #[arg(long)]
    pub username: Option<String>,
    #[arg(long)]
    pub api_key_stdin: bool,
    #[arg(
        long,
        conflicts_with_all = ["api_key_stdin", "clear_api_key"],
        help = "Prompt interactively for the OpenSubtitles API key (hidden input)"
    )]
    pub prompt_api_key: bool,
    #[arg(long)]
    pub password_stdin: bool,
    #[arg(
        long,
        conflicts_with_all = ["password_stdin", "clear_password"],
        help = "Prompt interactively for the OpenSubtitles password (hidden input)"
    )]
    pub prompt_password: bool,
    #[arg(long)]
    pub clear_api_key: bool,
    #[arg(long)]
    pub clear_password: bool,
    #[arg(long, value_enum)]
    pub container: Option<ContainerArg>,
    #[arg(long, value_enum)]
    pub policy: Option<SubtitlePolicyArg>,
    #[arg(long)]
    pub languages: Option<String>,
    #[arg(long)]
    pub default_track_on: Option<bool>,
    #[arg(long)]
    pub exclude_mt: Option<bool>,
    #[arg(long)]
    pub exclude_hi: Option<bool>,
    #[command(subcommand)]
    pub action: Option<OpenSubtitlesAction>,
}

#[derive(Debug, Subcommand)]
pub enum OpenSubtitlesAction {
    #[command(about = "Verify OpenSubtitles API key and print remaining quota")]
    Test {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub enum ContainerArg {
    #[default]
    Mp4,
    Mkv,
}

impl From<ContainerArg> for app_domain::subtitle::OutputContainer {
    fn from(v: ContainerArg) -> Self {
        match v {
            ContainerArg::Mp4 => Self::Mp4,
            ContainerArg::Mkv => Self::Mkv,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub enum SubtitlePolicyArg {
    Off,
    Provider,
    #[default]
    Fallback,
    Both,
}

impl From<SubtitlePolicyArg> for app_domain::subtitle::SubtitlePolicy {
    fn from(v: SubtitlePolicyArg) -> Self {
        match v {
            SubtitlePolicyArg::Off => Self::Off,
            SubtitlePolicyArg::Provider => Self::ProviderOnly,
            SubtitlePolicyArg::Fallback => Self::FallbackToOpenSubtitles,
            SubtitlePolicyArg::Both => Self::ProviderAndOpenSubtitles,
        }
    }
}

#[derive(Debug, Args)]
pub struct SubtitlesArgs {
    #[command(subcommand)]
    pub action: SubtitlesSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum SubtitlesSubcommand {
    /// Soft-mux VLC-toggleable subtitles into an existing local video without re-downloading.
    Attach(AttachSubtitlesArgs),
}

#[derive(Debug, Args)]
pub struct AttachSubtitlesArgs {
    pub video_path: PathBuf,
    #[arg(long)]
    pub title: String,
    #[arg(long)]
    pub year: Option<u16>,
    #[arg(long)]
    pub season: Option<u32>,
    #[arg(long)]
    pub episode: Option<u32>,
    #[arg(long)]
    pub lang: Option<String>,
    #[arg(long, default_value_t = 0)]
    pub offset_ms: i64,
    #[arg(
        long,
        value_enum,
        help = "Output container (auto-detected from video file extension if omitted)"
    )]
    pub container: Option<ContainerArg>,
}

#[derive(Debug, Args)]
pub struct DownloadsArgs {
    #[command(subcommand)]
    pub action: DownloadsSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum DownloadsSubcommand {
    List {
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Resume {
        job_id: Option<String>,
        #[arg(long)]
        all: bool,
    },
    Discard {
        job_id: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Args)]
pub struct ProvidersArgs {
    #[command(subcommand)]
    pub action: ProviderSubcommand,
}

#[derive(Debug, Subcommand)]
pub enum ProviderSubcommand {
    List {
        #[arg(long)]
        json: bool,
    },
    Add(Box<ProviderAddArgs>),
    Edit(Box<ProviderEditArgs>),
    Test {
        target: String,
        #[arg(long)]
        json: bool,
    },
    Use {
        target: String,
    },
    Remove {
        target: String,
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum PresetArg {
    Mag250,
    Mag254,
    Mag270,
    Mag322,
    Mag420,
    Mag524,
    Custom,
}

impl From<PresetArg> for DevicePreset {
    fn from(value: PresetArg) -> Self {
        match value {
            PresetArg::Mag250 => Self::Mag250,
            PresetArg::Mag254 => Self::Mag254,
            PresetArg::Mag270 => Self::Mag270,
            PresetArg::Mag322 => Self::Mag322,
            PresetArg::Mag420 => Self::Mag420,
            PresetArg::Mag524 => Self::Mag524,
            PresetArg::Custom => Self::Custom,
        }
    }
}

/// Explicitly omits `mac` so the primary provider identifier can never be cleared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ClearableSecret {
    Password,
    #[value(name = "serial_number")]
    SerialNumber,
    #[value(name = "device_id")]
    DeviceId,
    #[value(name = "device_id2")]
    DeviceId2,
    Signature,
}

#[derive(Debug, Args)]
pub struct IdentityFlags {
    #[arg(long)]
    pub preset: Option<PresetArg>,
    #[arg(long)]
    pub stb_type: Option<String>,
    #[arg(long)]
    pub user_agent: Option<String>,
    #[arg(long)]
    pub x_user_agent: Option<String>,
    #[arg(long)]
    pub media_user_agent: Option<String>,
    #[arg(long)]
    pub firmware_ver: Option<String>,
    #[arg(long)]
    pub hw_version: Option<String>,
    #[arg(long)]
    pub hw_version_2: Option<String>,
    #[arg(long)]
    pub image_version: Option<String>,
    #[arg(long)]
    pub api_signature: Option<String>,
    #[arg(long)]
    pub media_referer: Option<String>,
    #[arg(long)]
    pub stb_lang: Option<String>,
    #[arg(long)]
    pub timezone: Option<String>,
    #[arg(long)]
    pub client_type: Option<String>,
    #[arg(long)]
    pub num_banks: Option<String>,
    #[arg(long)]
    pub video_out: Option<String>,
    #[arg(long)]
    pub hd: Option<bool>,
    #[arg(long)]
    pub username: Option<String>,
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=16))]
    pub connections: Option<u8>,
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=16))]
    pub chunk_size_mb: Option<u8>,
    #[arg(long)]
    pub language: Option<String>,
    #[arg(long)]
    pub quality: Option<u32>,
    #[arg(long)]
    pub output: Option<PathBuf>,
    #[arg(long)]
    pub mac_stdin: bool,
    #[arg(long)]
    pub secrets_json_stdin: bool,
}

#[derive(Debug, Args)]
pub struct ProviderAddArgs {
    #[arg(long)]
    pub name: String,
    #[arg(long)]
    pub url: String,
    #[arg(long)]
    pub allow_insecure_http: bool,
    #[arg(long)]
    pub memory_only: bool,
    #[command(flatten)]
    pub identity: IdentityFlags,
}

#[derive(Debug, Args)]
pub struct ProviderEditArgs {
    pub target: String,
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long)]
    pub url: Option<String>,
    #[arg(long)]
    pub allow_insecure_http: Option<bool>,
    #[arg(long = "clear-secret", value_enum)]
    pub clear_secrets: Vec<ClearableSecret>,
    #[command(flatten)]
    pub identity: IdentityFlags,
}

#[derive(Debug, Clone, Copy, Default, ValueEnum)]
pub enum SortArg {
    #[default]
    Added,
    Name,
    Rating,
    Year,
}

impl From<SortArg> for SortField {
    fn from(value: SortArg) -> Self {
        match value {
            SortArg::Added => Self::Added,
            SortArg::Name => Self::Name,
            SortArg::Rating => Self::Rating,
            SortArg::Year => Self::Year,
        }
    }
}

#[derive(Debug, Args)]
pub struct SearchArgs {
    pub query: String,
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long, value_enum, default_value_t = SortArg::Added)]
    pub sort: SortArg,
    #[arg(long)]
    pub desc: bool,
    #[arg(long, default_value_t = 50)]
    pub limit: u32,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct GetArgs {
    pub title: String,
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    pub title: String,
    #[arg(long)]
    pub season: u32,
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Args)]
pub struct DownloadArgs {
    pub title: String,
    #[arg(long)]
    pub season: Option<u32>,
    #[arg(
        long,
        conflicts_with_all = ["season", "episodes"],
        help = "Download every episode across all seasons"
    )]
    pub all_seasons: bool,
    #[arg(long)]
    pub episodes: Option<String>,
    #[arg(long)]
    pub language: Option<String>,
    #[arg(long, default_value_t = 1080)]
    pub quality: u32,
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=16))]
    pub connections: Option<u8>,
    #[arg(long)]
    pub output: Option<PathBuf>,
    #[arg(long)]
    pub provider: Option<String>,
    #[arg(long, value_enum)]
    pub container: Option<ContainerArg>,
    #[arg(long, value_enum)]
    pub subs: Option<SubtitlePolicyArg>,
    #[arg(long)]
    pub sub_lang: Option<String>,
}
