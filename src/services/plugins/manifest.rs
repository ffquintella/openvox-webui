//! Parsing and validation of `plugin.yaml` (T68).
//!
//! Validation is strict and fails closed: any problem is a reason to refuse
//! the package. Every problem found is reported, not just the first.

use std::collections::BTreeSet;
use std::net::IpAddr;

use serde_json::Value;

use crate::models::{
    Capability, CapabilityDecl, CapabilityInfo, MenuEntry, PluginManifest, RenderKind, RiskLevel,
    RuntimeKind, PLUGIN_API_MIN_VERSION, PLUGIN_API_VERSION,
};

pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;

pub const MENU_SECTIONS: &[&str] = &["main", "admin", "user-menu"];

/// Icons a plugin menu item may use (lucide-react names; the frontend keeps
/// the matching allowlist).
pub const ALLOWED_ICONS: &[&str] = &[
    "KeyRound",
    "Puzzle",
    "Boxes",
    "Database",
    "FileText",
    "Globe",
    "Link",
    "Shield",
    "Server",
    "Settings",
    "BarChart3",
    "Bell",
    "Cloud",
    "Cpu",
    "Activity",
    "Plug",
];

/// Core menu items plugins may hide or rename. `core:settings` and
/// `core:plugins` are deliberately absent (lock-out protection).
pub const PROTECTED_MENU_TARGETS: &[&str] = &["core:settings", "core:plugins"];

/// Parses and validates a manifest. `files` is the set of package paths.
pub fn parse_and_validate(
    yaml: &[u8],
    files: &BTreeSet<String>,
) -> Result<PluginManifest, Vec<String>> {
    if yaml.len() > MAX_MANIFEST_BYTES {
        return Err(vec!["plugin.yaml is too large".to_string()]);
    }
    let manifest: PluginManifest = serde_norway::from_slice(yaml)
        .map_err(|e| vec![format!("plugin.yaml is not a valid manifest: {}", e)])?;
    let problems = validate(&manifest, files);
    if problems.is_empty() {
        Ok(manifest)
    } else {
        Err(problems)
    }
}

pub fn validate(m: &PluginManifest, files: &BTreeSet<String>) -> Vec<String> {
    let mut p: Vec<String> = Vec::new();

    if !valid_plugin_id(&m.id) {
        p.push(format!(
            "id '{}' is invalid: use 2 to 64 characters of a-z, 0-9 and '-', starting with a letter",
            m.id
        ));
    }
    if m.api_version < PLUGIN_API_MIN_VERSION || m.api_version > PLUGIN_API_VERSION {
        p.push(format!(
            "api_version {} is not supported (this host supports {} to {})",
            m.api_version, PLUGIN_API_MIN_VERSION, PLUGIN_API_VERSION
        ));
    }
    check_text(&mut p, "name", &m.name, 80);
    check_text(&mut p, "publisher", &m.publisher, 80);
    if let Some(l) = &m.license {
        check_text(&mut p, "license", l, 64);
    }
    if semver::Version::parse(&m.version).is_err() {
        p.push(format!("version '{}' is not valid semver", m.version));
    }
    if let Some(min) = &m.min_webui_version {
        if semver::Version::parse(min).is_err() {
            p.push(format!("min_webui_version '{}' is not valid semver", min));
        }
    }

    validate_runtime(&mut p, m, files);

    // Capabilities
    let mut names = BTreeSet::new();
    for decl in &m.capabilities {
        match normalize_capability(decl) {
            Ok(cap) => {
                if let Err(e) = validate_capability(&cap) {
                    p.push(e);
                }
                if !names.insert(cap.name.clone()) {
                    p.push(format!("capability '{}' is declared twice", cap.name));
                }
            }
            Err(e) => p.push(e),
        }
    }

    validate_contributions(&mut p, m, files, &names);
    validate_hooks(&mut p, m, &names);
    validate_facts(&mut p, m, &names);
    validate_reports(&mut p, m, &names);
    validate_classification(&mut p, m, &names);
    validate_auth_factors(&mut p, m);
    validate_api_routes(&mut p, m);

    if let Some(mig) = &m.migrations {
        if !safe_package_path(&mig.dir) {
            p.push(format!("migrations.dir '{}' is not a safe path", mig.dir));
        }
        if !names.contains("db:own") {
            p.push("migrations need the capability db:own".to_string());
        }
    }
    p
}

fn validate_runtime(p: &mut Vec<String>, m: &PluginManifest, files: &BTreeSet<String>) {
    let r = &m.runtime;
    match r.kind {
        RuntimeKind::Wasm => match &r.entry {
            Some(e) if safe_package_path(e) && e.ends_with(".wasm") => {
                if !files.contains(e) {
                    p.push(format!("runtime.entry '{}' is not in the package", e));
                }
            }
            _ => p.push("runtime.entry must be a .wasm file inside the package".to_string()),
        },
        RuntimeKind::Builtin => match &r.entry {
            Some(e) if valid_plugin_id(e) => {}
            _ => p.push("runtime.entry must name a built-in plugin".to_string()),
        },
        RuntimeKind::Remote => match &r.endpoint {
            Some(u) if u.starts_with("https://") && u.len() > 8 && u.len() <= 512 => {}
            _ => p.push("runtime.endpoint must be an https:// URL".to_string()),
        },
    }
    if let Some(l) = &r.limits {
        if l.memory_mb.is_some_and(|v| v == 0 || v > 1024) {
            p.push("runtime.limits.memory_mb must be between 1 and 1024".to_string());
        }
        if l.timeout_ms.is_some_and(|v| v == 0 || v > 60_000) {
            p.push("runtime.limits.timeout_ms must be between 1 and 60000".to_string());
        }
        if l.invocations_per_minute.is_some_and(|v| v == 0) {
            p.push("runtime.limits.invocations_per_minute must be positive".to_string());
        }
        if l.fuel_per_call.is_some_and(|v| v == 0) {
            p.push("runtime.limits.fuel_per_call must be positive".to_string());
        }
    }
}

fn validate_contributions(
    p: &mut Vec<String>,
    m: &PluginManifest,
    files: &BTreeSet<String>,
    caps: &BTreeSet<String>,
) {
    let page_prefix = format!("/p/{}/", m.id);
    let mut ids = BTreeSet::new();

    for s in &m.contributes.slots {
        match super::slots::find(&s.slot) {
            None => p.push(format!("unknown slot '{}'", s.slot)),
            Some(spec) => {
                if spec.declarative_only && s.render != RenderKind::Declarative {
                    p.push(format!(
                        "contribution '{}': the slot {} only accepts render: declarative",
                        s.id, s.slot
                    ));
                }
                if spec.requires_permission && s.requires.is_none() {
                    p.push(format!(
                        "contribution '{}': the slot {} needs a requires permission",
                        s.id, s.slot
                    ));
                }
            }
        }
        if !valid_local_id(&s.id) {
            p.push(format!("slot contribution id '{}' is invalid", s.id));
        }
        if !ids.insert(s.id.clone()) {
            p.push(format!("contribution id '{}' is used twice", s.id));
        }
        if !caps.contains(&format!("ui:slot:{}", s.slot)) {
            p.push(format!(
                "contribution '{}' needs the capability ui:slot:{}",
                s.id, s.slot
            ));
        }
        if let Some(t) = &s.title {
            check_text(p, "slot title", t, 80);
        }
        match s.render {
            RenderKind::Declarative => match &s.spec {
                Some(f) if safe_package_path(f) && f.ends_with(".json") => {
                    if !files.contains(f) {
                        p.push(format!("spec '{}' is not in the package", f));
                    }
                }
                _ => p.push(format!(
                    "contribution '{}' needs a .json spec inside the package",
                    s.id
                )),
            },
            RenderKind::Iframe => match &s.src {
                Some(f) if safe_package_path(f) && files.contains(f) => {}
                _ => p.push(format!(
                    "contribution '{}' needs an existing src inside the package",
                    s.id
                )),
            },
            RenderKind::Module => validate_module(p, m, s, files),
        }
        if s.render != RenderKind::Module && (s.integrity.is_some() || s.expose.is_some()) {
            p.push(format!(
                "contribution '{}': integrity and expose are only valid for render: module",
                s.id
            ));
        }
        if s.slot == "page" {
            match &s.path {
                Some(path) if path.starts_with(&page_prefix) && safe_url_path(path) => {}
                _ => p.push(format!(
                    "page '{}' needs a path under {}",
                    s.id, page_prefix
                )),
            }
        } else if s.path.is_some() {
            p.push(format!(
                "contribution '{}': path is only valid for page",
                s.id
            ));
        }
        check_requires(p, &m.id, s.requires.as_ref());
    }

    for entry in &m.contributes.menus {
        match entry {
            MenuEntry::Item(i) => {
                if !valid_local_id(&i.id) {
                    p.push(format!("menu id '{}' is invalid", i.id));
                }
                if !ids.insert(format!("menu:{}", i.id)) {
                    p.push(format!("menu id '{}' is used twice", i.id));
                }
                if !MENU_SECTIONS.contains(&i.section.as_str()) {
                    p.push(format!("menu '{}': unknown section '{}'", i.id, i.section));
                } else if !caps.contains(&format!("ui:slot:nav.{}", i.section)) {
                    p.push(format!(
                        "menu '{}' needs the capability ui:slot:nav.{}",
                        i.id, i.section
                    ));
                }
                check_text(p, "menu label", &i.label, 40);
                if let Some(icon) = &i.icon {
                    if !ALLOWED_ICONS.contains(&icon.as_str()) {
                        p.push(format!("menu '{}': icon '{}' is not allowed", i.id, icon));
                    }
                }
                if !i.href.starts_with(&page_prefix) || !safe_url_path(&i.href) {
                    p.push(format!(
                        "menu '{}': href must be under {}",
                        i.id, page_prefix
                    ));
                }
                check_requires(p, &m.id, i.requires.as_ref());
            }
            MenuEntry::Op(o) => {
                if !o.target.starts_with("core:") || !safe_url_path(&o.target) {
                    p.push(format!("menu op target '{}' must be a core:<id>", o.target));
                }
                if PROTECTED_MENU_TARGETS.contains(&o.target.as_str()) {
                    p.push(format!("menu item '{}' cannot be changed", o.target));
                }
                match o.op.as_str() {
                    "hide" => {}
                    "rename" => match &o.label {
                        Some(l) => check_text(p, "menu op label", l, 40),
                        None => p.push("menu op 'rename' needs a label".to_string()),
                    },
                    other => p.push(format!("menu op '{}' is not supported", other)),
                }
                if !caps.contains("ui:slot:nav.main") && !caps.contains("ui:slot:nav.admin") {
                    p.push(
                        "changing core menu items needs ui:slot:nav.main or ui:slot:nav.admin"
                            .to_string(),
                    );
                }
            }
        }
    }
}

