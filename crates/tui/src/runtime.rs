//! WHAT: Panic-safe Crossterm terminal guard and async `tokio::select!` event loop.
//! WHY:  Prevents stuck raw-mode terminals on panic and keeps network IO off the render thread.
//! FLOW: `TerminalGuard` -> `EventStream` + 60ms Tick + Backend Actions -> `reduce` -> `render`.

use std::collections::HashSet;
use std::io::{self, Stdout};
use std::sync::Arc;
use std::time::Duration;

use app_domain::error::DomainError;
use crossterm::event::{DisableMouseCapture, EnableMouseCapture, Event, EventStream};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use futures::StreamExt;
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use tokio::sync::{broadcast, mpsc};
use tokio_util::sync::CancellationToken;

use crate::action::{Action, Effect, PendingDraftEffect, PendingSubtitleEffect};
use crate::backend::AppBackend;
use crate::components::render;
use crate::reducer::reduce;
use crate::state::AppState;
use crate::theme::Theme;

const TICK_INTERVAL: Duration = Duration::from_millis(60);

/// RAII guard restoring terminal mode, alternate screen, mouse capture, and cursor on exit.
pub struct TerminalGuard {
    restored: bool,
}

impl TerminalGuard {
    pub fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen, EnableMouseCapture)?;
        Ok(Self { restored: false })
    }

    pub fn restore(&mut self) {
        if !self.restored {
            let _ = disable_raw_mode();
            let _ = execute!(io::stdout(), LeaveAlternateScreen, DisableMouseCapture);
            let _ = execute!(io::stdout(), crossterm::cursor::Show);
            self.restored = true;
        }
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = disable_raw_mode();
        let _ = execute!(
            io::stdout(),
            LeaveAlternateScreen,
            DisableMouseCapture,
            crossterm::cursor::Show
        );
        previous(info);
    }));
}

#[cfg(feature = "effects")]
fn create_fade_effect(theme: Theme) -> Option<tachyonfx::Effect> {
    if std::env::var_os("REDUCED_MOTION").is_some() {
        return None;
    }
    Some(tachyonfx::fx::fade_from(
        theme.canvas_bg,
        theme.canvas_bg,
        180,
    ))
}

struct RuntimeCtx {
    backend: Arc<dyn AppBackend>,
    tx: mpsc::UnboundedSender<Action>,
    active_test_cancel: Option<CancellationToken>,
    in_flight_posters: HashSet<String>,
}

/// Launches the live interactive Ratatui event loop wired to `backend`.
pub async fn run(backend: Arc<dyn AppBackend>) -> Result<(), DomainError> {
    run_with_options(backend, true).await
}

/// Launches the live interactive event loop with optional background update check.
pub async fn run_with_options(
    backend: Arc<dyn AppBackend>,
    check_updates: bool,
) -> Result<(), DomainError> {
    install_panic_hook();
    let mut guard =
        TerminalGuard::enter().map_err(|e| DomainError::Storage(format!("terminal init: {e}")))?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))
        .map_err(|e| DomainError::Storage(format!("terminal backend: {e}")))?;

    let result = run_loop(&mut terminal, backend, check_updates).await;
    guard.restore();
    result
}

async fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    backend: Arc<dyn AppBackend>,
    check_updates: bool,
) -> Result<(), DomainError> {
    let theme = Theme::detect();
    let mut state = AppState::new(theme.mode);
    state.poster_cache = crate::poster_cache::PosterCache::detect_live();
    let (action_tx, mut action_rx) = mpsc::unbounded_channel::<Action>();

    spawn_download_listener(&backend, &action_tx);
    let mut ctx = RuntimeCtx {
        backend,
        tx: action_tx,
        active_test_cancel: None,
        in_flight_posters: HashSet::new(),
    };
    dispatch_effect(&mut ctx, &mut state, Effect::LoadProviders);
    dispatch_effect(&mut ctx, &mut state, Effect::LoadDownloads);
    dispatch_effect(&mut ctx, &mut state, Effect::CheckFfmpeg);
    dispatch_effect(&mut ctx, &mut state, Effect::LoadSubtitleSettings);
    if check_updates {
        dispatch_effect(&mut ctx, &mut state, Effect::CheckForUpdates);
    }

    #[cfg(feature = "effects")]
    let mut startup_effect = create_fade_effect(state.theme);

    let mut events = EventStream::new();
    let mut tick = tokio::time::interval(TICK_INTERVAL);

    loop {
        if state.poster_cache.is_live() {
            if let Some(url) = state
                .library
                .selected_item()
                .and_then(|item| item.poster_url.clone())
            {
                if !state.poster_cache.contains(&url)
                    && !state.poster_cache.is_failed(&url)
                    && ctx.in_flight_posters.insert(url.as_str().to_owned())
                {
                    dispatch_effect(&mut ctx, &mut state, Effect::FetchPoster { url });
                }
            }
        }

        terminal
            .draw(|frame| {
                render(frame, &mut state);
                #[cfg(feature = "effects")]
                if let Some(effect) = startup_effect.as_mut() {
                    if !effect.done() {
                        let area = frame.area();
                        effect.process(
                            tachyonfx::Duration::from_millis(60),
                            frame.buffer_mut(),
                            area,
                        );
                    }
                }
            })
            .map_err(|e| DomainError::Storage(format!("terminal draw: {e}")))?;

        let next_action = tokio::select! {
            maybe_ev = events.next() => match maybe_ev {
                Some(Ok(Event::Key(key))) => Some(Action::Key(key)),
                Some(Ok(Event::Mouse(mouse))) => Some(Action::Mouse(mouse)),
                Some(Ok(Event::Resize(w, h))) => Some(Action::Resize(w, h)),
                Some(Ok(_)) => None,
                Some(Err(err)) => Some(Action::Error(format!("terminal input: {err}"))),
                None => break,
            },
            _ = tick.tick() => Some(Action::Tick),
            maybe_action = action_rx.recv() => maybe_action,
        };

        if let Some(action) = next_action {
            let effects = reduce(&mut state, action);
            for effect in effects {
                if effect == Effect::Quit {
                    if let Some(token) = ctx.active_test_cancel.take() {
                        token.cancel();
                    }
                    return Ok(());
                }
                if effect == Effect::PauseAllAndQuit {
                    if let Some(token) = ctx.active_test_cancel.take() {
                        token.cancel();
                    }
                    let _ = ctx.backend.pause_all_downloads().await;
                    return Ok(());
                }
                dispatch_effect(&mut ctx, &mut state, effect);
            }
            if state.should_quit {
                if let Some(token) = ctx.active_test_cancel.take() {
                    token.cancel();
                }
                return Ok(());
            }
        }
    }

    Ok(())
}

fn spawn_download_listener(backend: &Arc<dyn AppBackend>, tx: &mpsc::UnboundedSender<Action>) {
    let mut rx = backend.subscribe_downloads();
    let tx = tx.clone();
    tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if tx.send(Action::DownloadEvent(ev)).is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    if tx.send(Action::DownloadStreamLagged(skipped)).is_err() {
                        break;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

fn dispatch_effect(ctx: &mut RuntimeCtx, state: &mut AppState, effect: Effect) {
    match effect {
        Effect::CancelTestConnection => {
            if let Some(token) = ctx.active_test_cancel.take() {
                token.cancel();
            }
        }
        Effect::StartTestConnection { .. } => {
            if let Some(token) = ctx.active_test_cancel.take() {
                token.cancel();
            }
            let Some(pending) = state.pending_drafts.pop_front() else {
                return;
            };
            let token = CancellationToken::new();
            ctx.active_test_cancel = Some(token.clone());
            spawn_test_connection(ctx, pending, token);
        }
        Effect::SaveProvider { .. } => {
            if let Some(pending) = state.pending_drafts.pop_front() {
                spawn_save_provider(ctx, pending);
            }
        }
        Effect::EnqueueDownloads => {
            if let Some(requests) = state.pending_downloads.pop_front() {
                let backend = Arc::clone(&ctx.backend);
                let tx = ctx.tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(Action::DownloadsEnqueued(
                        backend.enqueue_downloads(requests).await,
                    ));
                });
            }
        }
        Effect::SaveSubtitleSettings | Effect::TestOpenSubtitles | Effect::AttachSubtitles => {
            if let Some(pending) = state.pending_subtitles.pop_front() {
                spawn_subtitle_effect(Arc::clone(&ctx.backend), ctx.tx.clone(), pending);
            }
        }
        other => spawn_simple_effect(Arc::clone(&ctx.backend), ctx.tx.clone(), other),
    }
}

fn spawn_save_provider(ctx: &RuntimeCtx, pending: PendingDraftEffect) {
    let backend = Arc::clone(&ctx.backend);
    let tx = ctx.tx.clone();
    tokio::spawn(async move {
        let res = match pending {
            PendingDraftEffect::Create(draft) => backend.create_provider(draft).await,
            PendingDraftEffect::Update(id, patch) => backend.update_provider(id, patch).await,
            PendingDraftEffect::TestNew { .. } | PendingDraftEffect::TestSaved { .. } => return,
        };
        let _ = tx.send(Action::ProviderSaved(res.map(Box::new)));
    });
}

