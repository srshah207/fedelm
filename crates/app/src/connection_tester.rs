//! WHAT: Streaming 5-stage connection diagnostic pipeline with timeout and cancel support.
//! WHY:  Turns opaque Stalker portal failures into live, actionable per-stage feedback.
//! FLOW: `TestTarget` -> 5 async probes -> `mpsc` step updates + persisted `ConnectionReport`.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use app_domain::error::DomainError;
use app_domain::ports::{ProviderStorePort, StalkerPortalPort};
use app_domain::provider::{
    ConnectionReport, DiagnosticStage, DiagnosticStatus, DiagnosticStepUpdate, ProviderDraft,
    TestStatus,
};
use app_domain::value_objects::PortalUrl;
use app_domain::vod::CatalogQuery;
use jiff::Timestamp;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub type PortalFactory =
    Arc<dyn Fn(&ProviderDraft) -> Result<Arc<dyn StalkerPortalPort>, DomainError> + Send + Sync>;

#[derive(Debug, Clone)]
pub struct ConnectionTesterConfig {
    pub stage_timeout: Duration,
}

impl Default for ConnectionTesterConfig {
    fn default() -> Self {
        Self {
            stage_timeout: Duration::from_secs(15),
        }
    }
}

#[derive(Debug, Clone)]
pub struct TestTarget {
    pub provider_id: Option<Uuid>,
    pub draft: ProviderDraft,
}

pub struct ConnectionTester {
    portal_factory: PortalFactory,
    store: Option<Arc<dyn ProviderStorePort>>,
    config: ConnectionTesterConfig,
}

impl ConnectionTester {
    #[must_use]
    pub fn new(
        portal_factory: PortalFactory,
        store: Option<Arc<dyn ProviderStorePort>>,
        config: ConnectionTesterConfig,
    ) -> Self {
        Self {
            portal_factory,
            store,
            config,
        }
    }

    pub async fn run(
        &self,
        target: TestTarget,
        progress_tx: mpsc::Sender<DiagnosticStepUpdate>,
        cancel: CancellationToken,
    ) -> Result<ConnectionReport, DomainError> {
        if cancel.is_cancelled() {
            return Err(DomainError::Cancelled);
        }

        let started = Instant::now();
        let mut steps = Vec::with_capacity(DiagnosticStage::ALL.len());

        let Some(portal) = self
            .run_endpoint_stage(&target, &progress_tx, &mut steps)
            .await
        else {
            return Ok(self.finalize_from_steps(&target, steps, started).await);
        };

        if self
            .run_portal_stages(&target, &portal, &progress_tx, &mut steps, &cancel)
            .await?
        {
            let p5 = Arc::clone(&portal);
            let _ = self
                .run_stage(
                    &target,
                    &progress_tx,
                    &mut steps,
                    &cancel,
                    DiagnosticStage::CatalogProbe,
                    async move {
                        let page = p5
                            .get_catalog_page(CatalogQuery {
                                page: 1,
                                page_size: 10,
                                ..CatalogQuery::default()
                            })
                            .await?;
                        Ok(format!("Catalog reachable ({} items)", page.total_items))
                    },
                )
                .await?;
        }

        Ok(self.finalize_from_steps(&target, steps, started).await)
    }

