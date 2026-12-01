//! Handler invocation and the index of event, job and webhook hooks (M21).
//!
//! The dispatcher, the job scheduler and the inbound webhook route never run
//! plugin code themselves: they build a [`HandlerCall`] and give it to a
//! [`HandlerInvoker`]. Built-in plugins are served by the manager; the WASM
//! runtime (M20) plugs in through `PluginManager::with_invoker`.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;
use cron::Schedule;
use serde_json::Value;
use uuid::Uuid;

use super::filter::{pattern_matches, Filter};
use super::manifest::parse_cron;
use super::package::PluginPackage;
use super::routes::PluginRoute;
use crate::models::{
    AnnotationDecl, AuthFactorDecl, ClassificationContribution, DatasetDecl, ExportFormatDecl,
    FactsContribution, JobDecl, ReportTypeDecl, RuntimeSpec, WebhookDecl, DEFAULT_EVENT_HANDLER,
    DEFAULT_INTERCEPT_HANDLER,
};

pub const DEFAULT_HANDLER_TIMEOUT_MS: u64 = 5_000;
pub const MAX_HANDLER_TIMEOUT_MS: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandlerKind {
    Event,
    Job,
    Webhook,
    /// install, upgrade, enable, disable and uninstall hooks (M20)
    Lifecycle,
    /// pull-mode fact resolution (M25)
    Fact,
    /// report generation and export rendering (M25)
    Report,
    /// pure functions, operators and merge strategies on the classification
    /// hot path, and membership provider refreshes (M27)
    Classification,
    /// synchronous veto/alter hooks on interceptable events (M31)
    Interceptor,
    /// second factors: `begin_enroll`, `complete_enroll`, `begin_challenge`
    /// and `verify` (H-1)
    Factor,
    /// API routes called by a signed-in user, run with that user's
    /// delegated identity (H-7)
    Route,
}

impl HandlerKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            HandlerKind::Event => "event",
            HandlerKind::Job => "job",
            HandlerKind::Webhook => "webhook",
            HandlerKind::Lifecycle => "lifecycle",
            HandlerKind::Fact => "fact",
            HandlerKind::Report => "report",
            HandlerKind::Classification => "classification",
            HandlerKind::Interceptor => "interceptor",
            HandlerKind::Factor => "factor",
            HandlerKind::Route => "route",
        }
    }
}

/// The signed-in user on whose behalf a plugin route runs (H-7, OQ-21).
/// Only the host sets it, from the authenticated request; nothing a guest
/// sends can change it. Host operations such as `audit.write` record it as
/// the acting user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelegatedActor {
    pub user_id: Uuid,
    pub organization_id: Uuid,
    pub username: String,
}

#[derive(Debug, Clone)]
pub struct HandlerCall {
    pub plugin_id: String,
    pub version: String,
    pub runtime: RuntimeSpec,
    pub handler: String,
    pub kind: HandlerKind,
    pub input: Value,
    /// Set for `HandlerKind::Route` calls only; `None` everywhere else.
    pub actor: Option<DelegatedActor>,
}

#[derive(Debug, thiserror::Error)]
pub enum InvokeError {
    #[error("runtime unavailable: {0}")]
    Unavailable(String),
    #[error("handler failed: {0}")]
    Failed(String),
    #[error("handler timed out after {0} ms")]
    Timeout(u64),
}

#[async_trait]
pub trait HandlerInvoker: Send + Sync {
    async fn invoke(&self, call: HandlerCall) -> Result<Value, InvokeError>;

    /// One-off work a call needs before it runs, such as loading and
    /// compiling a WASM module, done once per plugin version and kept. It is
    /// not part of the handler's time budget. A failure here is not final:
    /// the call itself fails the same way and is counted by the governor.
    async fn prepare(&self, _call: &HandlerCall) -> Result<(), InvokeError> {
        Ok(())
    }
}

/// Runs the call under the plugin's timeout (capped by the host ceiling),
/// after [`HandlerInvoker::prepare`], which the timeout does not cover.
pub async fn invoke_with_timeout(
    invoker: &dyn HandlerInvoker,
    call: HandlerCall,
    timeout_ms: u64,
) -> Result<Value, InvokeError> {
    let _ = invoker.prepare(&call).await;
    let ms = timeout_ms.clamp(1, MAX_HANDLER_TIMEOUT_MS);
    match tokio::time::timeout(Duration::from_millis(ms), invoker.invoke(call)).await {
        Ok(r) => r,
        Err(_) => Err(InvokeError::Timeout(ms)),
    }
}

#[derive(Debug, Clone)]
pub struct Subscription {
    pub pattern: String,
    pub priority: i32,
    pub filter: Option<Filter>,
    pub handler: String,
}

/// One interceptor of an enabled plugin (M31).
#[derive(Debug, Clone)]
pub struct Interceptor {
    pub event_type: String,
    pub priority: i32,
    pub filter: Option<Filter>,
    /// The filter as written, for the administrator's listing.
    pub filter_src: Option<String>,
    pub handler: String,
}

#[derive(Debug, Clone)]
pub struct PluginJob {
    pub decl: JobDecl,
    /// Parsed `cron` of the manifest (the fallback of `cron_setting`)
    pub schedule: Option<Schedule>,
}

