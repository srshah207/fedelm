//! WHAT: AIMD adaptive concurrency limiter protecting IPTV accounts from rate limits.
//! WHY:  Halves active parallel connections immediately on 429/458/503 and enforces cooldowns.
//! FLOW: `acquire()` -> RAII `AdaptivePermit` -> `on_rate_limit(retry_after)` halves limit.

use std::sync::Arc;
use std::time::{Duration, Instant};

use app_domain::error::DomainError;
use tokio::sync::{Mutex, Notify};
use tokio_util::sync::CancellationToken;

struct LimiterState {
    active: u8,
    limit: u8,
    cooldown_until: Option<Instant>,
}

/// Dynamic concurrency gate that safely shrinks active slots without losing permits.
pub struct AdaptiveLimiter {
    state: Arc<Mutex<LimiterState>>,
    notify: Arc<Notify>,
    max_limit: u8,
}

pub struct AdaptivePermit {
    state: Arc<Mutex<LimiterState>>,
    notify: Arc<Notify>,
}

impl Drop for AdaptivePermit {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.state.try_lock() {
            guard.active = guard.active.saturating_sub(1);
            self.notify.notify_waiters();
            return;
        }
        // Fallback if contended at exact drop instant: release asynchronously on runtime.
        let state = Arc::clone(&self.state);
        let notify = Arc::clone(&self.notify);
        tokio::spawn(async move {
            let mut guard = state.lock().await;
            guard.active = guard.active.saturating_sub(1);
            notify.notify_waiters();
        });
    }
}

impl AdaptiveLimiter {
    #[must_use]
    pub fn new(initial_limit: u8) -> Self {
        let clamped = initial_limit.clamp(1, 16);
        Self {
            state: Arc::new(Mutex::new(LimiterState {
                active: 0,
                limit: clamped,
                cooldown_until: None,
            })),
            notify: Arc::new(Notify::new()),
            max_limit: clamped,
        }
    }

    #[must_use]
    pub fn max_limit(&self) -> u8 {
        self.max_limit
    }

    #[must_use]
    pub fn current_limit(&self) -> u8 {
        self.state.try_lock().map_or(1, |guard| guard.limit)
    }

    pub async fn active_count(&self) -> u8 {
        self.state.lock().await.active
    }

    /// Halves the concurrency cap (floor 1) and applies an optional cooldown window.
    #[must_use]
    pub fn on_rate_limit(&self, retry_after: Option<Duration>) -> (u8, u8) {
        let delay = retry_after.unwrap_or(Duration::from_millis(500));
        let deadline = Instant::now() + delay;
        if let Ok(mut guard) = self.state.try_lock() {
            let prev = guard.limit;
            let next = (prev / 2).max(1);
            guard.limit = next;
            guard.cooldown_until = Some(
                guard
                    .cooldown_until
                    .map_or(deadline, |existing| existing.max(deadline)),
            );
            self.notify.notify_waiters();
            return (prev, next);
        }
        (1, 1)
    }

    /// Waits for cooldown expiry and an available slot, returning an RAII permit.
    pub async fn acquire(&self, cancel: &CancellationToken) -> Result<AdaptivePermit, DomainError> {
        loop {
            if cancel.is_cancelled() {
                return Err(DomainError::Cancelled);
            }

            let wait_for = {
                let mut guard = self.state.lock().await;
                if let Some(until) = guard.cooldown_until {
                    let now = Instant::now();
                    if until > now {
                        Some(until - now)
                    } else {
                        guard.cooldown_until = None;
                        if guard.active < guard.limit {
                            guard.active = guard.active.saturating_add(1);
                            return Ok(AdaptivePermit {
                                state: Arc::clone(&self.state),
                                notify: Arc::clone(&self.notify),
                            });
                        }
                        None
                    }
                } else if guard.active < guard.limit {
                    guard.active = guard.active.saturating_add(1);
                    return Ok(AdaptivePermit {
                        state: Arc::clone(&self.state),
                        notify: Arc::clone(&self.notify),
                    });
                } else {
                    None
                }
            };

            if let Some(delay) = wait_for {
                tokio::select! {
                    () = cancel.cancelled() => return Err(DomainError::Cancelled),
                    () = tokio::time::sleep(delay) => {}
                }
            } else {
                tokio::select! {
                    () = cancel.cancelled() => return Err(DomainError::Cancelled),
                    () = self.notify.notified() => {}
                }
            }
        }
    }
}