fn spawn_test_connection(ctx: &RuntimeCtx, pending: PendingDraftEffect, cancel: CancellationToken) {
    let backend = Arc::clone(&ctx.backend);
    let tx = ctx.tx.clone();
    let (step_tx, mut step_rx) = mpsc::channel(32);
    let tx_steps = tx.clone();
    tokio::spawn(async move {
        while let Some(step) = step_rx.recv().await {
            if tx_steps.send(Action::TestConnStep(step)).is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let res = match pending {
            PendingDraftEffect::TestNew { draft } => {
                backend.test_connection(None, draft, step_tx, cancel).await
            }
            PendingDraftEffect::TestSaved {
                provider_id,
                patch_override,
            } => {
                backend
                    .test_saved_provider(provider_id, patch_override, step_tx, cancel)
                    .await
            }
            PendingDraftEffect::Create(_) | PendingDraftEffect::Update(_, _) => return,
        };
        let _ = tx.send(Action::TestConnFinished(res));
    });
}

fn spawn_simple_effect(
    backend: Arc<dyn AppBackend>,
    tx: mpsc::UnboundedSender<Action>,
    effect: Effect,
) {
    tokio::spawn(async move {
        match effect {
            Effect::LoadProviders => {
                let _ = tx.send(Action::ProvidersLoaded(backend.load_providers().await));
            }
            Effect::DeleteProvider(id) => {
                let res = backend.delete_provider(id).await.map(|()| id);
                let _ = tx.send(Action::ProviderDeleted(res));
            }
            Effect::ActivateProvider(id) => match backend.activate_provider(id).await {
                Ok(()) => {
                    let _ = tx.send(Action::ProvidersLoaded(backend.load_providers().await));
                }
                Err(err) => {
                    let _ = tx.send(Action::Error(err.to_string()));
                }
            },
            Effect::LoadCategories { .. }
            | Effect::LoadCatalogPage { .. }
            | Effect::LoadSeasons { .. }
            | Effect::LoadEpisodes { .. }
            | Effect::LoadFiles { .. }
            | Effect::FetchPoster { .. }
            | Effect::PlayVod { .. } => run_catalog_effect(backend, tx, effect).await,
            Effect::LoadDownloads
            | Effect::PauseDownload(_)
            | Effect::ResumeDownload(_)
            | Effect::CancelDownload { .. }
            | Effect::ClearCompletedDownloads
            | Effect::ClearFailedDownloads
            | Effect::DeleteDownloads(_)
            | Effect::CheckFfmpeg
            | Effect::CheckForUpdates => run_download_effect(backend, tx, effect).await,
            _ => {}
        }
    });
}

async fn run_catalog_effect(
    backend: Arc<dyn AppBackend>,
    tx: mpsc::UnboundedSender<Action>,
    effect: Effect,
) {
    match effect {
        Effect::LoadCategories { seq } => {
            let _ = tx.send(Action::CategoriesLoaded {
                seq,
                result: backend.load_categories().await,
            });
        }
        Effect::LoadCatalogPage { seq, query, append } => {
            let _ = tx.send(Action::CatalogPageLoaded {
                seq,
                append,
                result: backend.load_catalog_page(query).await,
            });
        }
        Effect::LoadSeasons { seq, vod } => {
            let vod_id = vod.id.clone();
            let _ = tx.send(Action::SeasonsLoaded {
                seq,
                vod_id,
                result: backend.load_seasons(*vod).await,
            });
        }
        Effect::LoadEpisodes { seq, vod, season } => {
            let season_id = season.id.clone();
            let _ = tx.send(Action::EpisodesLoaded {
                seq,
                season_id,
                result: backend.load_episodes(*vod, season).await,
            });
        }
        Effect::LoadFiles {
            seq,
            season,
            episode,
        } => {
            let episode_id = episode.id.clone();
            let _ = tx.send(Action::FilesLoaded {
                seq,
                episode_id,
                result: backend.load_files(season, episode).await,
            });
        }
        Effect::PlayVod {
            vod,
            season,
            episode,
            local_path,
        } => {
            let res = backend.play_vod(*vod, season, episode, local_path).await;
            let _ = tx.send(Action::PlayStarted(res));
        }
        Effect::FetchPoster { url } => {
            let res = backend.fetch_poster_bytes(url.clone()).await;
            #[cfg(feature = "poster-preview")]
            let res = match res {
                Ok(bytes) => {
                    let decode = tokio::task::spawn_blocking(move || {
                        crate::poster_cache::decode_poster_bounded(&bytes)
                            .map(crate::poster_cache::DecodedPoster::new)
                    })
                    .await;
                    match decode {
                        Ok(Ok(poster)) => Ok(poster),
                        Ok(Err(e)) => Err(DomainError::InvalidMediaUrl(e)),
                        Err(e) => Err(DomainError::Storage(format!("poster task: {e}"))),
                    }
                }
                Err(err) => Err(err),
            };
            #[cfg(not(feature = "poster-preview"))]
            let res = res.map(|_| crate::poster_cache::DecodedPoster);
            let _ = tx.send(Action::PosterLoaded { url, result: res });
        }
        _ => {}
    }
}

async fn run_download_effect(
    backend: Arc<dyn AppBackend>,
    tx: mpsc::UnboundedSender<Action>,
    effect: Effect,
) {
    match effect {
        Effect::LoadDownloads => {
            let _ = tx.send(Action::DownloadsLoaded(backend.list_downloads().await));
        }
        Effect::PauseDownload(id) => {
            if let Err(err) = backend.pause_download(id).await {
                let _ = tx.send(Action::DownloadActionFailed(err.to_string()));
            }
        }
        Effect::CancelDownload { job_id, discard } => {
            if let Err(err) = backend.cancel_download(job_id, discard).await {
                let _ = tx.send(Action::DownloadActionFailed(err.to_string()));
            } else if discard {
                let _ = tx.send(Action::DownloadsLoaded(backend.list_downloads().await));
            }
        }
        Effect::ResumeDownload(id) => {
            if let Err(err) = backend.resume_download(id).await {
                let _ = tx.send(Action::DownloadActionFailed(err.to_string()));
            } else {
                let _ = tx.send(Action::DownloadsLoaded(backend.list_downloads().await));
            }
        }
        Effect::ClearCompletedDownloads => match backend.clear_completed_downloads().await {
            Ok(_) => {
                let _ = tx.send(Action::DownloadsLoaded(backend.list_downloads().await));
            }
            Err(err) => {
                let _ = tx.send(Action::DownloadActionFailed(err.to_string()));
            }
        },
        Effect::ClearFailedDownloads => match backend.clear_failed_downloads().await {
            Ok(_) => {
                let _ = tx.send(Action::DownloadsLoaded(backend.list_downloads().await));
            }
            Err(err) => {
                let _ = tx.send(Action::DownloadActionFailed(err.to_string()));
            }
        },
        Effect::DeleteDownloads(ids) => match backend.delete_downloads(ids).await {
            Ok(_) => {
                let _ = tx.send(Action::DownloadsLoaded(backend.list_downloads().await));
            }
            Err(err) => {
                let _ = tx.send(Action::DownloadActionFailed(err.to_string()));
            }
        },
        Effect::CheckFfmpeg => {
            let _ = tx.send(Action::FfmpegChecked(backend.check_ffmpeg().await));
        }
        Effect::CheckForUpdates => {
            let _ = tx.send(Action::UpdateChecked(backend.check_for_updates().await));
        }
        Effect::LoadSubtitleSettings => {
            let _ = tx.send(Action::SubtitleSettingsLoaded(
                backend.load_subtitle_settings().await,
            ));
        }
        _ => {}
    }
}

fn spawn_subtitle_effect(
    backend: Arc<dyn AppBackend>,
    tx: mpsc::UnboundedSender<Action>,
    pending: PendingSubtitleEffect,
) {
    tokio::spawn(async move {
        match pending {
            PendingSubtitleEffect::Save {
                settings,
                api_key_patch,
                password_patch,
            } => {
                let _ = tx.send(Action::SubtitleSettingsSaved(
                    backend
                        .save_subtitle_settings(settings, api_key_patch, password_patch)
                        .await,
                ));
            }
            PendingSubtitleEffect::TestOpenSubtitles {
                api_key_override,
                username_override,
                password_override,
            } => {
                let _ = tx.send(Action::OpenSubtitlesTested(
                    backend
                        .test_opensubtitles(api_key_override, username_override, password_override)
                        .await,
                ));
            }
            PendingSubtitleEffect::Attach {
                video_path,
                title,
                year,
                season_number,
                episode_number,
                imdb_id,
                tmdb_id,
                languages,
                container,
            } => {
                let _ = tx.send(Action::SubtitlesAttached(
                    backend
                        .attach_subtitles(
                            video_path,
                            title,
                            year,
                            season_number,
                            episode_number,
                            imdb_id,
                            tmdb_id,
                            languages,
                            container,
                        )
                        .await,
                ));
            }
        }
    });
}