/// What one enabled plugin declared, parsed once when the plugin is loaded.
#[derive(Debug, Clone)]
pub struct PluginHooks {
    pub plugin_id: String,
    pub version: String,
    pub runtime: RuntimeSpec,
    pub subscriptions: Vec<Subscription>,
    pub publish: Vec<String>,
    /// Interceptors on interceptable events, at most one per event (M31).
    pub interceptors: Vec<Interceptor>,
    pub jobs: Vec<PluginJob>,
    pub webhooks: Vec<WebhookDecl>,
    /// Facts the plugin provides (M25).
    pub facts: Option<FactsContribution>,
    /// Report types, export formats, annotation keys and datasets (M25).
    pub report_types: Vec<ReportTypeDecl>,
    pub export_formats: Vec<ExportFormatDecl>,
    pub report_annotations: Vec<AnnotationDecl>,
    pub datasets: Vec<DatasetDecl>,
    /// Classification functions, operators, providers, templates and merge
    /// strategies (M27).
    pub classification: Option<ClassificationContribution>,
    /// Second factors (H-1); served under `<plugin-id>:<factor-id>`.
    pub auth_factors: Vec<AuthFactorDecl>,
    /// API routes (H-7), parsed; served under `/api/v1/plugins/<plugin-id>`.
    pub routes: Vec<PluginRoute>,
}

impl PluginHooks {
    /// Parses the declarations of a verified package. Manifest validation
    /// already rejected malformed ones, so failures here skip the entry.
    pub fn from_package(pkg: &PluginPackage) -> Self {
        let m = &pkg.manifest;
        let events = m.events_decl().unwrap_or_default();
        let subscriptions = events
            .subscribe
            .iter()
            .map(|s| Subscription {
                pattern: s.event_type.clone(),
                priority: s.priority,
                filter: s.filter.as_deref().and_then(|f| Filter::parse(f).ok()),
                handler: s
                    .handler
                    .clone()
                    .unwrap_or_else(|| DEFAULT_EVENT_HANDLER.to_string()),
            })
            .collect();
        let interceptors = events
            .intercept
            .iter()
            .filter(|i| super::interceptors::find(&i.event_type).is_some())
            .map(|i| Interceptor {
                event_type: i.event_type.clone(),
                priority: i.priority,
                filter: i.filter.as_deref().and_then(|f| Filter::parse(f).ok()),
                filter_src: i.filter.clone(),
                handler: i
                    .handler
                    .clone()
                    .unwrap_or_else(|| DEFAULT_INTERCEPT_HANDLER.to_string()),
            })
            .collect();
        let jobs = m
            .job_decls()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|decl| {
                let schedule = if decl.cron.is_empty() {
                    None
                } else {
                    Some(parse_cron(&decl.cron).ok()?)
                };
                (schedule.is_some() || decl.cron_setting.is_some())
                    .then_some(PluginJob { decl, schedule })
            })
            .collect();
        Self {
            plugin_id: m.id.clone(),
            version: m.version.clone(),
            runtime: m.runtime.clone(),
            subscriptions,
            publish: events.publish,
            interceptors,
            jobs,
            webhooks: m.webhook_decls().unwrap_or_default(),
            facts: m.contributes.facts.clone(),
            report_types: m.contributes.report_types.clone(),
            export_formats: m.contributes.export_formats.clone(),
            report_annotations: m.contributes.report_annotations.clone(),
            datasets: m.contributes.datasets.clone(),
            classification: m.contributes.classification.clone(),
            auth_factors: m.contributes.auth_factors.clone(),
            routes: m
                .contributes
                .api_routes
                .iter()
                .filter_map(|d| PluginRoute::from_decl(d).ok())
                .collect(),
        }
    }

    pub fn timeout_ms(&self) -> u64 {
        self.runtime
            .limits
            .as_ref()
            .and_then(|l| l.timeout_ms)
            .unwrap_or(DEFAULT_HANDLER_TIMEOUT_MS)
    }

    pub fn call(&self, kind: HandlerKind, handler: &str, input: Value) -> HandlerCall {
        HandlerCall {
            plugin_id: self.plugin_id.clone(),
            version: self.version.clone(),
            runtime: self.runtime.clone(),
            handler: handler.to_string(),
            kind,
            input,
            actor: None,
        }
    }

    /// The matching subscription with the lowest priority number, if any.
    pub fn subscription_for(&self, event_type: &str, payload: &Value) -> Option<&Subscription> {
        self.subscriptions
            .iter()
            .filter(|s| pattern_matches(&s.pattern, event_type))
            .filter(|s| s.filter.as_ref().is_none_or(|f| f.matches(payload)))
            .min_by_key(|s| s.priority)
    }
}

/// Hooks of every enabled plugin, rebuilt on each reload.
#[derive(Debug, Clone, Default)]
pub struct HookIndex {
    plugins: BTreeMap<String, PluginHooks>,
}

impl HookIndex {
    pub fn add(&mut self, h: PluginHooks) {
        self.plugins.insert(h.plugin_id.clone(), h);
    }

    pub fn get(&self, plugin_id: &str) -> Option<&PluginHooks> {
        self.plugins.get(plugin_id)
    }

    pub fn plugins(&self) -> impl Iterator<Item = &PluginHooks> {
        self.plugins.values()
    }

    /// Every interceptor of `event_type` in run order: ascending priority,
    /// then plugin id. The caller applies the per-event maximum.
    pub fn interceptors_for(&self, event_type: &str) -> Vec<(&PluginHooks, &Interceptor)> {
        let mut out: Vec<(&PluginHooks, &Interceptor)> = self
            .plugins
            .values()
            .flat_map(|p| {
                p.interceptors
                    .iter()
                    .filter(|i| i.event_type == event_type)
                    .map(move |i| (p, i))
            })
            .collect();
        out.sort_by(|a, b| (a.1.priority, &a.0.plugin_id).cmp(&(b.1.priority, &b.0.plugin_id)));
        out
    }
}