    async fn run_portal_stages(
        &self,
        target: &TestTarget,
        portal: &Arc<dyn StalkerPortalPort>,
        progress_tx: &mpsc::Sender<DiagnosticStepUpdate>,
        steps: &mut Vec<DiagnosticStepUpdate>,
        cancel: &CancellationToken,
    ) -> Result<bool, DomainError> {
        let p2 = Arc::clone(portal);
        if self
            .run_stage(
                target,
                progress_tx,
                steps,
                cancel,
                DiagnosticStage::NetworkReachability,
                async move {
                    p2.probe_reachability()
                        .await
                        .map(|()| "Portal reachable without redirects".to_owned())
                },
            )
            .await?
            .is_none()
        {
            return Ok(false);
        }

        let p3 = Arc::clone(portal);
        if self
            .run_stage(
                target,
                progress_tx,
                steps,
                cancel,
                DiagnosticStage::StbHandshake,
                async move {
                    let info = p3.handshake().await?;
                    Ok(if info.cookie_only {
                        "Authenticated via cookie-only fast path".to_owned()
                    } else {
                        "Session token acquired".to_owned()
                    })
                },
            )
            .await?
            .is_none()
        {
            return Ok(false);
        }

        let p4 = Arc::clone(portal);
        let user = target.draft.portal_username.clone();
        let pass = target.draft.portal_password.clone();
        let stb_label = target.draft.device_profile.effective_stb_type().to_owned();
        let configured_ids = target.draft.device_secrets.configured_labels();
        let ok = self
            .run_stage(
                target,
                progress_tx,
                steps,
                cancel,
                DiagnosticStage::ProfileAndAuth,
                async move {
                    let out = p4.verify_profile(user, pass).await?;
                    let suffix = if configured_ids.is_empty() {
                        String::new()
                    } else {
                        format!(" ({} set)", configured_ids.join(", "))
                    };
                    Ok(if out.requires_second_step {
                        format!("{stb_label} profile verified after second-step auth{suffix}")
                    } else {
                        format!("{stb_label} profile accepted{suffix}")
                    })
                },
            )
            .await?
            .is_some();
        Ok(ok)
    }

    async fn run_endpoint_stage(
        &self,
        target: &TestTarget,
        progress_tx: &mpsc::Sender<DiagnosticStepUpdate>,
        steps: &mut Vec<DiagnosticStepUpdate>,
    ) -> Option<Arc<dyn StalkerPortalPort>> {
        emit(
            progress_tx,
            DiagnosticStage::EndpointValidation,
            DiagnosticStatus::Running,
            None,
            None,
        )
        .await;
        let t0 = Instant::now();

        if let Err(err) = PortalUrl::parse(
            target.draft.portal_url.as_str(),
            target.draft.allow_insecure_http,
        ) {
            push_fail_and_skip_rest(
                progress_tx,
                steps,
                DiagnosticStage::EndpointValidation,
                elapsed_ms(t0),
                err.to_string(),
            )
            .await;
            return None;
        }
        if let Err(err) = target
            .draft
            .device_profile
            .validate()
            .and_then(|()| target.draft.device_secrets.validate())
        {
            push_fail_and_skip_rest(
                progress_tx,
                steps,
                DiagnosticStage::EndpointValidation,
                elapsed_ms(t0),
                sanitize(&target.draft, &err.to_string()),
            )
            .await;
            return None;
        }

        match (self.portal_factory)(&target.draft) {
            Ok(portal) => {
                push_pass(
                    progress_tx,
                    steps,
                    DiagnosticStage::EndpointValidation,
                    elapsed_ms(t0),
                    "URL & MAC policy valid".to_owned(),
                )
                .await;
                Some(portal)
            }
            Err(err) => {
                push_fail_and_skip_rest(
                    progress_tx,
                    steps,
                    DiagnosticStage::EndpointValidation,
                    elapsed_ms(t0),
                    sanitize(&target.draft, &err.to_string()),
                )
                .await;
                None
            }
        }
    }

    async fn run_stage<F>(
        &self,
        target: &TestTarget,
        progress_tx: &mpsc::Sender<DiagnosticStepUpdate>,
        steps: &mut Vec<DiagnosticStepUpdate>,
        cancel: &CancellationToken,
        stage: DiagnosticStage,
        fut: F,
    ) -> Result<Option<()>, DomainError>
    where
        F: Future<Output = Result<String, DomainError>>,
    {
        emit(progress_tx, stage, DiagnosticStatus::Running, None, None).await;
        let t0 = Instant::now();

        let outcome = tokio::select! {
            () = cancel.cancelled() => return Err(DomainError::Cancelled),
            res = tokio::time::timeout(self.config.stage_timeout, fut) => res,
        };

        let ms = elapsed_ms(t0);
        match outcome {
            Ok(Ok(detail)) => {
                push_pass(progress_tx, steps, stage, ms, detail).await;
                Ok(Some(()))
            }
            Ok(Err(err)) => {
                let msg = sanitize(&target.draft, &format_stage_error(stage, &err));
                push_fail_and_skip_rest(progress_tx, steps, stage, ms, msg).await;
                Ok(None)
            }
            Err(_) => {
                let msg = format!(
                    "stage timed out after {}s",
                    self.config.stage_timeout.as_secs()
                );
                push_fail_and_skip_rest(progress_tx, steps, stage, ms, msg).await;
                Ok(None)
            }
        }
    }

