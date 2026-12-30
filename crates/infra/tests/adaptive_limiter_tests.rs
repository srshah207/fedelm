//! WHAT: Unit tests for the AIMD `AdaptiveLimiter` rate-limit controller.
//! WHY:  Prevents IPTV account bans by halving concurrency and honoring `Retry-After`.
//! FLOW: `acquire()` / `on_rate_limit()` -> Limit transitions & active-slot bounds.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_infra::adaptive_limiter::AdaptiveLimiter;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn steps_down_8_4_2_1_1_and_respects_cooldown() {
    let limiter = AdaptiveLimiter::new(8);
    assert_eq!(limiter.current_limit(), 8);

    assert_eq!(
        limiter.on_rate_limit(Some(Duration::from_millis(60))),
        (8, 4)
    );
    assert_eq!(limiter.current_limit(), 4);

    let t0 = Instant::now();
    let _permit = limiter
        .acquire(&CancellationToken::new())
        .await
        .expect("permit after cooldown");
    assert!(t0.elapsed() >= Duration::from_millis(45));

    assert_eq!(limiter.on_rate_limit(Some(Duration::ZERO)), (4, 2));
    assert_eq!(limiter.on_rate_limit(Some(Duration::ZERO)), (2, 1));
    assert_eq!(limiter.on_rate_limit(Some(Duration::ZERO)), (1, 1));
    assert_eq!(limiter.current_limit(), 1);
}

#[tokio::test]
async fn concurrent_permits_bounded_by_reduced_limit() {
    let limiter = Arc::new(AdaptiveLimiter::new(4));
    let _ = limiter.on_rate_limit(Some(Duration::ZERO));
    assert_eq!(limiter.current_limit(), 2);

    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::new();

    for _ in 0..6 {
        let l = Arc::clone(&limiter);
        let cur = Arc::clone(&in_flight);
        let pk = Arc::clone(&peak);
        handles.push(tokio::spawn(async move {
            let _permit = l.acquire(&CancellationToken::new()).await.expect("permit");
            let now = cur.fetch_add(1, Ordering::SeqCst) + 1;
            pk.fetch_max(now, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(25)).await;
            cur.fetch_sub(1, Ordering::SeqCst);
        }));
    }

    for h in handles {
        h.await.expect("task ok");
    }
    assert!(peak.load(Ordering::SeqCst) <= 2);
}