/// A trusted `module` contribution (M31): one ES module file of the package
/// with its SRI. Whether it is ever served is decided by the configuration
/// and an administrator, not by the manifest.
fn validate_module(
    p: &mut Vec<String>,
    m: &PluginManifest,
    s: &crate::models::SlotContribution,
    files: &BTreeSet<String>,
) {
    use super::modules;
    match &s.src {
        Some(f) if safe_package_path(f) && modules::is_module_file(f) && files.contains(f) => {}
        _ => p.push(format!(
            "contribution '{}' needs a .js or .mjs module entry (src) inside the package",
            s.id
        )),
    }
    match s.integrity.as_deref().map(modules::parse_sri) {
        Some(Ok(_)) => {}
        Some(Err(e)) => p.push(format!("contribution '{}': {}", s.id, e)),
        None => p.push(format!(
            "contribution '{}' needs an integrity (sha384-<base64> or sha512-<base64>)",
            s.id
        )),
    }
    if let Some(e) = &s.expose {
        if !modules::valid_expose(e) {
            p.push(format!(
                "contribution '{}': expose '{}' must look like ./Name",
                s.id, e
            ));
        }
    }
    if modules::is_auth_plugin(m) {
        p.push(format!(
            "contribution '{}': authentication and user-provider plugins cannot contribute trusted modules",
            s.id
        ));
    }
}

/// Factor kinds the host client knows how to run (`recovery` is the host's).
pub const FACTOR_KINDS: &[&str] = &["otp", "webauthn", "push"];
/// Multi-factor methods a plugin factor may add to a session; each reaches
/// level 2 (OQ-5 adds `swk`, a software-secured key such as a synced
/// passkey). `rcv` (recovery codes) and `mfa` (asserted by an identity
/// provider) are the host's, and primary methods (`pwd`, `fed`) never come
/// from a factor.
pub const FACTOR_AMR: &[&str] = &["otp", "hwk", "swk"];
/// RFC 8176 values a factor may report next to a method (how the user was
/// verified). They never raise the level on their own.
pub const FACTOR_AMR_QUALIFIERS: &[&str] = &["pin", "user", "fpt", "face", "iris", "retina", "vbm"];
pub const MAX_FACTOR_AMR: usize = 4;
pub const MAX_AUTH_FACTORS: usize = 4;

/// Local id of a plugin factor: `[a-z][a-z0-9-]`, at most 32 characters,
/// so the qualified id `<plugin-id>:<factor-id>` has exactly one `:`.
pub fn valid_factor_id(id: &str) -> bool {
    let b = id.as_bytes();
    (1..=32).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && !id.ends_with('-')
}