    async fn finalize_from_steps(
        &self,
        target: &TestTarget,
        steps: Vec<DiagnosticStepUpdate>,
        started: Instant,
    ) -> ConnectionReport {
        let total_latency_ms = elapsed_ms(started);
        let failed = steps.iter().find(|s| s.status == DiagnosticStatus::Failed);
        let (overall_status, summary) = match failed {
            None => (TestStatus::Ok, format!("Connected in {total_latency_ms}ms")),
            Some(step) => (
                TestStatus::Failed,
                format!(
                    "{}: {}",
                    step.stage.label(),
                    step.detail.as_deref().unwrap_or("failed")
                ),
            ),
        };

        if let (Some(store), Some(id)) = (&self.store, target.provider_id) {
            let _ = store
                .record_test_result(
                    id,
                    overall_status,
                    total_latency_ms,
                    &summary,
                    Timestamp::now(),
                )
                .await;
        }

        ConnectionReport {
            overall_status,
            total_latency_ms,
            summary,
            steps,
        }
    }
}

fn format_stage_error(stage: DiagnosticStage, err: &DomainError) -> String {
    match (stage, err) {
        (DiagnosticStage::NetworkReachability, DomainError::PortalRedirected { status }) => {
            format!(
                "portal redirected (HTTP {status}); verify URL ends with /server/load.php, not /c/"
            )
        }
        _ => err.to_string(),
    }
}

fn sanitize(draft: &ProviderDraft, text: &str) -> String {
    let mut out = text.replace(draft.mac.expose(), "[REDACTED]");
    out = draft.device_secrets.redact(&out);
    if let Some(pass) = &draft.portal_password {
        use secrecy::ExposeSecret;
        out = out.replace(pass.expose_secret(), "[REDACTED]");
    }
    out
}

fn elapsed_ms(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

async fn emit(
    tx: &mpsc::Sender<DiagnosticStepUpdate>,
    stage: DiagnosticStage,
    status: DiagnosticStatus,
    latency_ms: Option<u64>,
    detail: Option<String>,
) {
    let _ = tx
        .send(DiagnosticStepUpdate {
            stage,
            status,
            latency_ms,
            detail,
        })
        .await;
}

async fn push_pass(
    tx: &mpsc::Sender<DiagnosticStepUpdate>,
    steps: &mut Vec<DiagnosticStepUpdate>,
    stage: DiagnosticStage,
    latency_ms: u64,
    detail: String,
) {
    let update = DiagnosticStepUpdate {
        stage,
        status: DiagnosticStatus::Passed,
        latency_ms: Some(latency_ms),
        detail: Some(detail),
    };
    let _ = tx.send(update.clone()).await;
    steps.push(update);
}

async fn push_fail_and_skip_rest(
    tx: &mpsc::Sender<DiagnosticStepUpdate>,
    steps: &mut Vec<DiagnosticStepUpdate>,
    failed_stage: DiagnosticStage,
    latency_ms: u64,
    detail: String,
) {
    let fail = DiagnosticStepUpdate {
        stage: failed_stage,
        status: DiagnosticStatus::Failed,
        latency_ms: Some(latency_ms),
        detail: Some(detail),
    };
    let _ = tx.send(fail.clone()).await;
    steps.push(fail);

    let mut past_failed = false;
    for stage in DiagnosticStage::ALL {
        if stage == failed_stage {
            past_failed = true;
            continue;
        }
        if past_failed {
            let skipped = DiagnosticStepUpdate {
                stage,
                status: DiagnosticStatus::Skipped,
                latency_ms: None,
                detail: None,
            };
            let _ = tx.send(skipped.clone()).await;
            steps.push(skipped);
        }
    }
}