fn valid_factor_field(f: &str) -> bool {
    let b = f.as_bytes();
    (1..=32).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// `amr` (OQ-5): at most `MAX_FACTOR_AMR` distinct allowed values, at least
/// one of them a multi-factor method.
fn validate_factor_amr(p: &mut Vec<String>, id: &str, values: &[String]) {
    if values.len() > MAX_FACTOR_AMR {
        p.push(format!(
            "factor '{id}': at most {MAX_FACTOR_AMR} amr values are allowed"
        ));
    }
    let mut seen = BTreeSet::new();
    for v in values {
        if !FACTOR_AMR.contains(&v.as_str()) && !FACTOR_AMR_QUALIFIERS.contains(&v.as_str()) {
            p.push(format!(
                "factor '{id}': amr '{v}' is not allowed (use {} or the qualifiers {})",
                FACTOR_AMR.join(", "),
                FACTOR_AMR_QUALIFIERS.join(", ")
            ));
        } else if !seen.insert(v.as_str()) {
            p.push(format!("factor '{id}': amr '{v}' is listed twice"));
        }
    }
    if !values.iter().any(|v| FACTOR_AMR.contains(&v.as_str())) {
        p.push(format!(
            "factor '{id}': amr needs one of {}",
            FACTOR_AMR.join(", ")
        ));
    }
}

/// `contributes.auth_factors` (H-1): the critical `auth:factor` capability,
/// declared and not optional, a runtime the host can invoke, and descriptors
/// the login screen can render safely.
fn validate_auth_factors(p: &mut Vec<String>, m: &PluginManifest) {
    let factors = &m.contributes.auth_factors;
    if factors.is_empty() {
        return;
    }
    match capabilities(m).iter().find(|c| c.name == "auth:factor") {
        None => p.push("auth_factors need the capability auth:factor".to_string()),
        Some(c) if c.optional => p.push(
            "auth:factor cannot be optional for a plugin that contributes auth_factors".to_string(),
        ),
        Some(_) => {}
    }
    if !matches!(m.runtime.kind, RuntimeKind::Wasm | RuntimeKind::Builtin) {
        p.push("auth_factors need the wasm or builtin runtime".to_string());
    }
    if factors.len() > MAX_AUTH_FACTORS {
        p.push(format!(
            "more than {} auth_factors declared",
            MAX_AUTH_FACTORS
        ));
    }
    let mut seen = BTreeSet::new();
    for f in factors {
        if !valid_factor_id(&f.id) {
            p.push(format!(
                "factor id '{}' is invalid: use 1 to 32 characters of a-z, 0-9 and '-', starting with a letter",
                f.id
            ));
        } else if !seen.insert(f.id.clone()) {
            p.push(format!("factor id '{}' is used twice", f.id));
        }
        if !FACTOR_KINDS.contains(&f.kind.as_str()) {
            p.push(format!(
                "factor '{}': kind '{}' is not supported (use {})",
                f.id,
                f.kind,
                FACTOR_KINDS.join(", ")
            ));
        }
        validate_factor_amr(p, &f.id, &f.amr.values());
        if !matches!(f.enrollment.as_str(), "host-managed" | "external") {
            p.push(format!(
                "factor '{}': enrollment must be host-managed or external",
                f.id
            ));
        }
        check_text(p, "factor label", &f.label, 64);
        if f.fields.len() > 8 {
            p.push(format!("factor '{}': more than 8 fields", f.id));
        }
        let mut names = BTreeSet::new();
        for field in &f.fields {
            if !valid_factor_field(field) || !names.insert(field.clone()) {
                p.push(format!(
                    "factor '{}': field '{}' is invalid or repeated",
                    f.id, field
                ));
            }
        }
    }
}

/// `contributes.api_routes` (H-7): `api:routes` declared and not optional, a
/// runtime the host invokes, a plugin id beside no core route, and routes
/// that parse, are unique per method and shape and name a permission that
/// exists (deny by default).
fn validate_api_routes(p: &mut Vec<String>, m: &PluginManifest) {
    use super::routes::{PluginRoute, MAX_API_ROUTES, RESERVED_PLUGIN_IDS, ROUTES_CAPABILITY};
    let routes = &m.contributes.api_routes;
    if routes.is_empty() {
        return;
    }
    match capabilities(m).iter().find(|c| c.name == ROUTES_CAPABILITY) {
        None => p.push("api_routes need the capability api:routes".to_string()),
        Some(c) if c.optional => p.push(
            "api:routes cannot be optional for a plugin that contributes api_routes".to_string(),
        ),
        Some(_) => {}
    }
    if !matches!(m.runtime.kind, RuntimeKind::Wasm | RuntimeKind::Builtin) {
        p.push("api_routes need the wasm or builtin runtime".to_string());
    }
    if RESERVED_PLUGIN_IDS.contains(&m.id.as_str()) {
        p.push(format!(
            "plugin id '{}' cannot serve api_routes: /api/v1/plugins/{}/ is a core route",
            m.id, m.id
        ));
    }
    if routes.len() > MAX_API_ROUTES {
        p.push(format!("more than {} api_routes declared", MAX_API_ROUTES));
    }
    let mut shapes = BTreeSet::new();
    for d in routes {
        match PluginRoute::from_decl(d) {
            Ok(r) => {
                if !shapes.insert((r.method.clone(), r.shape())) {
                    p.push(format!(
                        "route {} {} is declared twice (parameter names aside)",
                        r.method, r.path
                    ));
                }
            }
            Err(e) => p.push(e),
        }
        check_requires(p, &m.id, d.requires.as_ref());
        if let Some(r) = &d.requires {
            let own = r.resource.starts_with(&format!("plugin.{}.", m.id));
            let core = crate::models::Resource::from_name(&r.resource).is_some()
                && crate::models::Action::from_name(&r.action).is_some();
            if !own && !core && !r.resource.starts_with("plugin") {
                p.push(format!(
                    "route {} {}: requires '{}:{}' is not a core permission",
                    d.method, d.path, r.resource, r.action
                ));
            }
        }
    }
}

/// Converts a five-field cron expression to the seven-field form of the
/// `cron` crate (seconds fixed at 0, any year).
pub fn parse_cron(expr: &str) -> Result<cron::Schedule, String> {
    let fields = expr.split_whitespace().count();
    if fields != 5 {
        return Err(format!("cron '{}' must have 5 fields", expr));
    }
    format!("0 {}", expr)
        .parse::<cron::Schedule>()
        .map_err(|e| format!("cron '{}' is invalid: {}", expr, e))
}

fn validate_hooks(p: &mut Vec<String>, m: &PluginManifest, caps: &BTreeSet<String>) {
    use super::filter::{pattern_matches, valid_event_pattern, valid_event_type, Filter};

    match m.events_decl() {
        Err(e) => p.push(e),
        Ok(ev) => {
            if !ev.subscribe.is_empty() && !caps.contains("events:subscribe") {
                p.push("events.subscribe needs the capability events:subscribe".to_string());
            }
            if ev.subscribe.len() > 64 {
                p.push("events.subscribe has more than 64 entries".to_string());
            }
            for s in &ev.subscribe {
                if !valid_event_pattern(&s.event_type) {
                    p.push(format!("event pattern '{}' is invalid", s.event_type));
                }
                if let Some(f) = &s.filter {
                    if let Err(e) = Filter::parse(f) {
                        p.push(format!("filter of '{}': {}", s.event_type, e));
                    }
                }
                if let Some(h) = &s.handler {
                    if !valid_local_id(h) {
                        p.push(format!("event handler '{}' is invalid", h));
                    }
                }
            }
            let own = format!("{}.", m.id);
            for name in &ev.publish {
                if !valid_event_type(name) || !name.starts_with(&own) {
                    p.push(format!(
                        "published event '{}' must be a valid type under '{}*'",
                        name, own
                    ));
                    continue;
                }
                let covered = caps.iter().any(|c| {
                    c.strip_prefix("events:publish:")
                        .is_some_and(|pat| pattern_matches(pat, name))
                });
                if !covered {
                    p.push(format!(
                        "published event '{}' needs a matching events:publish:<pattern> capability",
                        name
                    ));
                }
            }
            validate_interceptors(p, &ev.intercept, caps);
        }
    }

    let mut seen = BTreeSet::new();
    match m.job_decls() {
        Err(e) => p.push(e),
        Ok(jobs) => {
            if jobs.len() > 32 {
                p.push("more than 32 jobs declared".to_string());
            }
            for j in &jobs {
                if !valid_local_id(&j.id) || !seen.insert(j.id.clone()) {
                    p.push(format!("job id '{}' is invalid or repeated", j.id));
                }
                if j.cron.is_empty() && j.cron_setting.is_none() {
                    p.push(format!("job '{}' needs cron or cron_setting", j.id));
                }
                if !j.cron.is_empty() {
                    if let Err(e) = parse_cron(&j.cron) {
                        p.push(e);
                    }
                }
                if let Some(k) = &j.cron_setting {
                    let ok = !k.is_empty()
                        && k.len() <= 128
                        && k.split('.').all(|seg| {
                            !seg.is_empty()
                                && seg
                                    .bytes()
                                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                        });
                    if !ok {
                        p.push(format!("job '{}': cron_setting '{}' is invalid", j.id, k));
                    }
                }
                if !valid_local_id(&j.handler) {
                    p.push(format!("job handler '{}' is invalid", j.handler));
                }
            }
        }
    }

    let mut seen = BTreeSet::new();
    match m.webhook_decls() {
        Err(e) => p.push(e),
        Ok(hooks) => {
            if hooks.len() > 16 {
                p.push("more than 16 webhooks declared".to_string());
            }
            for h in &hooks {
                if !valid_local_id(&h.id) || !seen.insert(h.id.clone()) {
                    p.push(format!("webhook id '{}' is invalid or repeated", h.id));
                }
                if h.auth != "hmac-sha256" {
                    p.push(format!(
                        "webhook '{}': auth must be hmac-sha256 (unsigned webhooks are not allowed)",
                        h.id
                    ));
                }
                if !valid_local_id(&h.handler) {
                    p.push(format!("webhook handler '{}' is invalid", h.handler));
                }
            }
        }
    }
}

/// `events.intercept` (M31): only events of the host's interceptable catalog,
/// each covered by its own `events:intercept:<event>` capability, at most one
/// interceptor per event. Fail mode, timeout and what may be changed are the
/// event's, so the declaration has no field for them.
fn validate_interceptors(
    p: &mut Vec<String>,
    decls: &[crate::models::InterceptDecl],
    caps: &BTreeSet<String>,
) {
    use super::filter::Filter;
    use super::interceptors::{self, CAPABILITY_PREFIX};

    let mut seen = BTreeSet::new();
    for d in decls {
        let Some(event) = interceptors::find(&d.event_type) else {
            p.push(format!(
                "'{}' is not an interceptable event (interceptable: {})",
                d.event_type,
                interceptors::catalog()
                    .iter()
                    .map(|e| e.event_type)
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            continue;
        };
        if !seen.insert(event.event_type) {
            p.push(format!(
                "event '{}' is intercepted more than once",
                event.event_type
            ));
        }
        let cap = format!("{CAPABILITY_PREFIX}{}", event.event_type);
        if !caps.contains(&cap) {
            p.push(format!(
                "the interceptor of '{}' needs the capability {}",
                event.event_type, cap
            ));
        }
        if let Some(f) = &d.filter {
            if let Err(e) = Filter::parse(f) {
                p.push(format!(
                    "filter of the interceptor '{}': {}",
                    d.event_type, e
                ));
            }
        }
        if let Some(h) = &d.handler {
            if !valid_local_id(h) {
                p.push(format!("interceptor handler '{}' is invalid", h));
            }
        }
    }
}

/// Top-level names a fact namespace may not take: they are injected by the
/// host or are core Puppet/Facter names.
pub const RESERVED_FACT_NAMESPACES: &[&str] = &[
    "certname",
    "clientcert",
    "catalog_environment",
    "environment",
    "trusted",
    "server_facts",
    "facts",
    "facterversion",
    "puppetversion",
    "openvox",
];

/// Lowercase identifier: a letter, then letters, digits and `_`.
pub fn valid_fact_identifier(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=64).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// `contributes.facts` (M25): mandatory namespace, typed items, `secret`
/// refused, export needs `facts:export:external`, pull needs a handler.
fn validate_facts(p: &mut Vec<String>, m: &PluginManifest, caps: &BTreeSet<String>) {
    use crate::models::{FactMode, PluginFactType, MAX_PLUGIN_FACTS_PER_NODE};
    let Some(f) = &m.contributes.facts else {
        if caps.contains("facts:export:external") {
            p.push("facts:export:external needs contributes.facts".to_string());
        }
        return;
    };
    if !caps.contains("facts:provide") {
        p.push("contributes.facts needs the capability facts:provide".to_string());
    }
    if !valid_fact_identifier(&f.namespace) || f.namespace.len() < 2 {
        p.push(format!(
            "facts.namespace '{}' is invalid: use 2 to 64 characters of a-z, 0-9 and '_', starting with a letter",
            f.namespace
        ));
    } else if RESERVED_FACT_NAMESPACES.contains(&f.namespace.as_str()) {
        p.push(format!("facts.namespace '{}' is reserved", f.namespace));
    }
    if f.items.is_empty() {
        p.push("facts.items must declare at least one fact".to_string());
    }
    if f.items.len() > MAX_PLUGIN_FACTS_PER_NODE {
        p.push(format!(
            "facts.items declares more than {} facts",
            MAX_PLUGIN_FACTS_PER_NODE
        ));
    }
    if f.ttl_s.is_some_and(|v| v == 0) {
        p.push("facts.ttl_s must be positive".to_string());
    }
    if let Some(ms) = f.max_stale_s {
        if ms == 0 {
            p.push("facts.max_stale_s must be positive".to_string());
        } else if f.ttl_s.is_some_and(|t| t > ms) {
            p.push("facts.max_stale_s must not be shorter than facts.ttl_s".to_string());
        }
    }
    match (f.mode, &f.handler) {
        (FactMode::Pull, Some(h)) if valid_local_id(h) => {}
        (FactMode::Pull, _) => p.push("facts in pull mode need a valid handler".to_string()),
        (FactMode::Push, Some(_)) => p.push("facts.handler is only valid in pull mode".to_string()),
        (FactMode::Push, None) => {}
    }
    let mut seen = BTreeSet::new();
    for item in &f.items {
        if !valid_fact_identifier(&item.name) {
            p.push(format!(
                "fact name '{}' is invalid: use a-z, 0-9 and '_', starting with a letter",
                item.name
            ));
        }
        if !seen.insert(item.name.clone()) {
            p.push(format!("fact '{}' is declared twice", item.name));
        }
        if let Some(d) = &item.description {
            check_text(p, "fact description", d, 200);
        }
        if item.ttl_s.is_some_and(|v| v == 0) {
            p.push(format!("fact '{}': ttl_s must be positive", item.name));
        }
        match item.sensitivity.as_str() {
            "none" | "pii" => {}
            "secret" => p.push(format!(
                "fact '{}': sensitivity 'secret' is not allowed (facts are visible to catalogs and to many users)",
                item.name
            )),
            other => p.push(format!(
                "fact '{}': sensitivity '{}' must be none or pii",
                item.name, other
            )),
        }
        if let Some(values) = &item.enum_values {
            let scalar = matches!(
                item.fact_type,
                PluginFactType::String | PluginFactType::Integer | PluginFactType::Float
            );
            if !scalar {
                p.push(format!(
                    "fact '{}': enum is only valid for string, integer and float",
                    item.name
                ));
            } else if values.is_empty() || values.len() > 100 {
                p.push(format!(
                    "fact '{}': enum must list 1 to 100 values",
                    item.name
                ));
            } else if values.iter().any(|v| !item.fact_type.matches(v)) {
                p.push(format!(
                    "fact '{}': every enum value must be a {}",
                    item.name,
                    item.fact_type.as_str()
                ));
            }
        }
        if item.exportable && !caps.contains("facts:export:external") {
            p.push(format!(
                "fact '{}' is exportable and needs the capability facts:export:external",
                item.name
            ));
        }
        check_requires(p, &m.id, item.requires.as_ref());
    }
}

const SCHEMA_TYPES: &[&str] = &["string", "integer", "number", "boolean", "array"];
const SCALAR_TYPES: &[&str] = &["string", "integer", "float", "bool"];

/// The JSON Schema subset the host renders as a form: an object whose
/// properties are strings, integers, numbers, booleans or arrays.
fn check_params_schema(p: &mut Vec<String>, id: &str, schema: &Value) {
    let ok_type = schema.get("type").and_then(Value::as_str) == Some("object");
    let props = schema.get("properties").and_then(Value::as_object);
    match (ok_type, props) {
        (true, Some(props)) if props.len() <= 50 => {
            for (name, prop) in props {
                if !valid_fact_identifier(name) {
                    p.push(format!(
                        "report type '{}': parameter '{}' is invalid",
                        id, name
                    ));
                }
                let t = prop.get("type").and_then(Value::as_str).unwrap_or("");
                if !SCHEMA_TYPES.contains(&t) {
                    p.push(format!(
                        "report type '{}': parameter '{}' must have a type among {}",
                        id,
                        name,
                        SCHEMA_TYPES.join(", ")
                    ));
                }
            }
            if let Some(req) = schema.get("required") {
                let names_ok = req.as_array().is_some_and(|a| {
                    a.iter()
                        .all(|r| r.as_str().is_some_and(|r| props.contains_key(r)))
                });
                if !names_ok {
                    p.push(format!(
                        "report type '{}': required must list declared parameters",
                        id
                    ));
                }
            }
        }
        _ => p.push(format!(
            "report type '{}': params_schema must be an object schema with at most 50 properties",
            id
        )),
    }
}

/// Ids of functions, operators, providers, templates and strategies:
/// lower case, digits, `_` and `-`, starting with a letter (they appear inside
/// `plugin:<plugin-id>:<id>`, so no `:`).
pub fn valid_classification_id(id: &str) -> bool {
    let b = id.as_bytes();
    (1..=64).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(*c, b'_' | b'-'))
}

/// `contributes.classification` (M27): pure functions and operators, membership
/// providers, group templates and merge strategies, each under its capability.
fn validate_classification(p: &mut Vec<String>, m: &PluginManifest, caps: &BTreeSet<String>) {
    let Some(c) = &m.contributes.classification else {
        return;
    };
    let need = |p: &mut Vec<String>, what: &str, cap: &str| {
        if !caps.contains(cap) {
            p.push(format!(
                "classification.{} needs the capability {}",
                what, cap
            ));
        }
    };
    if !c.functions.is_empty() {
        need(p, "functions", "classification:operators");
    }
    if !c.operators.is_empty() {
        need(p, "operators", "classification:operators");
    }
    if !c.membership_providers.is_empty() {
        need(p, "membership_providers", "classification:membership");
    }
    if !c.group_templates.is_empty() {
        need(p, "group_templates", "classification:templates");
    }
    if !c.merge_strategies.is_empty() {
        need(p, "merge_strategies", "classification:behaviors");
    }
    if !c.group_behaviors.is_empty() {
        p.push("classification.group_behaviors is not supported yet".to_string());
    }
    if !c.transformers.is_empty() {
        p.push("classification.transformers is not supported yet".to_string());
    }
    let limit = |p: &mut Vec<String>, what: &str, n: usize, max: usize| {
        if n > max {
            p.push(format!(
                "classification.{} declares more than {}",
                what, max
            ));
        }
    };
    limit(p, "functions", c.functions.len(), 64);
    limit(p, "operators", c.operators.len(), 32);
    limit(p, "membership_providers", c.membership_providers.len(), 16);
    limit(p, "group_templates", c.group_templates.len(), 16);
    limit(p, "merge_strategies", c.merge_strategies.len(), 16);

    let id_ok =
        |p: &mut Vec<String>, what: &str, id: &str, seen: &mut BTreeSet<String>, handler: &str| {
            if !valid_classification_id(id) || !seen.insert(id.to_string()) {
                p.push(format!("{} id '{}' is invalid or repeated", what, id));
            }
            if !valid_local_id(handler) {
                p.push(format!(
                    "{} '{}': handler '{}' is invalid",
                    what, id, handler
                ));
            }
        };
    let describe = |p: &mut Vec<String>, what: &str, d: &Option<String>| {
        if let Some(d) = d {
            check_text(p, &format!("{} description", what), d, 200);
        }
    };

    let mut seen = BTreeSet::new();
    for f in &c.functions {
        id_ok(p, "function", &f.id, &mut seen, &f.handler);
        describe(p, "function", &f.description);
        if f.args.len() > 8 {
            p.push(format!("function '{}' takes more than 8 arguments", f.id));
        }
    }
    let mut seen = BTreeSet::new();
    for o in &c.operators {
        id_ok(p, "operator", &o.id, &mut seen, &o.handler);
        describe(p, "operator", &o.description);
    }
    let mut seen = BTreeSet::new();
    for s in &c.merge_strategies {
        id_ok(p, "merge strategy", &s.id, &mut seen, &s.handler);
        describe(p, "merge strategy", &s.description);
    }
    let mut seen = BTreeSet::new();
    for mp in &c.membership_providers {
        id_ok(p, "membership provider", &mp.id, &mut seen, &mp.handler);
        check_text(p, "membership provider label", &mp.label, 80);
        describe(p, "membership provider", &mp.description);
        if let Some(r) = &mp.refresh {
            if let Err(e) = parse_cron(&r.cron) {
                p.push(format!("membership provider '{}': {}", mp.id, e));
            }
        }
        if mp.max_stale_s == Some(0) {
            p.push(format!(
                "membership provider '{}': max_stale_s must be positive",
                mp.id
            ));
        }
        if mp.churn_limit_pct.is_some_and(|n| n > 100) {
            p.push(format!(
                "membership provider '{}': churn_limit_pct is at most 100",
                mp.id
            ));
        }
        if mp.max_members == Some(0) {
            p.push(format!(
                "membership provider '{}': max_members must be positive",
                mp.id
            ));
        }
        if let Some(schema) = &mp.params_schema {
            check_params_schema(p, &mp.id, schema);
        }
    }
    let mut seen = BTreeSet::new();
    for t in &c.group_templates {
        if !valid_classification_id(&t.id) || !seen.insert(t.id.clone()) {
            p.push(format!(
                "group template id '{}' is invalid or repeated",
                t.id
            ));
        }
        if let Some(l) = &t.label {
            check_text(p, "group template label", l, 80);
        }
        if t.fact_path().is_none() {
            p.push(format!(
                "group template '{}': group_by must be fact('<path>')",
                t.id
            ));
        }
        if t.max_groups == Some(0) || t.max_groups.is_some_and(|n| n > 1000) {
            p.push(format!(
                "group template '{}': max_groups is 1 to 1000",
                t.id
            ));
        }
    }
}

/// Report types, export formats, annotations and datasets (M25, T90).
fn validate_reports(p: &mut Vec<String>, m: &PluginManifest, caps: &BTreeSet<String>) {
    use crate::models::EXPORT_CONTENT_TYPES;
    let c = &m.contributes;
    let need = |p: &mut Vec<String>, what: &str, cap: &str| {
        if !caps.contains(cap) {
            p.push(format!("{} needs the capability {}", what, cap));
        }
    };
    if !c.report_types.is_empty() {
        need(p, "report_types", "reports:provide");
    }
    if c.report_types.len() > 32 {
        p.push("more than 32 report types declared".to_string());
    }
    let mut seen = BTreeSet::new();
    for t in &c.report_types {
        if !valid_plugin_id(&t.id) || !seen.insert(t.id.clone()) {
            p.push(format!("report type id '{}' is invalid or repeated", t.id));
        }
        check_text(p, "report type label", &t.label, 80);
        if let Some(d) = &t.description {
            check_text(p, "report type description", d, 200);
        }
        if let Some(schema) = &t.params_schema {
            check_params_schema(p, &t.id, schema);
        }
        if !valid_local_id(&t.handler) {
            p.push(format!("report type handler '{}' is invalid", t.handler));
        }
        check_requires(p, &m.id, t.requires.as_ref());
    }

    if !c.export_formats.is_empty() {
        need(p, "export_formats", "reports:export:format");
    }
    if c.export_formats.len() > 16 {
        p.push("more than 16 export formats declared".to_string());
    }
    let mut seen = BTreeSet::new();
    for f in &c.export_formats {
        if !valid_plugin_id(&f.id) || !seen.insert(f.id.clone()) {
            p.push(format!(
                "export format id '{}' is invalid or repeated",
                f.id
            ));
        }
        check_text(p, "export format label", &f.label, 80);
        if !EXPORT_CONTENT_TYPES.contains(&f.content_type.as_str()) {
            p.push(format!(
                "export format '{}': content type '{}' is not allowed",
                f.id, f.content_type
            ));
        }
        let ext_ok = (1..=10).contains(&f.extension.len())
            && f.extension
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        if !ext_ok {
            p.push(format!(
                "export format '{}': extension must be 1 to 10 characters of a-z and 0-9",
                f.id
            ));
        }
        if !valid_local_id(&f.handler) {
            p.push(format!("export format handler '{}' is invalid", f.handler));
        }
    }

    if !c.report_annotations.is_empty() {
        need(p, "report_annotations", "reports:annotate");
    }
    if c.report_annotations.len() > 32 {
        p.push("more than 32 report annotations declared".to_string());
    }
    let mut seen = BTreeSet::new();
    for a in &c.report_annotations {
        if !valid_fact_identifier(&a.key) || !seen.insert(a.key.clone()) {
            p.push(format!("annotation key '{}' is invalid or repeated", a.key));
        }
        if !SCALAR_TYPES.contains(&a.value_type.as_str()) {
            p.push(format!(
                "annotation '{}': type must be one of {}",
                a.key,
                SCALAR_TYPES.join(", ")
            ));
        }
        check_text(p, "annotation label", &a.label, 40);
        let places_ok = !a.show_in.is_empty()
            && a.show_in
                .iter()
                .all(|s| s == "list_column" || s == "detail_panel");
        if !places_ok {
            p.push(format!(
                "annotation '{}': show_in must list list_column and/or detail_panel",
                a.key
            ));
        }
        if (a.sortable || a.filterable) && !a.show_in.iter().any(|s| s == "list_column") {
            p.push(format!(
                "annotation '{}': sortable and filterable need show_in list_column",
                a.key
            ));
        }
    }

    if !c.datasets.is_empty() {
        need(p, "datasets", "reports:provide");
    }
    if c.datasets.len() > 16 {
        p.push("more than 16 datasets declared".to_string());
    }
    let mut seen = BTreeSet::new();
    for d in &c.datasets {
        if !valid_plugin_id(&d.id) || !seen.insert(d.id.clone()) {
            p.push(format!("dataset id '{}' is invalid or repeated", d.id));
        }
        if let Some(l) = &d.label {
            check_text(p, "dataset label", l, 80);
        }
        if let Some(t) = &d.description {
            check_text(p, "dataset description", t, 200);
        }
        let cols = &d.schema.columns;
        if cols.is_empty() || cols.len() > 64 {
            p.push(format!("dataset '{}' must declare 1 to 64 columns", d.id));
        }
        let mut names = BTreeSet::new();
        for col in cols {
            if !valid_fact_identifier(&col.name) || !names.insert(col.name.clone()) {
                p.push(format!(
                    "dataset '{}': column '{}' is invalid or repeated",
                    d.id, col.name
                ));
            }
            if !SCALAR_TYPES.contains(&col.column_type.as_str()) {
                p.push(format!(
                    "dataset '{}': column '{}' type must be one of {}",
                    d.id,
                    col.name,
                    SCALAR_TYPES.join(", ")
                ));
            }
            if let Some(l) = &col.label {
                check_text(p, "dataset column label", l, 80);
            }
        }
        if let Some(k) = &d.key {
            if !names.contains(k) {
                p.push(format!("dataset '{}': key '{}' is not a column", d.id, k));
            }
        }
        check_requires(p, &m.id, d.requires.as_ref());
    }
}

/// `requires` may name a core permission (`nodes`) or one of the plugin's own
/// (`plugin.<id>.<name>`); anything else could impersonate another plugin.
fn check_requires(p: &mut Vec<String>, plugin_id: &str, r: Option<&crate::models::Requires>) {
    let Some(r) = r else { return };
    let own = format!("plugin.{}.", plugin_id);
    let ok_resource = r.resource.starts_with(&own)
        || (!r.resource.starts_with("plugin") && valid_local_id(&r.resource.replace('_', "-")));
    if !ok_resource {
        p.push(format!(
            "requires.resource '{}' must be a core resource or start with {}",
            r.resource, own
        ));
    }
    if !valid_local_id(&r.action.replace('_', "-")) {
        p.push(format!("requires.action '{}' is invalid", r.action));
    }
}

pub fn valid_plugin_id(id: &str) -> bool {
    let b = id.as_bytes();
    (2..=64).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
        && !id.ends_with('-')
}

fn valid_local_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_' || c == b'.')
}

/// Human-readable text: no control characters and no markup characters.
fn check_text(p: &mut Vec<String>, field: &str, v: &str, max: usize) {
    if v.trim().is_empty() || v.chars().count() > max {
        p.push(format!("{} must be 1 to {} characters", field, max));
    } else if v.chars().any(|c| c.is_control() || c == '<' || c == '>') {
        p.push(format!("{} contains forbidden characters", field));
    }
}

/// Relative path inside a package: no traversal, no absolute paths.
pub fn safe_package_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 255
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains('\0')
        && path
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn safe_url_path(path: &str) -> bool {
    path.len() <= 255
        && path
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"/-_.:".contains(&c))
        && !path.contains("..")
}

// ============================================================================
// Capabilities
// ============================================================================

pub fn normalize_capability(decl: &CapabilityDecl) -> Result<Capability, String> {
    match decl {
        CapabilityDecl::Name(n) => Ok(Capability {
            name: n.clone(),
            scope: None,
            optional: false,
        }),
        CapabilityDecl::Scoped(map) if map.len() == 1 => {
            let (k, v) = map.iter().next().expect("len checked");
            // `optional` is a property of the declaration, not of the scope.
            let mut scope = v.clone();
            let mut optional = false;
            if let Some(obj) = scope.as_object_mut() {
                match obj.remove("optional") {
                    None => {}
                    Some(Value::Bool(b)) => optional = b,
                    Some(_) => {
                        return Err(format!("capability '{}': optional must be a boolean", k))
                    }
                }
                if obj.is_empty() {
                    scope = Value::Null;
                }
            }
            Ok(Capability {
                name: k.clone(),
                scope: (!scope.is_null()).then_some(scope),
                optional,
            })
        }
        CapabilityDecl::Scoped(_) => {
            Err("a scoped capability must have exactly one name".to_string())
        }
    }
}

pub fn capabilities(m: &PluginManifest) -> Vec<Capability> {
    m.capabilities
        .iter()
        .filter_map(|d| normalize_capability(d).ok())
        .collect()
}

const EXACT_CAPABILITIES: &[&str] = &[
    "nodes:read",
    "facts:read",
    "reports:read",
    "users:read",
    "kv:rw",
    "db:own",
    "email:send",
    "events:subscribe",
    "http:egress",
    "audit:write",
    "auth:provider",
    "auth:factor",
    "auth:credentials",
    "users:provider",
    "facts:provide",
    "facts:export:external",
    "reports:provide",
    "reports:annotate",
    "reports:export:format",
    "datasets:read",
    "classification:operators",
    "classification:membership",
    "classification:templates",
    "classification:behaviors",
    "classification:inject",
    "groups:read",
    "groups:write:own",
    "crypto:random",
    "api:routes",
];

const PREFIX_CAPABILITIES: &[&str] = &[
    "events:publish:",
    "events:intercept:",
    "secrets:resolve:",
    "ui:slot:",
    "maintenance:purge:",
    "maintenance:files:",
];

/// Targets of `maintenance:purge:<target>` and areas of
/// `maintenance:files:<area>`; any other scope is refused at install.
pub const MAINTENANCE_PURGE_TARGETS: &[&str] = &["audit_log", "report_executions"];
pub const MAINTENANCE_FILE_AREAS: &[&str] = &["puppet_reports", "log_files"];

fn validate_capability(c: &Capability) -> Result<(), String> {
    let known = EXACT_CAPABILITIES.contains(&c.name.as_str())
        || PREFIX_CAPABILITIES
            .iter()
            .any(|pre| c.name.starts_with(pre) && c.name.len() > pre.len());
    if !known {
        return Err(format!("unknown capability '{}'", c.name));
    }
    if let Some(t) = c.name.strip_prefix("maintenance:purge:") {
        if !MAINTENANCE_PURGE_TARGETS.contains(&t) {
            return Err(format!("capability '{}' names an unknown target", c.name));
        }
    }
    if let Some(a) = c.name.strip_prefix("maintenance:files:") {
        if !MAINTENANCE_FILE_AREAS.contains(&a) {
            return Err(format!("capability '{}' names an unknown area", c.name));
        }
    }
    if let Some(slot) = c.name.strip_prefix("ui:slot:") {
        if !super::slots::is_known(slot) {
            return Err(format!("capability '{}' names an unknown slot", c.name));
        }
    }
    if let Some(event) = c.name.strip_prefix(super::interceptors::CAPABILITY_PREFIX) {
        if super::interceptors::find(event).is_none() {
            return Err(format!(
                "capability '{}' names an event that is not interceptable",
                c.name
            ));
        }
    }
    if c.name == "http:egress" {
        let hosts = c
            .scope
            .as_ref()
            .and_then(|s| s.get("hosts"))
            .and_then(Value::as_array)
            .filter(|h| !h.is_empty())
            .ok_or("http:egress needs a non-empty hosts allowlist")?;
        for h in hosts {
            let host = h.as_str().ok_or("http:egress hosts must be strings")?;
            validate_egress_host(host)?;
        }
    } else if c.scope.is_some() {
        return Err(format!("capability '{}' takes no scope", c.name));
    }
    Ok(())
}

/// Exact hostnames or `*.domain.tld`; never a bare wildcard, never a private,
/// loopback or link-local (metadata) address literal.
pub fn validate_egress_host(host: &str) -> Result<(), String> {
    let bad = |why: &str| Err(format!("egress host '{}': {}", host, why));
    if host.is_empty() || host.len() > 253 || host != host.to_ascii_lowercase() {
        return bad("must be a lowercase hostname");
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        let blocked = match ip {
            IpAddr::V4(v4) => {
                v4.is_private()
                    || v4.is_loopback()
                    || v4.is_link_local()
                    || v4.is_unspecified()
                    || v4.is_broadcast()
                    || v4.octets()[0] == 0
                    || (v4.octets()[0] == 100 && (v4.octets()[1] & 0xC0) == 64)
            }
            IpAddr::V6(v6) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || (v6.segments()[0] & 0xFFC0) == 0xFE80
                    || (v6.segments()[0] & 0xFE00) == 0xFC00
                    || v6.to_ipv4_mapped().is_some()
            }
        };
        return if blocked {
            bad("private, loopback and link-local addresses are not allowed")
        } else {
            Ok(())
        };
    }
    let name = host.strip_prefix("*.").unwrap_or(host);
    let labels: Vec<&str> = name.split('.').collect();
    if host.starts_with("*.") && labels.len() < 2 {
        return bad("wildcards need a registrable domain");
    }
    if labels.len() < 2 && host != "localhost" {
        return bad("must be a fully qualified hostname");
    }
    if host == "localhost" || name.ends_with(".localhost") || name.ends_with(".internal") {
        return bad("local names are not allowed");
    }
    let label_ok = |l: &&str| {
        !l.is_empty()
            && l.len() <= 63
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    };
    if !labels.iter().all(label_ok) {
        return bad("contains an invalid label");
    }
    Ok(())
}

/// Risk level and approval-screen wording for a capability.
pub fn describe_capability(c: &Capability) -> CapabilityInfo {
    let (risk, text) = match c.name.as_str() {
        "nodes:read" => (
            RiskLevel::Medium,
            "Read nodes and their summary data".to_string(),
        ),
        "facts:read" => (RiskLevel::Medium, "Read node facts".to_string()),
        "reports:read" => (RiskLevel::Medium, "Read Puppet run reports".to_string()),
        "users:read" => (
            RiskLevel::High,
            "Read user accounts (names and emails)".to_string(),
        ),
        "kv:rw" => (
            RiskLevel::Low,
            "Store small key/value data of its own".to_string(),
        ),
        "db:own" => (RiskLevel::Low, "Use its own private database".to_string()),
        "email:send" => (RiskLevel::High, "Send email from this server".to_string()),
        "events:subscribe" => (RiskLevel::Medium, "Receive platform events".to_string()),
        "audit:write" => (RiskLevel::Low, "Write entries to the audit log".to_string()),
        "api:routes" => (
            RiskLevel::Medium,
            "Serve API endpoints under /api/v1/plugins/<id>/ and receive the identity (id, username, roles) of the signed-in users who call them".to_string(),
        ),
        "crypto:random" => (
            RiskLevel::Low,
            "Read secure random bytes from the host (for challenges and keys)".to_string(),
        ),
        "http:egress" => {
            let hosts = c
                .scope
                .as_ref()
                .and_then(|s| s.get("hosts"))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            (
                RiskLevel::High,
                format!("Send data to external hosts: {}", hosts),
            )
        }
        "auth:credentials" => (
            RiskLevel::Critical,
            "Receive user passwords in clear text".to_string(),
        ),
        "auth:provider" | "auth:factor" | "users:provider" => (
            RiskLevel::Critical,
            "Take part in user authentication".to_string(),
        ),
        "facts:export:external" | "classification:inject" => (
            RiskLevel::High,
            "Change what agents receive from this server".to_string(),
        ),
        "reports:provide" => (
            RiskLevel::Medium,
            "Provide report types and datasets (report jobs run with limits)".to_string(),
        ),
        "reports:annotate" => (
            RiskLevel::Low,
            "Add annotations to Puppet run reports (the reports are not changed)".to_string(),
        ),
        "reports:export:format" => (
            RiskLevel::Medium,
            "Render report results as downloadable files".to_string(),
        ),
        "datasets:read" => (
            RiskLevel::Medium,
            "Read datasets provided by other plugins".to_string(),
        ),
        "facts:provide" => (
            RiskLevel::Medium,
            "Provide node facts in its own namespace (can change classification once an administrator enables it)"
                .to_string(),
        ),
        "maintenance:purge:audit_log" => (
            RiskLevel::Critical,
            "Permanently delete audit log entries older than a retention you set (the audit log is tamper evidence; every organization is affected)".to_string(),
        ),
        "maintenance:purge:report_executions" => (
            RiskLevel::High,
            "Permanently delete stored report results older than a retention you set".to_string(),
        ),
        "maintenance:files:puppet_reports" => (
            RiskLevel::High,
            "Permanently delete Puppet server report files older than a retention you set".to_string(),
        ),
        "maintenance:files:log_files" => (
            RiskLevel::High,
            "Permanently delete rotated log files older than a retention you set".to_string(),
        ),
        n if n.starts_with("ui:slot:") => (
            RiskLevel::Low,
            format!("Add interface elements to '{}'", &n["ui:slot:".len()..]),
        ),
        n if n.starts_with("events:publish:") => (
            RiskLevel::Low,
            format!("Publish events named '{}'", &n["events:publish:".len()..]),
        ),
        n if n.starts_with(super::interceptors::CAPABILITY_PREFIX) => {
            let event = &n[super::interceptors::CAPABILITY_PREFIX.len()..];
            (
                RiskLevel::High,
                match super::interceptors::find(event) {
                    Some(e) => format!(
                        "Runs synchronously before {} and can {} it ({} ms limit; if it fails, the operation {})",
                        e.description,
                        if e.alterable.is_empty() {
                            "veto"
                        } else {
                            "veto or change"
                        },
                        e.timeout_ms,
                        match e.fail_mode {
                            super::interceptors::FailMode::Open => "goes ahead",
                            super::interceptors::FailMode::Closed => "is refused",
                        }
                    ),
                    None => format!("Intercept '{}'", event),
                },
            )
        }
        n if n.starts_with("secrets:resolve:") => (
            RiskLevel::High,
            format!("Resolve secrets under '{}'", &n["secrets:resolve:".len()..]),
        ),
        n if n.starts_with("classification:") => (
            RiskLevel::High,
            "Take part in node classification".to_string(),
        ),
        _ => (RiskLevel::Medium, format!("Use capability {}", c.name)),
    };
    CapabilityInfo {
        name: c.name.clone(),
        scope: c.scope.clone(),
        optional: c.optional,
        risk,
        description: text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    const OK: &str = r#"
api_version: 2
id: acme-demo
name: ACME Demo
version: 1.0.0
publisher: ACME
runtime: { kind: builtin, entry: acme-demo }
capabilities:
  - ui:slot:page
  - ui:slot:nav.main
  - http:egress:
      hosts: [api.acme.com, "*.acme.io"]
contributes:
  slots:
    - { slot: page, id: home, render: declarative, spec: ui/home.json, path: /p/acme-demo/home }
  menus:
    - { id: m, section: main, label: Demo, icon: Puzzle, href: /p/acme-demo/home }
"#;

    #[test]
    fn accepts_a_valid_manifest() {
        let m = parse_and_validate(OK.as_bytes(), &files(&["ui/home.json"])).unwrap();
        assert_eq!(m.id, "acme-demo");
        assert_eq!(capabilities(&m).len(), 3);
    }

    #[test]
    fn rejects_unknown_fields_and_bad_ids() {
        let bad = OK
            .replace("id: acme-demo", "id: Bad_ID")
            .replace("name:", "nope: 1\nname:");
        assert!(parse_and_validate(bad.as_bytes(), &files(&["ui/home.json"])).is_err());
        let bad = OK.replace("id: acme-demo", "id: Bad_ID");
        let e = parse_and_validate(bad.as_bytes(), &files(&["ui/home.json"])).unwrap_err();
        assert!(e.iter().any(|m| m.contains("id 'Bad_ID'")));
    }

    #[test]
    fn contributions_need_their_capability_and_files() {
        let bad = OK.replace("  - ui:slot:page\n", "");
        let e = parse_and_validate(bad.as_bytes(), &files(&["ui/home.json"])).unwrap_err();
        assert!(e.iter().any(|m| m.contains("ui:slot:page")));
        let e = parse_and_validate(OK.as_bytes(), &files(&[])).unwrap_err();
        assert!(e.iter().any(|m| m.contains("not in the package")));
    }

    #[test]
    fn page_paths_and_hrefs_stay_under_the_plugin_prefix() {
        let bad = OK.replace("path: /p/acme-demo/home", "path: /p/other/home");
        assert!(parse_and_validate(bad.as_bytes(), &files(&["ui/home.json"])).is_err());
        let bad = OK.replace("href: /p/acme-demo/home", "href: /users");
        assert!(parse_and_validate(bad.as_bytes(), &files(&["ui/home.json"])).is_err());
    }

    #[test]
    fn egress_hosts_are_restricted() {
        for ok in ["api.acme.com", "*.acme.io", "8.8.8.8"] {
            assert!(validate_egress_host(ok).is_ok(), "{}", ok);
        }
        for bad in [
            "*",
            "*.com",
            "com",
            "localhost",
            "169.254.169.254",
            "10.0.0.1",
            "127.0.0.1",
            "::1",
            "fe80::1",
            "API.acme.com",
            "a b.com",
        ] {
            assert!(validate_egress_host(bad).is_err(), "{}", bad);
        }
    }

    /// H-6: the authentication slots render host components only, and an
    /// admin.auth contribution always names the permission it needs.
    #[test]
    fn authentication_slots_are_declarative_and_admin_auth_is_gated() {
        let base = OK
            .replace("  - ui:slot:page\n", "  - ui:slot:page\n  - ui:slot:profile.security\n  - ui:slot:admin.auth\n")
            .replace(
                "  menus:\n",
                "    - { slot: profile.security, id: keys, render: declarative, spec: ui/home.json }\n    \
                 - { slot: admin.auth, id: admin, render: declarative, spec: ui/home.json, requires: { resource: plugin.acme-demo.admin, action: read } }\n  menus:\n",
            );
        let f = files(&["ui/home.json", "ui/k.html"]);
        assert!(parse_and_validate(base.as_bytes(), &f).is_ok());

        let iframe = base.replace(
            "{ slot: profile.security, id: keys, render: declarative, spec: ui/home.json }",
            "{ slot: profile.security, id: keys, render: iframe, src: ui/k.html }",
        );
        let e = parse_and_validate(iframe.as_bytes(), &f).unwrap_err();
        assert!(
            e.iter().any(|m| m.contains(
                "contribution 'keys': the slot profile.security only accepts render: declarative"
            )),
            "{e:?}"
        );

        let open = base.replace(
            ", requires: { resource: plugin.acme-demo.admin, action: read } }",
            " }",
        );
        let e = parse_and_validate(open.as_bytes(), &f).unwrap_err();
        assert!(
            e.iter().any(|m| m
                .contains("contribution 'admin': the slot admin.auth needs a requires permission")),
            "{e:?}"
        );
    }

    #[test]
    fn protected_menu_items_cannot_be_hidden() {
        let m = OK.replace(
            "menus:\n",
            "menus:\n    - { target: \"core:settings\", op: hide }\n",
        );
        assert!(parse_and_validate(m.as_bytes(), &files(&["ui/home.json"])).is_err());
    }

    const FACTS: &str = r#"
api_version: 2
id: acme-cmdb
name: ACME CMDB
version: 1.0.0
publisher: ACME
runtime: { kind: builtin, entry: acme-cmdb }
capabilities:
  - facts:provide
  - facts:export:external
contributes:
  facts:
    namespace: acme_cmdb
    mode: push
    ttl_s: 3600
    max_stale_s: 86400
    items:
      - { name: owner, type: string, sensitivity: pii, description: "Asset owner" }
      - { name: criticality, type: integer, enum: [1, 2, 3, 4], usable_in_rules: true, exportable: true,
          requires: { resource: plugin.acme-cmdb.facts, action: read } }
"#;

    fn facts_problems(yaml: &str) -> Vec<String> {
        match parse_and_validate(yaml.as_bytes(), &files(&[])) {
            Ok(_) => Vec::new(),
            Err(e) => e,
        }
    }

    #[test]
    fn accepts_a_valid_facts_contribution() {
        let m = parse_and_validate(FACTS.as_bytes(), &files(&[])).unwrap();
        let f = m.contributes.facts.unwrap();
        assert_eq!(f.namespace, "acme_cmdb");
        assert_eq!(f.items.len(), 2);
        assert!(f.items[0].is_pii());
        assert_eq!(f.full_name(&f.items[1]), "acme_cmdb.criticality");
    }

    #[test]
    fn facts_need_their_capabilities_and_a_safe_schema() {
        let cases = [
            (FACTS.replace("  - facts:provide\n", ""), "facts:provide"),
            (
                FACTS.replace("  - facts:export:external\n", ""),
                "facts:export:external",
            ),
            (
                FACTS.replace("sensitivity: pii", "sensitivity: secret"),
                "'secret'",
            ),
            (
                FACTS.replace("namespace: acme_cmdb", "namespace: Acme-CMDB"),
                "namespace",
            ),
            (
                FACTS.replace("namespace: acme_cmdb", "namespace: trusted"),
                "reserved",
            ),
            (FACTS.replace("enum: [1, 2, 3, 4]", "enum: [a, b]"), "enum"),
            (FACTS.replace("name: owner", "name: owner.x"), "fact name"),
            (FACTS.replace("mode: push", "mode: pull"), "handler"),
            (
                FACTS.replace("mode: push", "mode: push\n    handler: resolve"),
                "only valid in pull",
            ),
            (
                FACTS.replace("max_stale_s: 86400", "max_stale_s: 60"),
                "max_stale_s",
            ),
            (FACTS.replace("type: string", "type: blob"), "manifest"),
            (
                FACTS.replace("name: criticality", "name: owner"),
                "declared twice",
            ),
        ];
        for (yaml, needle) in cases {
            let p = facts_problems(&yaml);
            assert!(
                p.iter().any(|m| m.contains(needle)),
                "expected '{needle}' in {p:?}"
            );
        }
        let pull = FACTS.replace("mode: push", "mode: pull\n    handler: resolve_facts");
        assert!(facts_problems(&pull).is_empty());
    }

    const REPORTS: &str = r#"
api_version: 2
id: acme-cmdb
name: ACME CMDB
version: 1.0.0
publisher: ACME
runtime: { kind: builtin, entry: acme-cmdb }
capabilities:
  - reports:provide
  - reports:annotate
  - reports:export:format
contributes:
  report_types:
    - id: asset-compliance
      label: Asset compliance
      params_schema: { type: object, properties: { since: { type: string, format: date } }, required: [since] }
      handler: generate_asset_compliance
      requires: { resource: plugin.acme-cmdb.reports, action: read }
  export_formats:
    - { id: xlsx, label: Excel, content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", extension: xlsx, handler: render_xlsx }
  report_annotations:
    - { key: risk_score, type: integer, label: Risk, show_in: [list_column, detail_panel], sortable: true, filterable: true }
  datasets:
    - id: assets
      schema: { columns: [ { name: certname, type: string }, { name: owner, type: string } ] }
"#;

    #[test]
    fn accepts_report_types_formats_annotations_and_datasets() {
        let m = parse_and_validate(REPORTS.as_bytes(), &files(&[])).unwrap();
        assert_eq!(m.contributes.report_types[0].id, "asset-compliance");
        assert_eq!(m.contributes.datasets[0].key_column(), Some("certname"));
    }

    #[test]
    fn report_contributions_need_capabilities_and_safe_declarations() {
        let cases = [
            (
                REPORTS.replace("  - reports:provide\n", ""),
                "reports:provide",
            ),
            (
                REPORTS.replace("  - reports:annotate\n", ""),
                "reports:annotate",
            ),
            (
                REPORTS.replace("  - reports:export:format\n", ""),
                "reports:export:format",
            ),
            (
                REPORTS.replace(
                    "\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet\"",
                    "text/html",
                ),
                "not allowed",
            ),
            (
                REPORTS.replace("extension: xlsx", "extension: \"x/y\""),
                "extension",
            ),
            (
                REPORTS.replace("type: object, properties", "type: array, properties"),
                "params_schema",
            ),
            (
                REPORTS.replace("required: [since]", "required: [until]"),
                "required",
            ),
            (
                REPORTS.replace("format: date", "format: date }, x: { type: blob"),
                "type among",
            ),
            (
                REPORTS.replace("type: integer, label: Risk", "type: object, label: Risk"),
                "type must be",
            ),
            (
                REPORTS.replace(
                    "show_in: [list_column, detail_panel]",
                    "show_in: [detail_panel]",
                ),
                "need show_in list_column",
            ),
            (
                REPORTS.replace(
                    "{ name: owner, type: string }",
                    "{ name: owner, type: blob }",
                ),
                "column 'owner' type",
            ),
            (
                REPORTS.replace("id: asset-compliance", "id: \"Bad:Id\""),
                "report type id",
            ),
        ];
        for (yaml, needle) in cases {
            let p = match parse_and_validate(yaml.as_bytes(), &files(&[])) {
                Ok(_) => Vec::new(),
                Err(e) => e,
            };
            assert!(
                p.iter().any(|m| m.contains(needle)),
                "expected '{needle}' in {p:?}"
            );
        }
    }

    const CLASSIFICATION: &str = r#"
api_version: 2
id: acme-cls
name: ACME classification
version: 1.0.0
publisher: ACME
runtime: { kind: builtin, entry: acme-cls }
capabilities:
  - classification:operators
  - classification:membership
  - classification:templates
  - classification:behaviors
contributes:
  classification:
    functions:
      - { id: semver_ok, args: [string, string], returns: bool, handler: fn_semver }
    operators:
      - { id: cidr_contains, arg_types: [string, string], handler: op_cidr }
    membership_providers:
      - { id: cmdb-critical, label: Critical CMDB assets, refresh: { cron: "*/15 * * * *" }, max_stale_s: 3600, on_stale: keep, churn_limit_pct: 20, handler: members }
    group_templates:
      - { id: by-datacenter, group_by: "fact('datacenter')", max_groups: 100, requires_approval: true }
    merge_strategies:
      - { id: unique_list, handler: merge_unique }
"#;

    #[test]
    fn accepts_classification_extensions() {
        let m = parse_and_validate(CLASSIFICATION.as_bytes(), &files(&[])).unwrap();
        let c = m.contributes.classification.unwrap();
        assert_eq!(c.functions[0].id, "semver_ok");
        assert_eq!(c.membership_providers[0].churn_limit(), 20);
        assert_eq!(c.group_templates[0].fact_path().unwrap(), "datacenter");
    }

    #[test]
    fn classification_extensions_need_capabilities_and_valid_declarations() {
        let cases = [
            (
                CLASSIFICATION.replace("  - classification:operators\n", ""),
                "classification:operators",
            ),
            (
                CLASSIFICATION.replace("  - classification:membership\n", ""),
                "classification:membership",
            ),
            (
                CLASSIFICATION.replace("  - classification:templates\n", ""),
                "classification:templates",
            ),
            (
                CLASSIFICATION.replace("  - classification:behaviors\n", ""),
                "classification:behaviors",
            ),
            (
                CLASSIFICATION.replace("id: semver_ok", "id: \"Bad:Id\""),
                "function id",
            ),
            (CLASSIFICATION.replace("*/15 * * * *", "every hour"), "cron"),
            (
                CLASSIFICATION.replace("churn_limit_pct: 20", "churn_limit_pct: 150"),
                "churn_limit_pct",
            ),
            (
                CLASSIFICATION.replace("fact('datacenter')", "datacenter"),
                "group_by",
            ),
            (
                CLASSIFICATION.replace("handler: op_cidr", "handler: \"a b\""),
                "handler",
            ),
            (
                CLASSIFICATION.replace(
                    "    merge_strategies:",
                    "    group_behaviors: [ { id: canary } ]\n    merge_strategies:",
                ),
                "not supported yet",
            ),
        ];
        for (yaml, needle) in cases {
            let p = match parse_and_validate(yaml.as_bytes(), &files(&[])) {
                Ok(_) => Vec::new(),
                Err(e) => e,
            };
            assert!(
                p.iter().any(|m| m.contains(needle)),
                "expected '{needle}' in {p:?}"
            );
        }
    }

    const INTERCEPT: &str = r#"
api_version: 2
id: acme-gate
name: ACME gate
version: 1.0.0
publisher: ACME
runtime: { kind: builtin, entry: acme-gate }
capabilities:
  - events:intercept:before.node.classify
  - events:intercept:before.group.change
events:
  intercept:
    - { type: before.node.classify, priority: 10, handler: check_node, filter: "facts.role == 'db'" }
    - { type: before.group.change }
"#;

    #[test]
    fn accepts_interceptors_and_describes_their_capability() {
        let m = parse_and_validate(INTERCEPT.as_bytes(), &files(&[])).unwrap();
        let ev = m.events_decl().unwrap();
        assert_eq!(ev.intercept.len(), 2);
        assert_eq!(ev.intercept[0].priority, 10);
        assert_eq!(ev.intercept[1].priority, 100);
        let info: Vec<CapabilityInfo> = capabilities(&m).iter().map(describe_capability).collect();
        assert!(info.iter().all(|i| i.risk == RiskLevel::High));
        assert!(info[0].description.contains("veto or change"));
        assert!(info[0].description.contains("goes ahead"));
        assert!(info[1].description.contains("can veto it"));
        assert!(info[1].description.contains("is refused"));
    }

    #[test]
    fn interceptors_are_restricted_to_the_catalog_and_their_capability() {
        let cases = [
            (
                INTERCEPT.replace("  - events:intercept:before.group.change\n", ""),
                "needs the capability events:intercept:before.group.change",
            ),
            (
                INTERCEPT.replace("type: before.group.change", "type: node.classified"),
                "'node.classified' is not an interceptable event",
            ),
            (
                INTERCEPT.replace("type: before.group.change", "type: \"before.*\""),
                "is not an interceptable event",
            ),
            (
                INTERCEPT.replace("type: before.group.change", "type: before.node.classify"),
                "intercepted more than once",
            ),
            (
                INTERCEPT.replace(
                    "events:intercept:before.group.change",
                    "events:intercept:before.node.remove",
                ),
                "names an event that is not interceptable",
            ),
            (
                INTERCEPT.replace("handler: check_node", "handler: \"a b\""),
                "interceptor handler",
            ),
            (
                INTERCEPT.replace("facts.role == 'db'", "facts.role =="),
                "filter of the interceptor",
            ),
            // The fail mode and the timeout belong to the event.
            (
                INTERCEPT.replace(
                    "{ type: before.group.change }",
                    "{ type: before.group.change, fail_mode: open }",
                ),
                "unknown field",
            ),
            (
                INTERCEPT.replace(
                    "{ type: before.group.change }",
                    "{ type: before.group.change, timeout_ms: 5000 }",
                ),
                "unknown field",
            ),
        ];
        for (yaml, needle) in cases {
            let p = match parse_and_validate(yaml.as_bytes(), &files(&[])) {
                Ok(_) => Vec::new(),
                Err(e) => e,
            };
            assert!(
                p.iter().any(|m| m.contains(needle)),
                "expected '{needle}' in {p:?}"
            );
        }
    }

    const MODULE: &str = r#"
api_version: 2
id: acme-mod
name: ACME Module
version: 1.0.0
publisher: ACME
runtime: { kind: builtin, entry: acme-mod }
capabilities: [ui:slot:page, ui:slot:dashboard.widgets]
contributes:
  slots:
    - { slot: page, id: console, render: module, src: ui/remoteEntry.js, integrity: "SRI", expose: ./Console, path: /p/acme-mod/console }
"#;

    fn module_problems(yaml: &str, list: &[&str]) -> Vec<String> {
        match parse_and_validate(yaml.as_bytes(), &files(list)) {
            Ok(_) => Vec::new(),
            Err(e) => e,
        }
    }

    #[test]
    fn module_contributions_need_an_entry_and_an_integrity() {
        use super::super::modules::{sri_of, SriAlgorithm};
        let sri = sri_of(SriAlgorithm::Sha384, b"x");
        let ok = MODULE.replace("SRI", &sri);
        let m = parse_and_validate(ok.as_bytes(), &files(&["ui/remoteEntry.js"])).unwrap();
        assert_eq!(m.contributes.slots[0].render, RenderKind::Module);
        assert_eq!(m.contributes.slots[0].expose.as_deref(), Some("./Console"));
        let cases = [
            (ok.clone(), vec![], "needs a .js or .mjs module entry"),
            (
                ok.replace("ui/remoteEntry.js", "ui/app.html"),
                vec!["ui/app.html"],
                "needs a .js or .mjs module entry",
            ),
            (
                MODULE.replace("SRI", "sha256-abc"),
                vec!["ui/remoteEntry.js"],
                "only sha384 and sha512",
            ),
            (
                ok.replace(&format!(", integrity: \"{sri}\""), ""),
                vec!["ui/remoteEntry.js"],
                "needs an integrity",
            ),
            (
                ok.replace("./Console", "Console"),
                vec!["ui/remoteEntry.js"],
                "must look like ./Name",
            ),
            (
                ok.replace(
                    "capabilities: [ui:slot:page, ui:slot:dashboard.widgets]",
                    "capabilities: [ui:slot:page, auth:factor]",
                ),
                vec!["ui/remoteEntry.js"],
                "authentication and user-provider plugins cannot contribute trusted modules",
            ),
            (
                ok.replace(
                    "capabilities: [ui:slot:page, ui:slot:dashboard.widgets]",
                    "capabilities: [ui:slot:page, users:provider]",
                ),
                vec!["ui/remoteEntry.js"],
                "authentication and user-provider plugins",
            ),
            (
                format!(
                    "{ok}    - {{ slot: dashboard.widgets, id: w, render: declarative, spec: ui/w.json, integrity: \"{sri}\" }}\n"
                ),
                vec!["ui/remoteEntry.js", "ui/w.json"],
                "only valid for render: module",
            ),
        ];
        for (yaml, list, needle) in cases {
            let p = module_problems(&yaml, &list);
            assert!(
                p.iter().any(|m| m.contains(needle)),
                "expected '{needle}' in {p:?}"
            );
        }
    }

    const FACTOR: &str = r#"
api_version: 2
id: mfa-fido2
name: FIDO2 keys
version: 0.1.0
publisher: ACME
runtime: { kind: wasm, entry: backend/plugin.wasm }
capabilities: [auth:factor, crypto:random]
contributes:
  auth_factors:
    - { id: security-key, kind: webauthn, label: Security key, amr: hwk, enrollment: host-managed, fields: [credential] }
"#;

    fn factor_problems(yaml: &str) -> Vec<String> {
        match parse_and_validate(yaml.as_bytes(), &files(&["backend/plugin.wasm"])) {
            Ok(_) => Vec::new(),
            Err(e) => e,
        }
    }

    #[test]
    fn auth_factors_are_accepted_with_the_factor_capability() {
        let m = parse_and_validate(FACTOR.as_bytes(), &files(&["backend/plugin.wasm"])).unwrap();
        assert_eq!(m.api_version, 2);
        let f = &m.contributes.auth_factors[0];
        assert_eq!(
            (f.id.as_str(), f.kind.as_str(), f.amr.values()),
            ("security-key", "webauthn", vec!["hwk".to_string()])
        );
        assert_eq!(f.fields, vec!["credential".to_string()]);
        // Manifests without the key keep working (backward compatible).
        let m = parse_and_validate(OK.as_bytes(), &files(&["ui/home.json"])).unwrap();
        assert!(m.contributes.auth_factors.is_empty());
    }

    /// OQ-5: `amr` is one value or a list (backward compatible), with at
    /// least one multi-factor method and qualifiers such as `pin`.
    #[test]
    fn auth_factor_amr_may_be_a_list() {
        let line = "amr: hwk,";
        for (amr, want) in [
            ("swk", vec!["swk"]),
            ("[hwk, pin]", vec!["hwk", "pin"]),
            ("[hwk, swk, pin]", vec!["hwk", "swk", "pin"]),
            ("[otp]", vec!["otp"]),
        ] {
            let yaml = FACTOR.replace(line, &format!("amr: {amr},"));
            let m = parse_and_validate(yaml.as_bytes(), &files(&["backend/plugin.wasm"]))
                .unwrap_or_else(|p| panic!("{amr}: {p:?}"));
            assert_eq!(m.contributes.auth_factors[0].amr.values(), want, "{amr}");
        }
        // A single value round-trips as a string.
        let m = parse_and_validate(FACTOR.as_bytes(), &files(&["backend/plugin.wasm"])).unwrap();
        assert_eq!(
            serde_json::to_value(&m.contributes.auth_factors[0]).unwrap()["amr"],
            "hwk"
        );
        for (amr, needle) in [
            ("[pin]", "needs one of otp, hwk, swk"),
            ("[]", "needs one of otp, hwk, swk"),
            ("[hwk, rcv]", "amr 'rcv' is not allowed"),
            ("[hwk, mfa]", "amr 'mfa' is not allowed"),
            ("[hwk, hwk]", "amr 'hwk' is listed twice"),
            ("[hwk, pin, swk, otp, user]", "at most 4 amr values"),
        ] {
            let p = factor_problems(&FACTOR.replace(line, &format!("amr: {amr},")));
            assert!(p.iter().any(|m| m.contains(needle)), "{amr}: {p:?}");
        }
    }

    #[test]
    fn auth_factors_are_refused_unless_well_formed() {
        let line = "    - { id: security-key, kind: webauthn, label: Security key, amr: hwk, enrollment: host-managed, fields: [credential] }\n";
        let with = |entry: &str| FACTOR.replace(line, entry);
        let cases: Vec<(String, &str)> = vec![
            (
                FACTOR.replace("[auth:factor, crypto:random]", "[crypto:random]"),
                "auth_factors need the capability auth:factor",
            ),
            (
                FACTOR.replace(
                    "[auth:factor, crypto:random]",
                    "[\"auth:factor\": { optional: true }]",
                ),
                "auth:factor cannot be optional",
            ),
            (
                with("    - { id: \"a:b\", kind: otp, label: Code, amr: otp, enrollment: host-managed }\n"),
                "factor id 'a:b' is invalid",
            ),
            (
                with("    - { id: Key, kind: otp, label: Code, amr: otp, enrollment: host-managed }\n"),
                "factor id 'Key' is invalid",
            ),
            (
                format!("{FACTOR}    - {{ id: security-key, kind: otp, label: Code, amr: otp, enrollment: host-managed }}\n"),
                "factor id 'security-key' is used twice",
            ),
            (
                with("    - { id: k, kind: recovery, label: Code, amr: otp, enrollment: host-managed }\n"),
                "factor 'k': kind 'recovery' is not supported",
            ),
            (
                with("    - { id: k, kind: otp, label: Code, amr: rcv, enrollment: host-managed }\n"),
                "factor 'k': amr 'rcv' is not allowed",
            ),
            (
                with("    - { id: k, kind: otp, label: Code, amr: mfa, enrollment: host-managed }\n"),
                "factor 'k': amr 'mfa' is not allowed",
            ),
            (
                with("    - { id: k, kind: otp, label: Code, amr: otp, enrollment: plugin }\n"),
                "factor 'k': enrollment must be host-managed or external",
            ),
            (
                with("    - { id: k, kind: otp, label: Code, amr: otp, enrollment: external, fields: [\"Bad Field\"] }\n"),
                "factor 'k': field 'Bad Field' is invalid",
            ),
            (
                with("    - { id: k, kind: otp, label: \"<b>\", amr: otp, enrollment: external }\n"),
                "factor label contains forbidden characters",
            ),
            (
                FACTOR.replace(
                    "runtime: { kind: wasm, entry: backend/plugin.wasm }",
                    "runtime: { kind: remote, endpoint: \"https://f.example.com\" }",
                ),
                "auth_factors need the wasm or builtin runtime",
            ),
            (
                format!(
                    "{FACTOR}    - {{ id: b, kind: otp, label: B, amr: otp, enrollment: external }}\n    - {{ id: c, kind: otp, label: C, amr: otp, enrollment: external }}\n    - {{ id: d, kind: otp, label: D, amr: otp, enrollment: external }}\n    - {{ id: e, kind: otp, label: E, amr: otp, enrollment: external }}\n"
                ),
                "more than 4 auth_factors declared",
            ),
        ];
        for (yaml, needle) in cases {
            let p = factor_problems(&yaml);
            assert!(
                p.iter().any(|m| m.contains(needle)),
                "expected '{needle}' in {p:?}"
            );
        }
        // Unknown fields in an entry are a parse error.
        let p = factor_problems(&with(
            "    - { id: k, kind: otp, label: Code, amr: otp, enrollment: external, handler: x }\n",
        ));
        assert!(p.iter().any(|m| m.contains("unknown field")), "{p:?}");
    }

    #[test]
    fn factor_plugins_cannot_contribute_trusted_modules() {
        use super::super::modules::{sri_of, SriAlgorithm};
        let sri = sri_of(SriAlgorithm::Sha384, b"x");
        let yaml = FACTOR
            .replace(
                "[auth:factor, crypto:random]",
                "[auth:factor, crypto:random, ui:slot:page]",
            )
            .replace(
                "contributes:\n",
                &format!("contributes:\n  slots:\n    - {{ slot: page, id: console, render: module, src: ui/remoteEntry.js, integrity: \"{sri}\", path: /p/mfa-fido2/console }}\n"),
            );
        let p = match parse_and_validate(
            yaml.as_bytes(),
            &files(&["backend/plugin.wasm", "ui/remoteEntry.js"]),
        ) {
            Ok(_) => Vec::new(),
            Err(e) => e,
        };
        assert!(
            p.iter()
                .any(|m| m.contains("cannot contribute trusted modules")),
            "{p:?}"
        );
    }

    #[test]
    fn crypto_random_is_a_low_risk_capability_without_scope() {
        let c = Capability {
            name: "crypto:random".into(),
            scope: None,
            optional: false,
        };
        assert!(validate_capability(&c).is_ok());
        let info = describe_capability(&c);
        assert_eq!(info.risk, RiskLevel::Low);
        assert!(info.description.contains("random"), "{}", info.description);
        let scoped = Capability {
            scope: Some(serde_json::json!({"len": 64})),
            ..c
        };
        assert!(validate_capability(&scoped).is_err());
        let factor = describe_capability(&Capability {
            name: "auth:factor".into(),
            scope: None,
            optional: false,
        });
        assert_eq!(factor.risk, RiskLevel::Critical);
    }

    #[test]
    fn package_paths_reject_traversal() {
        for bad in ["../x", "/x", "a//b", "a/./b", "a\\b", ""] {
            assert!(!safe_package_path(bad), "{}", bad);
        }
        assert!(safe_package_path("ui/home.json"));
    }
}
