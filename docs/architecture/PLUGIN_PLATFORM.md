# OpenVox WebUI Plugin Platform — Design v2

Status: **Implemented** (the official overview for operators and plugin authors is [../PLUGINS.md](../PLUGINS.md)); the design below keeps its original proposal wording and §17 records what was built and where it differs. Phase 1 (plugin manager, signatures, trusted keys, admin API and UI, slot registry) is implemented in M19, see §17.1; sandboxed iframe pages, the TypeScript SDK, theme tokens and the slot catalog (phase 5) are implemented in M23, see §17.4

Complements [PLUGIN_SYSTEM.md](PLUGIN_SYSTEM.md). That document defines the *typed extension points* (auth, users, secrets, menus, pages, API proxy). This document defines the **platform** they run on: sandbox, permissions, mandatory signing, lifecycle, UI slots, event bus, SDK and governance, plus the domain extensions: authentication (MFA, SSO, LDAP/AD, §11), reports and facts (§12) and advanced classification and dynamic groups (§13). Where the two conflict, this document prevails (see §16).

**Out of scope for now:** multi-tenant (isolation per organization) and marketplace/plugin store. The design assumes **one instance, one set of administrators**, and manually installed plugins. §18 records what was deferred and the decisions made here so that bringing those items back is not blocked.

## 1. What we learned from Jira, Drupal and Joomla

| Aspect | Jira / Atlassian Forge | Drupal | Joomla | What we adopt |
|---|---|---|---|---|
| Declaration | `manifest.yml` with `app`, `modules`, `permissions` | `*.info.yml`, `*.services.yml` | XML manifest with `group` | A single `plugin.yaml` manifest (§4) |
| Extension points | Typed *modules* (issue panel, function, trigger) | Hooks, Events (Symfony), Plugins (annotations), Services | Plugins grouped by `group`, loaded before dispatch | Typed extension points + named UI slots (§8) |
| Permissions | Scopes declared in the manifest, visible to the admin | Per-module permissions, no sandbox | Component ACL, no sandbox | Declared capabilities + approved by the admin (§6) |
| Isolation | Functions in a managed runtime, UI in a sandboxed iframe with CSP and a declared *egress allowlist* | **None** (PHP code in the core process) | **None** | Strong isolation by default: WASM + iframe + egress allowlist (§5) |
| Events | Product triggers | `hook_*` and subscribers with ordering **weight**; *alter* hooks mutate data | `SubscriberInterface::getSubscribedEvents()`; internal dispatcher | Event bus with priority; notify-only in v1, restricted interceptors in v2 (§9) |
| Install/upgrade | Managed by the platform | `hook_install`, `hook_update_N` (schema version = highest N), `hook_uninstall` | install script | Versioned declarative migrations, run by the host (§7) |

Key lessons:

1. **Drupal and Joomla prove flexibility, but run module code inside the core process.** One bad plugin takes everything down. We copy the *extensibility* model (named hooks, priority, typed groups, versioned migrations), not the *execution* model.
2. **Forge proves the declarative model works**: manifest → the admin sees the permissions before installing → the platform enforces them. UI isolated in an iframe with CSP and declared egress is the pattern to follow.
3. **Hooks that mutate data (alter) are a common source of conflicts and performance bugs** in Drupal. That is why v1 is notify-only.

> Note on sources: web research confirmed Forge's manifest/scopes/egress/iframe, Drupal's hooks vs. events vs. plugins vs. services, `hook_install/uninstall/update_N`, and the dispatcher/subscriber/group model of Joomla 5. Forge's execution limits (memory, timeout, storage quotas) and Joomla's `script.php` were **not confirmed**; the quota values below are our own decisions, not copies.

## 2. Principles

1. **Nothing is trusted by default.** Every third-party plugin runs isolated. Trusted code (builtin) is explicit and compiled in.
2. **The host authorizes, the plugin executes.** A plugin never receives a database pool, JWT key, config or secret that has not been granted to it.
3. **Plugins cannot see each other.** Storage, config and secrets are per plugin; only the Host API gives access to core data, filtered by capabilities and, when acting on behalf of a user, by that user's RBAC.
4. **Fail closed, limited blast radius.** Timeout, quota, circuit breaker; a faulty plugin is disabled, the core keeps running.
5. **Everything is observable and auditable**, per plugin.

## 3. Overview

```mermaid
flowchart LR
  subgraph Browser
    UI[Host React App] --> SLOT[Slot Renderer]
    SLOT -->|declarative| DECL[Host components]
    SLOT -->|iframe sandbox| IFR[Plugin UI + SDK postMessage]
    SLOT -->|module federation, trusted| MF[Remote ES module]
  end
  subgraph Host["Host (Rust + Axum)"]
    API[Axum /api/v1] --> PM[PluginManager]
    PM --> REG[Registry: slots, routes, handlers]
    PM --> CAP[Capability Gate]
    CAP --> HAPI[Host API: kv, db, http, email, nodes, audit]
    BUS[Event Bus + Outbox] --> DISP[Dispatcher]
    TEL[Telemetry + Quotas]
  end
  DISP --> WASM[WASM runtime wasmtime]
  DISP --> REM[Remote HTTPS runtime]
  DISP --> BI[Builtin runtime]
  WASM --> HAPI
  REM -->|plugin token| HAPI
  HAPI --> PDB[(Per-plugin storage)]
```

### 3.1 Runtimes (revision of the decision in PLUGIN_SYSTEM.md §2)

The previous design chose `builtin` + `remote` and deferred WASM. Since the explicit requirement is now *sandboxing third-party code*, **WASM becomes the default backend runtime**; `remote` remains for integrations that need their own process/language/infrastructure (LDAP, Vault).

| Runtime | When to use | Isolation | Limits |
|---|---|---|---|
| `wasm` (default) | Event handlers, API routes, jobs, transformations, validations | Own linear memory, no syscalls; only host imports (WASI with no FS/network by default) | `fuel` (CPU), max memory, max time per invocation, concurrent instances |
| `remote` | Integration that requires its own process (LDAP auth, secret provider) | Process and network boundary, mTLS | timeout, circuit breaker, controlled host egress |
| `builtin` | Local/SAML auth, `env`/`file` providers | None (trusted) | First-party only, Cargo feature flag |

Technical choice for WASM: `wasmtime` with the **Component Model + WIT** to define the contract (`openvox:plugin/host`, `openvox:plugin/handler`), which generates typed bindings for Rust, TypeScript (via `jco`), Go and others. New instance per invocation (or a pool with reset); `Store` with `ResourceLimiter` and `consume_fuel`. New dependency to add to `Cargo.toml` (today there is no wasmtime/extism/libloading).

Alternative considered: Extism (simpler API, less fine-grained control over limits). Recommendation: wasmtime directly.

## 4. Package and manifest

### 4.1 `.ovxp` package

A zip (or tar.zst) file with a fixed layout:

```
plugin.yaml            manifest (§4.2)
MANIFEST.sha256        SHA-256 of every file in the package
plugin.sig             ed25519 signature over MANIFEST.sha256 and header (mandatory, §4.3)
backend/plugin.wasm    WASM component (wasm runtime)
ui/                    static assets (iframe) and/or remoteEntry.js (module federation)
migrations/            0001_init.up.sql, 0001_init.down.sql, ...
i18n/                  pt-BR.json, en.json
README.md, CHANGELOG.md, LICENSE
```

The host computes the package SHA-256 at install time and pins it (`plugin_versions.package_sha256`). A mismatch at load time blocks the plugin.

### 4.2 `plugin.yaml` (extension of the manifest in PLUGIN_SYSTEM.md §3)

```yaml
api_version: 2                 # major of the plugin API (semver)
id: acme-crm-sync              # [a-z0-9-], immutable, unique
name: ACME CRM Sync
version: 1.4.0
publisher: ACME Corp
min_webui_version: 0.45.0
license: Apache-2.0

runtime:
  kind: wasm                   # wasm | remote | builtin
  entry: backend/plugin.wasm
  limits:                      # requested by the plugin; the host applies min(requested, configured ceiling)
    memory_mb: 64
    fuel_per_call: 50000000
    timeout_ms: 2000

capabilities:                  # §6; anything not listed here is denied
  - nodes:read
  - kv:rw
  - db:own                     # the plugin's own database (§7.2)
  - events:subscribe
  - events:publish:acme.*
  - email:send
  - http:egress:
      hosts: [api.acme-crm.com]   # mandatory allowlist

events:
  subscribe:
    - { type: node.classified, priority: 100 }
    - { type: report.received, priority: 100, filter: "status == 'failed'" }
  publish: [acme.crm.synced]

contributes:
  slots:                       # §8
    - { slot: node.detail.tabs, id: crm, render: iframe, src: ui/crm.html }
    - { slot: dashboard.widgets, id: crm-status, render: declarative, spec: ui/widget.json }
  menus: [ ... ]               # PLUGIN_SYSTEM.md §4
  api_routes: [ ... ]          # §17.16 (prevails over PLUGIN_SYSTEM.md §9)
  jobs:
    - { id: nightly-sync, cron: "0 3 * * *", handler: on_nightly }
  webhooks:
    - { id: crm-inbound, auth: hmac-sha256, handler: on_crm_webhook }

config_schema: { ... }         # JSON Schema; x-secret fields are encrypted and write-only

migrations: { dir: migrations, target: 3 }
lifecycle: { on_install: install, on_upgrade: upgrade, on_uninstall: uninstall }
telemetry: { declared_pii_fields: [email] }   # LGPD (Brazilian data protection law; §14)
```

Validations at install: unique `id`, supported `api_version`, each `contributes` entry requires the corresponding capability, sanitized strings, icons from an allowlist, namespaced permissions `plugin.<id>.*`, `http:egress.hosts` with no broad wildcard and no link-local/metadata IPs.

### 4.3 Mandatory signing and trusted keys

**Every plugin must be signed, without exception and without an option to turn it off** (there is no `require_signed: false`). A package that is unsigned, has an invalid signature, or is signed by an unknown, expired or revoked key is rejected at install time **and** at load time (startup and before activation). Local development follows the same rule: the developer generates a key pair with `openvox-plugin keygen`, signs with `openvox-plugin sign`, and the administrator adds the public key as trusted (label "dev"). There is no bypass.

**What is signed**: ed25519 over `MANIFEST.sha256` (SHA-256 of every file in the package, including `plugin.yaml`) plus a header `{id, version, api_version, key_id, signed_at}`. This way a file inside the package cannot be swapped, and a valid signature cannot be reused for another `id` or version. The `key_id` is the SHA-256 of the public key (fingerprint).

**Origin of trusted keys**

| Origin | Description | Can be removed? |
|---|---|---|
| `builtin` | OpenVox project keys embedded in the WebUI, for first-party plugins | No; only changes with a WebUI update |
| `admin` | Keys added in the interface (below) | Yes, by whoever has `plugins:trust` |

**Continuous verification**: in addition to install time, the host re-verifies the signature at load time and periodically checks the hash of the files on disk against the manifest, to detect tampering. Mismatch → the plugin goes to `error` (reason `integrity_failed`) and the admin is notified.

**Revocation and expiry**: when a key is revoked or expires, every plugin whose signature comes *only* from it becomes `disabled` (reason `signer_revoked` or `signer_expired`), with data preserved. The admin recovers by installing a version signed by another trusted key. Alert 30 days before expiry.

**Key scope** (optional, reduces the damage of a compromised key): `allowed_plugin_ids` limits which plugins it may sign (default: any).

#### Interface: Plugins → Trusted keys

A dedicated permission, **`plugins:trust`**, separate from `plugins:admin` (separation of duties): whoever has only `plugins:admin` can install only plugins signed by keys that are already trusted and cannot widen the list.

- **List**: label, fingerprint, origin, who added it and when, validity, scope, state (active/revoked/expired) and which installed plugins depend on it.
- **Add by paste or file**: public key (PEM/base64 or `.pub`), label, validity and scope. The UI shows the computed fingerprint.
- **Add during the install flow** ("trust this key"): when uploading a package signed by an unknown key, the installation pauses and shows the fingerprint, publisher, `id`/version and the package's capabilities. To confirm, the administrator types the first 8 characters of the fingerprint, which forces them to compare it with the value received over another channel (mitigates the risk of trust on first use). Only then is the key stored and the installation continues.
- **Revoke** (reason required), **edit** label/validity/scope and **remove** (key with no dependent plugins).
- **Optional two-approver rule** (`plugins.trust.require_second_approver`): the key only takes effect after approval by a second administrator with `plugins:trust`.
- Adding or revoking a key requires **re-authentication** (step-up, §11.3), is audited and emits the event `plugin.trust.key_added` / `key_revoked`.

API (all require `plugins:trust`, except listing, which accepts `plugins:admin`):

```
GET    /api/v1/plugins/trust/keys
POST   /api/v1/plugins/trust/keys                  adds (public_key, label, expires_at, allowed_plugin_ids)
GET    /api/v1/plugins/trust/keys/:key_id
PATCH  /api/v1/plugins/trust/keys/:key_id          label, validity, scope
POST   /api/v1/plugins/trust/keys/:key_id/revoke   {reason}
DELETE /api/v1/plugins/trust/keys/:key_id
POST   /api/v1/plugins/preflight                   uploads the package, returns signature, signer and capabilities without installing
```

## 5. Isolation and security (sandbox)

### 5.1 Backend

- **WASM**: no access to FS, network, high-resolution clock or environment variables. The only channel to the outside world is the *Host API* (§6.3), and every call goes through the **Capability Gate**.
- **Outbound network**: the plugin does not open sockets. `http.fetch` is a host function; it applies the manifest's host allowlist ∩ what the admin approved, blocks private/link-local/metadata IPs (SSRF guard, validated after DNS resolution and on every redirect), and limits body size and timeout.
- **Resources**: fuel per call, memory ceiling per instance, maximum time, per-plugin concurrency with a bulkhead. Exceeded → call aborted, telemetry event and a count toward the circuit breaker.
- **Remote**: mTLS or bearer, timeout, circuit breaker; the host never forwards the user's cookies or `Authorization` (PLUGIN_SYSTEM.md §9).
- **Process**: WASM invocations run in the host process but with no access to host memory; a plugin `trap` becomes a handled error, never a server panic. Host-side panics inside the call are contained (`JoinError` in `tokio::spawn`).

### 5.2 Frontend

| Type | Isolation | When |
|---|---|---|
| `declarative` | No third-party JS; JSON rendered by host components | Recommended default |
| `iframe` | `sandbox="allow-scripts allow-forms"` **without** `allow-same-origin`, distinct origin, CSP `frame-src`/`connect-src` derived from the approved egress, postMessage with handshake and validation of `event.origin`/`source` | Rich third-party UI |
| `module` (Module Federation) | **Same origin and same JS context as the host**: no isolation | Only `trusted` plugins (first-party or marked by the admin), with SRI; off by default (`plugins.allow_trusted_modules: false`) |

Module Federation is on the requested list (on-demand loading, without inflating the bundle), but **it is the only option without a sandbox**; that is why it is restricted to trusted code. For third-party code, the iframe also loads on demand and preserves isolation. A conscious departure from the original brief.

## 6. Permissions (capabilities) and approval

### 6.1 Model

Capability = `<domain>:<action>[:<scope>]`. Examples: `nodes:read`, `facts:read`, `reports:read`, `users:read`, `kv:rw`, `db:own`, `email:send`, `events:subscribe`, `events:publish:acme.*`, `events:intercept:<event>` (high risk, M31), `http:egress`, `secrets:resolve:<prefix>`, `ui:slot:<slot>`, `audit:write`, `auth:provider`, `auth:factor`, `auth:credentials` (receives the password in clear text, critical risk), `users:provider`, `facts:provide`, `facts:read`, `facts:export:external` (high risk), `reports:read`, `reports:provide`, `reports:annotate`, `reports:export:format`, `datasets:read`, `classification:operators`, `classification:membership`, `classification:templates`, `classification:behaviors`, `classification:inject` (high risk), `groups:read`, `groups:write:own`, `api:routes` (serves `api_routes` with the caller's delegated identity, §17.16), `maintenance:purge:<target>` (targets `audit_log`, `report_executions`; critical for `audit_log`, high otherwise) and `maintenance:files:<area>` (areas `puppet_reports`, `log_files`; high), see §17.22.

The **intersection** applies:

```
effective = declared (manifest) ∩ approved (admin with plugins:admin) ∩ policy ceiling (config.yaml: plugins.policy)
```

### 6.2 Approval flow

1. An admin with `plugins:admin` uploads the `.ovxp` (upload, URL or local directory) under "Install". The host verifies the signature (§4.3) **before** showing anything; without a valid signature from a trusted key, the installation is refused (or pauses in the "trust this key" flow, for those who have `plugins:trust`).
2. The screen lists **each capability in plain language**, with a risk level (read/write/outbound network/PII) and the egress hosts.
3. The admin approves **per capability** (can deny optional ones; the plugin declares `optional: true` and must work in a degraded mode).
4. `plugin_grants` is written with who/when. Audited.
5. **An update that adds a capability requires a new approval**; the new version stays pending and the previous one remains active.

### 6.3 Host API (WASM and remote side)

Same surface for both runtimes (WIT for WASM; HTTP with a plugin token for remote, per PLUGIN_SYSTEM.md §8): `nodes.list/get`, `facts.get`, `reports.query`, `kv.get/put/delete`, `db.query/exec` (§7.2), `http.fetch`, `email.send`, `notify.send`, `events.publish`, `secrets.resolve`, `audit.write`, `log.write`, `config.get`. Every function implicitly receives the `(plugin_id, version)` context; the plugin does not choose who owns the data it reads or writes.

### 6.4 Integration with the existing RBAC

Plugins **do not replace** the core RBAC. Permissions to use a contribution (`plugin.<id>.<resource>`) are registered in the RBAC tables on activation and removed on uninstall, never automatically assigned to roles (PLUGIN_SYSTEM.md §11). When the plugin acts *on behalf of* a user, the intersection with that user's RBAC applies (delegated assertion). Background access (jobs, event handlers) uses only the approved capabilities, with no user.

## 7. Lifecycle and storage

### 7.1 States and hooks

```
installed → configured → enabled ⇄ disabled → uninstalled
                       ↘ error (health/circuit breaker)    ↘ update_pending (new version awaiting approval)
```

Lifecycle hooks (exported function of the WASM or endpoint of the remote): `install`, `upgrade(from,to)`, `enable`, `disable`, `uninstall(purge: bool)`. The host calls them; the plugin can only access what its capabilities allow during the hook. Short timeout and execution is recorded.

### 7.2 Plugin storage

Two layers, both accessed **only** via the Host API:

1. **`kv`**: key/value per `plugin_id` with a quota (default 10 MB, 10,000 keys).
2. **`db:own`**: a SQLite database **dedicated to each plugin** (`<data>/plugins/<plugin>.db`). A file boundary, not a `WHERE` clause: one plugin cannot reach another's data, uninstalling is deleting the file, and per-plugin backup/export is trivial.
   - The plugin sends parameterized SQL; the host runs it on that file's connection. Restrictions: no `ATTACH`, no `load_extension`, `PRAGMA trusted_schema=OFF`, a size limit (`max_page_count`) and a per-query duration limit. *Proven in the M18 PoC: `lock_handle()` plus libsqlite3-sys for the authorizer and sqlx's progress handler for the time limit (see PLUGIN_POC_RESULTS.md).*
   - Plugins **never** touch the core tables or the `inventory` DB.

Core data only reaches the plugin through the Host API with the corresponding capability. Node data comes from PuppetDB and today the core RBAC controls who sees it; handlers with no user receive whatever the approved `nodes:read` capability allows (no per-organization scoping, see §18).

### 7.3 Migrations

Instead of Drupal's imperative `hook_update_N`, **declarative migrations**: `migrations/NNNN_name.up.sql` and `.down.sql`, applied by the host to the plugin's `db:own`, with the version in `plugins.schema_version` (Drupal's "schema version = highest N" idea). Transaction, `checksum` per file; failure → rollback and the plugin stays in `error`, with no partial state. Upgrade is only allowed if a complete path exists; downgrade uses the `.down.sql` files. `uninstall(purge: true)` deletes data; `purge: false` retains it for N days (default 30) for reinstallation.

### 7.4 Versioning and updates

- `version` is semver; `api_version` is the host API major. The host supports N and N-1; incompatible ones are installed but stay `disabled` with a reason.
- **Several versions stored, one active** (`plugin_versions` holds the installed ones; `plugins.active_version` points to the one in use). Enables immediate rollback.
- **Update**: manual, batch (admin selects several) or **scheduled** (configurable window), reusing the `*_scheduler.rs` pattern (there is `cron` in `src/services/scheduler.rs`).
- **Rollback**: reactivates the previous version; if there was a migration, runs `.down` (if absent, rollback is blocked and the admin is warned *before* updating).
- An update that adds a capability: pending until approval (§6.2).
- **Local revocation**: the admin can mark a version as revoked (or use a list of blocked hashes in `config.yaml`); the host deactivates it.

### 7.5 Testable guarantees (become acceptance tests)

- Plugin A cannot read plugin B's kv, database, config or logs.
- A plugin without `nodes:read` gets 403 on `nodes.list`; without approved egress, `http.fetch` is denied.
- A plugin that exceeds fuel, memory or time is aborted without affecting the core or other plugins.
- An update that adds a capability does not activate the new version without approval.
- Uninstalling with `purge` removes kv, database, RBAC permissions, jobs, event subscriptions and secrets.

## 8. UI extensibility (slots)

### 8.1 Slots

Slots are named, stable points with a typed **context contract**. They replace the literal array in `frontend/src/components/Layout.tsx` (menu) as the basis of a registry.

| Slot | Context provided | Examples |
|---|---|---|
| `nav.main`, `nav.admin`, `nav.user-menu` | user | menu items (PLUGIN_SYSTEM.md §4.1) |
| `toolbar.global` | user, current route | buttons in the top bar |
| `dashboard.widgets` | period | cards on the Dashboard |
| `node.detail.tabs`, `node.detail.actions` | `certname`, summarized facts | CRM tab on the node |
| `group.detail.panels` | `group_id` | extra panel on the group |
| `user.detail.panels`, `user.detail.actions` | `user_id` | extra panel and buttons in the user panel of the Users page |
| `orchestration.job.panels` | `job_id` | extra panels in the detail of an OpenBolt job (M32, [BOLT_INTEGRATION.md](BOLT_INTEGRATION.md) §10) |
| `report.detail.panels` | `report_hash` | custom analysis |
| `footer.global` | — | footer |
| `settings.sections` | — | plugin config section |
| `profile.security` | user | manage one's own factors (MFA) |
| `admin.auth` | — | authentication policies and providers |
| `node.detail.facts` | `certname` | section with plugin facts (§12) |
| `report.list.columns`, `report.export.actions` | filters | extra columns and export actions |
| `reports.builder.sources` | — | data sources in the report builder |
| `group.rule.editors`, `group.members.columns` | `group_id` | contributed operator editor; member columns (§13) |
| `classification.explain.panels` | `certname` | extra panels in the classification explanation |
| `page` | route `/p/<plugin>/...` | full screen |

The login screen is **not a slot**: it is pre-authentication, so only the host renders it (§11.6).

Each slot has **`order` and `max_items`**; the admin can reorder, hide contributions per slot and set priority between plugins. Hiding is cosmetic (security stays in RBAC/API). Slots are filtered on the server by user permission (`GET /api/v1/plugins/ui/slots?route=...`), without leaking metadata. The slot catalog is versioned and is part of the public plugin API; removing a slot requires a major bump.

### 8.2 Dynamic theme

The frontend today only has a light/dark theme (`frontend/src/stores/themeStore.ts`). Contract for plugins: **design tokens as CSS custom properties** (`--ov-color-primary`, `--ov-font-body`, `--ov-radius`, …) plus light/dark mode.
- `declarative` and `module`: inherit automatically (same DOM, same tokens).
- `iframe`: the host sends the tokens via postMessage in the handshake and on every theme change; the SDK injects them into the iframe's `:root`. A `@openvox/plugin-ui` package offers components that consume the tokens.
- The host only accepts token **values** from the allowed list (no arbitrary CSS coming from a plugin).

Configurable branding (logo, colors, fonts) **does not exist today and is deferred** (§18). The token contract already supports it when it exists: the host simply starts emitting other values.

### 8.3 On-demand loading

Plugins never enter the main bundle. `declarative`: JSON fetched when the slot opens. `iframe`: loaded when the slot mounts, with `loading="lazy"`. `module` (trusted only): `remoteEntry.js` loaded dynamically on first render, with `react`/`react-dom` as shared singletons.

## 9. Communication: event bus, SDK and webhooks

### 9.1 Event bus

Envelope:

```json
{ "id": "01J...", "type": "node.classified", "schema_version": 1,
  "occurred_at": "…", "actor": {"kind":"user|system|plugin","id":"…"},
  "payload": { … }, "correlation_id": "…" }
```

- **Existing base**: `NotificationService` already uses `tokio::sync::broadcast` (`src/services/notification.rs`). It works for in-memory fan-out, but **loses events on restart and does not guarantee delivery**. Proposal: an `event_outbox` (SQLite) written in the same transaction as the state change, and a dispatcher that reads the outbox, delivers and marks. **At-least-once** semantics with idempotent `id`; retry with exponential backoff; dead-letter after N attempts, visible to the admin.
- **Core event catalog** (versioned): `auth.login.success|failure`, `auth.factor.enrolled|removed|failed`, `directory.sync.finished`, `plugin.trust.key_added|key_revoked`, `report.generated`, `plugin.fact.updated|stale`, `classification.changed|degraded`, `group.created|updated|deleted`, `group.membership.changed`, `membership.held`, `user.created|updated|deactivated`, `node.registered|classified|removed`, `report.received`, `deploy.started|finished`, `alert.fired`, `plugin.installed|enabled|disabled|upgraded`.
- **Plugin events**: namespace `<plugin-id>.*`, declared in `events.publish`; other plugins can subscribe if they have the capability. Enables composition between plugins without coupling.
- **Order and priority**: per event, handlers run by `priority` (like module weights in Drupal) and, on a tie, by `plugin_id`. No global ordering guarantee between events.
- **Filter**: a simple expression over the payload (`filter`) evaluated by the host *before* waking the WASM, which saves CPU.

### 9.2 Interceptors (v2, restricted)

*Before/alter* hooks (veto or mutation) are useful but dangerous. **v1 is notify-only.** In v2, only on events explicitly marked `interceptable` (e.g. `before.node.classify`), with a 50 ms timeout, fail-open or fail-closed defined *by the event* (not by the plugin), a maximum of 3 interceptors per event and dedicated telemetry.

### 9.3 SDK

One contract (WIT) → generated SDKs: the `openvox-plugin-sdk` crate (Rust) and the `@openvox/plugin-sdk` package (TypeScript, backend via jco and frontend via postMessage).

```ts
// frontend (iframe)
const ctx = await app.getContext();                // {user, locale, theme, slot, params}
app.showNotification({ level: "success", text: "Synced" });
const nodes = await app.api.fetch("/nodes?limit=20"); // host proxy, user's RBAC, no exposed token
app.navigate("/nodes/web01");
app.on("theme.changed", applyTokens);
```

```rust
// backend (WASM)
#[openvox::handler(event = "node.classified")]
fn on_classified(ev: Event<NodeClassified>, host: &Host) -> Result<()> {
    let node = host.nodes().get(&ev.payload.certname)?;
    host.http().post("https://api.acme-crm.com/nodes", &node)?;   // only if on the allowlist
    host.kv().put("last_sync", now())?;
    Ok(())
}
```

Every SDK function validates input, applies the Capability Gate and produces telemetry and audit records. Schemas and documentation are published in `docs/api/plugins/`.

### 9.4 Webhooks

- **Outbound** (plugin → external): via `http.fetch` with an allowlist (no free egress), or an event subscription with delivery by webhook managed by the host (HMAC-SHA256, retry, dead-letter). *Today the repository only has inbound webhooks (`src/api/code_deploy.rs`), so the outbound engine is new.*
- **Inbound** (external → plugin): `/api/v1/plugins/<id>/webhooks/<hook-id>`, **no session**, but with mandatory `auth: hmac-sha256` (per-plugin secret, generated by the host, rotatable, constant-time comparison, timestamp-based anti-replay window), its own rate limit and a body limit. Resolves open question 1 of the previous doc: routes without a session only exist as a signed webhook or a host `/auth/*` flow.

## 10. Governance and telemetry

### 10.1 Metrics per (plugin, version)

Collected in the host on every invocation, without depending on the plugin:

| Metric | Detail |
|---|---|
| Invocations, errors, traps, timeouts | per handler (event, route, job, hook) |
| Latency | p50/p95/p99 |
| CPU | fuel consumed |
| Memory | peak per instance, average |
| Network | outbound bytes and calls, hosts, failures |
| Storage | kv and size of `db:own` |
| Events | delivered, pending, dead-letter, outbox lag |
| Impact on the core | latency added to requests that go through slots/proxy |

Exposure: a `/metrics` endpoint (Prometheus) with `plugin`, `version` labels, plus an aggregated `plugin_usage_hourly` table for the UI (charts in recharts, already used in the frontend).

### 10.2 Quotas and protection

- Global and per-plugin ceilings (memory, fuel, invocations/min, egress/day, storage). The manifest *requests*; the lower value applies.
- **Circuit breaker**: N failures or overruns in a window → the plugin goes to `error`, extension points are taken out of play, the admin is notified, re-enable attempts with backoff.
- **Kill switch**: the admin disables one plugin or all (`plugins.enabled: false` in `config.yaml`) without deleting data.
- **Performance regression**: alert if the new version worsens p95/errors compared with the previous one (useful right after an update).

### 10.3 Administrator dashboard

An admin page with installed plugins, version, state, health, consumption, top consumers, outdated and revoked versions. It shows aggregates, without payload content.

### 10.4 Logs and audit

- A plugin's `log.write` goes to the structured log with `plugin`, `version`, `correlation_id`; maximum level and rate are limited, **no secrets or declared PII** (redaction).
- Audit (existing `audit_log` table): install, enable, grant capability, update, config, uninstall, secret access, proxied write, login failure via plugin.

## 11. Authentication and identity (MFA, SSO and directories)

Deepens PLUGIN_SYSTEM.md §5 and §6. In case of conflict, this text prevails.

### 11.1 Current state and the problem

- Local login: `POST /api/v1/auth/login` calls `AuthService::authenticate` and **issues a session and tokens immediately** (`src/api/auth.rs`). There is no point between "password correct" and "session issued", so today there is nowhere to fit a second factor.
- SAML: `/saml/login`, `/saml/acs` (`src/api/saml.rs`), with `users.auth_provider` and `users.external_id` (`migrations/20260106000002_saml_auth.sql`).
- There is no MFA, OIDC or LDAP/AD in the code.

Consequence: login must become a **stateful pipeline**, in the host. Plugins come in as pieces of that pipeline, never as its owners.

### 11.2 Three kinds of extension point

| Type | Question it answers | Capability | Examples |
|---|---|---|---|
| **Auth provider** (primary factor) | "Who are you?" | `auth:provider` | LDAP/AD (bind), RADIUS, OIDC, SAML, CAS, client mTLS |
| **Auth factor** (MFA engine) | "Prove it again, with something else" | `auth:factor` | TOTP, WebAuthn/FIDO2, push (Duo, Okta), SMS/e-mail OTP, hardware token, RADIUS challenge |
| **User provider** (directory) | "Who exists and which groups do they belong to?" | `users:provider` | LDAP/AD, SCIM, HR system |

A single plugin can contribute more than one type (the LDAP/AD plugin is an authentication provider by bind **and** a directory).

### 11.3 Authentication pipeline, MFA and step-up

```mermaid
sequenceDiagram
  participant C as Client
  participant H as Host
  participant P as Provider (plugin)
  participant F as Factor (plugin)
  C->>H: POST /auth/login (or SSO redirect)
  H->>P: authenticate / begin+complete
  P-->>H: ExternalIdentity (or Denied)
  H->>H: resolve user by (provider_id, external_id), JIT, groups→roles
  H->>H: policy: required factors vs. user's factors
  alt policy satisfied (e.g. IdP already asserted MFA)
    H-->>C: 200 session (JWT with amr/acr)
  else missing factor
    H-->>C: 202 {challenge_id, factors[]}
    C->>H: POST /auth/challenge/:id/begin (chosen factor)
    H->>F: begin_challenge
    C->>H: POST /auth/challenge/:id/verify {response}
    H->>F: verify
    F-->>H: Verified{amr} | Failed | Pending
    H-->>C: 200 session (new, with updated amr)
  end
```

Pipeline rules:

1. **The plugin authenticates and verifies; the host decides and issues the session.** A provider returns `ExternalIdentity`; a factor returns `Verified`/`Failed`. No plugin mints a token or assigns a role that the admin has not mapped.
2. **Challenge** (`auth_challenges`): opaque, single-use, short TTL (5 min), bound to the already-validated primary identity and to an IP/User-Agent hash. There can be several rounds (e.g. password → TOTP → push approval). No session until the policy is satisfied.
3. **Policy** (`auth_policies`): the admin defines when to require which factors, by role, external group, originating provider, originating network or new device. The policy computes the required level; the user chooses among the factors they have enrolled.
4. **`amr` and `acr` in the session**: the JWT now carries the methods used (`pwd`, `otp`, `hwk`, `fed`, …) and a level (`acr`). Each new step produces a **new session** (prevents fixation).
5. **Step-up**: sensitive endpoints (managing users, roles, plugins, trusted keys, secrets) declare a minimum `acr`. If the session does not have it, the response is `401 step_up_required` with the requested level, and the UI opens a challenge without dropping the session.
6. **Compatibility**: with no MFA policy, `POST /auth/login` keeps returning `200` with a session, as today. `202` only appears when a policy requires a factor.
7. **Fail closed**: an unavailable factor or provider, a malformed response, an invalid signature or a timeout equals `Denied`. If the policy requires a factor whose plugin is down, login is denied, except through the emergency path below.
8. **Emergency path (break-glass)**: the `local` provider and the local admin cannot be disabled by a plugin. That admin has TOTP and sealed recovery codes, and every use is audited with an alert.

**Built-in factors** (first-party, to prove the abstraction): TOTP (RFC 6238, ±1 step window, each step accepted **only once**), recovery codes (hashed with argon2, which is already among the dependencies) and WebAuthn/FIDO2. Third-party factors (Duo, RADIUS, SMS) come as plugins.

**Who stores the enrollment data** (TOTP seed, WebAuthn credential): the host, in `user_factors.data_encrypted`, encrypted with the service already used for backups. The plugin receives this data **only during the challenge of the user in question** and can return a new state (counter, `sign_count`), which the host writes atomically. Factors that keep state externally (push, RADIUS) use `external` mode: the host stores only a reference.

### 11.4 SSO (redirect flows)

- The plugin implements the protocol (OIDC authorization code with PKCE, SAML, CAS); the **host controls the edge**: fixed `redirect_uri` `/api/v1/auth/providers/:id/callback`, generation and custody of `state`/`nonce` in `auth_flow_state` (single-use, 10 min), binding to the browser via cookie (prevents *login CSRF*), and a `return_to` allowlist (prevents *open redirect*). No plugin registers its own callback route.
- ID token validation in the plugin: `iss`, `aud`, `exp`, `nonce`, signature via JWKS with caching and rotation.
- **Account linking by `(provider_id, external_id)`**, never by e-mail alone. `email_verified` is only accepted if the admin marked the IdP as authoritative.
- **MFA asserted by the IdP**: if the provider is marked `asserts_mfa: true` by the admin and the IdP's `amr`/`acr` meets the policy, the host does not ask for a second factor. Avoids asking for MFA twice (open question 11).
- Logout: ends the local session and, when the IdP supports it, performs *single logout*/*back-channel logout*, mapping `sid` to the host session.
- The current SAML becomes a built-in provider (`saml_auth.rs`); OIDC is born built-in; other protocols come from plugins.

### 11.5 Directories: LDAP and Active Directory

**Where it runs.** LDAP is TCP, not HTTP, and the WASM sandbox only has `http.fetch`. Therefore:

| Option | Assessment |
|---|---|
| **Built-in LDAP/AD provider in Rust** (`ldap3` crate, Cargo feature `ldap`) | **Recommended for v1**: it is the most common use case, runs under the same traits and the same pipeline, without widening the sandbox surface |
| `remote` plugin (own process, any language) | For third-party directories or unusual protocols; already supported |
| `net:connect` capability in WASM (TCP+TLS with a host:port allowlist) | Possible later; widens the sandbox surface (open question 9) |

**Configuration** (per directory, coming from `config_schema`, secrets via `secret://`): servers (several, with failover), `ldaps://` or StartTLS with **mandatory certificate validation** and a configurable CA (plain `ldap://` only on `localhost`); service account (bind DN + password); `base_dn`; user filter (`(sAMAccountName={u})`, `(userPrincipalName={u})` or `(uid={u})`); attribute mapping (name, e-mail, display name); group search; timeouts and connection pool.

**Bind authentication (search-then-bind)**: the service account looks up the user's DN; the plugin attempts a *bind* with that DN and the supplied password; success returns `ExternalIdentity` with `groups`.

**Active Directory, specific points**
- **Stable identifier**: `objectGUID` as `external_id`. `sAMAccountName`, UPN and DN change when someone is renamed or moved. (OpenLDAP uses `entryUUID`; 389-ds, `nsUniqueId`.)
- **Nested groups**: query with the `LDAP_MATCHING_RULE_IN_CHAIN` rule (`1.2.840.113556.1.4.1941`) or read `tokenGroups`, instead of following `memberOf` recursively.
- **Disabled, expired or locked account**: `userAccountControl` (bit `ACCOUNTDISABLE`), `accountExpires`, `lockoutTime`. Such an account never authenticates, and on sync it is deactivated.
- **Multi-domain forest**: Global Catalog (3268/3269) or one directory configured per domain; referrals off by default.
- **Paging** (RFC 2696) for more than 1000 results.
- Accept `user`, `user@domain` and `DOMAIN\user`.

**LDAP security pitfalls, handled explicitly**
- **Filter injection**: all user input is escaped per RFC 4515 (filters) and RFC 4514 (DNs). Never concatenate `{u}` without escaping.
- **Bind with an empty password**: many servers treat a *bind* with an empty password as a successful anonymous bind. An empty password is rejected **before** talking to the server, and an anonymous *bind* never counts as authentication.
- **User enumeration**: a nonexistent user and a wrong password produce the same response and similar timing (dummy bind when the user does not exist).
- Password never in logs, errors or telemetry.

**Directory usage modes** (per directory, configured by the admin):
- **Lookup**: search for users and groups on the Users/Roles screens, to pre-provision or map groups to roles.
- **JIT**: the user is created on the first successful login.
- **Scheduled sync**: a job following the `*_scheduler.rs` pattern reconciles users and groups (incremental by `uSNChanged`/DirSync when available). A user removed or disabled in the directory is **deactivated, not deleted**, and their sessions and API keys are revoked. Each run writes `directory_sync_runs` and emits `directory.sync.finished`.
- **Group → role mapping** (`auth_role_mappings`) by the group's DN, SID or `objectGUID`, re-evaluated on every login and every sync. A role the admin has not mapped is never granted.
- Users managed by a directory have the identity fields read-only in the UI.

### 11.6 Interface

- **The login screen belongs to the host only.** It is pre-authentication, so no third-party JS runs on it. The host builds it from descriptors: `GET /api/v1/auth/providers` (public) returns providers and, per factor, the schema of the fields (user, password, OTP code) that the host renders. Redirects (SSO) and the WebAuthn client code (`navigator.credentials`) are also the host's; the plugin supplies the options (JSON) and verifies the response.
- **Factor enrollment and management** (slot `profile.security`): the user registers TOTP (QR code generated by the host), a security key, sees recovery codes **only once**, removes factors (requires step-up).
- **Admin** (slot `admin.auth`): providers, MFA policies, group mapping, directories (connection test, manual sync run, history), and resetting a user's factor (audited, requires step-up).
- **WebAuthn behind a proxy**: the RP ID and allowed origins are explicit host configuration (open question 12).

### 11.7 Manifest and contracts

```yaml
capabilities: [auth:provider, auth:factor, users:provider, "secrets:resolve:ldap/*"]
contributes:
  auth_providers:
    - { id: corp-oidc, kind: redirect, label: "Sign in with SSO", icon: KeyRound, asserts_mfa: false }
    - { id: corp-ad,   kind: credentials, label: "Corporate account",
        fields: [username, password] }
  auth_factors:
    - { id: push, kind: push, label: "Approve on your phone", enrollment: external }
    - { id: totp, kind: otp,  label: "Authenticator app",   enrollment: host-managed }
  user_providers:
    - { id: corp-ad-dir, modes: [lookup, jit, sync], paging: true }
```

```rust
#[async_trait]
pub trait AuthFactor: Send + Sync {
    fn descriptor(&self) -> FactorDescriptor;
    /// Returns provisioning data (TOTP QR URI, WebAuthn creation options).
    async fn begin_enroll(&self, ctx: &EnrollContext) -> Result<EnrollStart, FactorError>;
    /// Validates the response and returns the opaque record that the host stores encrypted.
    async fn complete_enroll(&self, ctx: &EnrollContext, resp: Value) -> Result<EnrollRecord, FactorError>;
    /// Triggers the challenge (sends push, generates WebAuthn assertion options).
    async fn begin_challenge(&self, ctx: &ChallengeContext) -> Result<ChallengeStart, FactorError>;
    async fn verify(&self, ctx: &ChallengeContext, resp: Value) -> Result<FactorOutcome, FactorError>;
}

pub enum FactorOutcome {
    Verified { amr: String, new_state: Option<Vec<u8>> },  // new_state: HOTP counter, sign_count
    Failed   { retryable: bool },
    Pending,                                               // push not yet answered
}
```

`AuthProvider` and `UserProvider` follow PLUGIN_SYSTEM.md §5 and §6, with two changes: `AuthOutcome::MfaRequired` is removed (the host pipeline takes over), and `ExternalIdentity` gains the `acr`/`amr` asserted by the IdP and the list of groups with a stable identifier. In the `remote` runtime, the endpoints gain `/auth/factor/{begin_enroll,complete_enroll,begin_challenge,verify}`.

### 11.8 API

```
GET    /api/v1/auth/providers                        (public) providers and field schemas
POST   /api/v1/auth/login                            200 session | 202 {challenge_id, factors[]}
GET    /api/v1/auth/providers/:id/begin              starts SSO flow
GET    /api/v1/auth/providers/:id/callback           IdP return (host route)
POST   /api/v1/auth/challenge/:id/begin              {factor_id}
POST   /api/v1/auth/challenge/:id/verify             {response}
GET    /api/v1/users/me/factors
POST   /api/v1/users/me/factors/:factor_id/enroll/begin | /complete
DELETE /api/v1/users/me/factors/:id                  requires step-up
POST   /api/v1/users/:id/factors/reset               admin, requires step-up, audited
GET/PUT /api/v1/auth/policies                        admin
GET/PUT /api/v1/auth/providers/:id/role-mappings     admin
GET/PUT /api/v1/directories/:id                      admin
POST   /api/v1/directories/:id/test | /sync          admin
```

### 11.9 Specific security requirements

- **A plugin that receives a password in clear text** (`auth:credentials`) is the most dangerous point of the platform, because it could exfiltrate credentials. Mitigations: capability flagged as critical risk at approval; the host **forbids combining it with `http:egress`** for any host other than the declared IdP's; in the `remote` runtime it only talks to the `base_url`; prefer redirect flows; for LDAP/AD, use the built-in provider.
- Rate limit and lockout per user and per IP also on the challenge endpoints (`middleware/rate_limit.rs`, `governor`), constant-time comparison, responses without user enumeration.
- Failed factor attempts count toward account lockout; recovery codes are single-use and stored only as hashes.
- Deactivating or removing a user in the directory revokes sessions and API keys immediately.
- **Audit** (reuses `audit_logs`): every login attempt by a plugin, every factor enrollment/removal/reset, every challenge issued and verified, group-mapping decisions, break-glass use and sync runs. Never the value of the password, OTP or seed.
- Authentication plugins follow the mandatory signing rule (§4.3) and **cannot** be marked `trusted` to run as a module in the browser.
- **LGPD**: the descriptor declares which personal data each provider receives and returns; the admin sees it at install.

## 12. Report and fact extension

### 12.1 Current state

- **Facts**: the values reported by agents live in PuppetDB (`GET /api/v1/facts`, `/facts/names`, `/facts/paths`, `src/api/facts.rs`). Classification receives the facts reassembled into nested JSON by `build_classification_facts` (`src/services/classification.rs`). Separately, `FacterService` (`src/services/facter.rs`) generates **external facts** from *templates* (`FactTemplate`, static values, coming from classification or from other facts) and exports them to the agents at `/api/v1/facter/export/:certname`.
- **Reports**: there are two worlds. (a) Puppet run reports, read from PuppetDB (`/api/v1/reports`, events, daily/hourly summaries). (b) Analytical reports, generated by `ReportingService` (`src/services/reporting.rs`) from a closed `ReportType` enum (`node_health`, `compliance`, `change_tracking`, `drift_detection`, `custom`) and exported in formats that are also closed (`OutputFormat`: csv, pdf, …) (`src/models/analytics.rs`). Types and formats are core code; one cannot be added without changing the binary. I did not go into the generation routes in `src/api/analytics.rs` here.

This section opens up both enums and the fact layer to plugins, without letting the plugin write to PuppetDB or to the core tables.

### 12.2 Plugin facts

Three ways to add facts, with very different risks:

| Type | What it does | Who consumes it | Risk |
|---|---|---|---|
| **Fact provider** (derived) | Computes per-node facts from an external source (CMDB, CVE feed, licenses) | UI, queries, reports and, if enabled, classification rules | Medium (can change classification) |
| **Exportable external fact** | Delivers the facts to **Puppet agents** through the `facts.d` mechanism (`/facter/export/:certname`) | Puppet catalogs and manifests | **High** (influences what runs on the infrastructure) |
| **Fact template** | The plugin supplies ready-made `FactTemplate`s to `FacterService` (new variant `FactValueSource::Plugin{plugin_id, fact_id}`) | Same as above | High |

**Mandatory namespace.** Every plugin fact is named `<namespace>.<name>` (e.g. `acme_cmdb.owner`), where `namespace` is declared in the manifest and unique. A plugin fact **never overwrites** a Facter/PuppetDB fact: if the name collides with one reported by an agent, the agent's wins and the conflict shows up on the plugin's screen.

**Data model and storage.** Values live in a host table, `plugin_facts(plugin_id, certname, name, value_json, computed_at, expires_at)`, written only through the Host API. The plugin does **not** send facts to PuppetDB (PuppetDB remains the source of truth for what the agent reports; see open question 13).

**Retrieval modes**
- `push`: the plugin computes on an event or a scheduled job and calls `facts.put(certname, {name: value})`. It can only write to its own namespace.
- `pull`: the host calls the `resolve(certname, names[])` handler on demand, with a short timeout (default 2 s), cache per `ttl_s` and a *bulkhead*. Failure or timeout becomes "fact missing/stale", **never** an error in `/nodes` or in the listing.

**Schema and validation.** Each fact declares `type` (`string`, `integer`, `float`, `bool`, `list`, `object`), description, optional `enum`, `ttl_s` and `sensitivity` (`none` or `pii`; **`secret` is forbidden**: facts are visible to every catalog and to many people). The host validates each value against the schema, with limits of 16 KB per value and 200 facts per node and plugin, and rejects what does not fit.

**Integration with the rest of the system**
- The catalogs (`/facts/names`, `/facts/paths`) and the node view now show a **merged** PuppetDB ∪ plugin view, with a `source` field (`puppetdb` or `plugin:<id>`) and a badge in the UI.
- `usable_in_rules` (default `false`): only facts the admin enables can be used in classification rules. `build_classification_facts` receives the enabled plugin facts, with `computed_at`.
- `exportable` (default `false`): only facts the admin enables enter `/facter/export`.
- Each fact can declare `requires` (RBAC permission to see it); the API filters the response.

**Classification and plugin facts (sensitive point).** A plugin fact can change a node's environment and classes. Therefore:
1. The rule that uses it shows a "depends on plugin" warning on the group screen.
2. Data older than `max_stale` counts as **missing**; a missing fact does not match the rule (behavior already used for absent facts).
3. Option `classification.freeze_on_provider_failure`: with the provider unavailable, the node keeps its last classification instead of being reclassified for lack of data.
4. Every classification change caused by a plugin fact is audited, with the responsible fact and value.

**Export to agents.** Enabling `exportable` requires the `facts:export:external` capability (high risk, highlighted at approval), per-fact confirmation, a **preview** of the values per node before activating, an audit trail and a size limit. Values are plain JSON, with no control characters.

### 12.3 Plugin reports

**a. New report types.** The `ReportType` enum gains the variant `Plugin { plugin_id, type_id }` (textual id `plugin:<id>:<type>`). The plugin declares parameters (JSON Schema, which the host renders as a form) and a handler `generate(params, ctx) -> ReportResult`. Data arrives through the Host API (`reports.query`, `nodes.list`, `facts.get`, `datasets.query`); the plugin does not access the database. Scheduling, saved reports, history and retention are the core's, with the new type.

The result is **structured**, not HTML: typed sections (`table`, `chart`, `kpi`, `text`) that the host renders and exports uniformly (same principle as declarative pages, §8). Execution as a background job, with fuel, memory, time and a row limit (default 100,000), with chunked delivery (`ctx.emit_rows`) for large volumes.

**b. New export formats.** The plugin declares `export_formats` (xlsx, SARIF, PDF with its own template, JSON for BI) and a handler `render(result, options) -> {bytes, content_type, filename}`. The host only accepts content types from an allowlist, enforces a size limit and always responds with `Content-Disposition: attachment` and `X-Content-Type-Options: nosniff`, never inline, so that an export does not become an XSS vector.

**c. Annotations on Puppet reports.** PuppetDB reports are immutable. A plugin with the `report.received` event can write **annotations** to `report_annotations(report_hash, plugin_id, key, value_json, severity, created_at)`: risk score, ticket link, compliance control. They appear in extra list columns (`report.list.columns`, sortable and filterable if declared) and in detail panels (`report.detail.panels`). The annotation does not alter the original report.

**d. Data sources.** A plugin can register a *dataset* with a schema (e.g. "CVE per node"), queryable by the `custom` report builder and by other plugins (capability `datasets:read`).

**e. Events.** `report.generated` (type, parameters, duration, who requested it), `plugin.fact.updated` (batch per node, not one event per fact) and `plugin.fact.stale`, so that other plugins and alerts can react.

### 12.4 Manifest

```yaml
capabilities:
  - facts:provide                  # declares its own facts (namespace mandatory)
  - facts:read
  - facts:export:external          # optional, high risk
  - reports:read
  - reports:provide                # new report types
  - reports:annotate
  - reports:export:format
  - datasets:read

contributes:
  facts:
    namespace: acme_cmdb
    mode: push                     # push | pull
    ttl_s: 3600
    max_stale_s: 86400
    items:
      - { name: owner,       type: string,  sensitivity: none, description: "Asset owner in the CMDB" }
      - { name: criticality, type: integer, enum: [1, 2, 3, 4],
          usable_in_rules: true, exportable: true,
          requires: { resource: plugin.acme-cmdb.facts, action: read } }
    handler: resolve_facts         # pull mode only
  report_types:
    - id: asset-compliance
      label: Asset compliance
      params_schema: { type: object, properties: { since: { type: string, format: date } } }
      handler: generate_asset_compliance
      schedulable: true
      requires: { resource: plugin.acme-cmdb.reports, action: read }
  export_formats:
    - { id: xlsx, label: Excel, content_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        extension: xlsx, handler: render_xlsx }
  report_annotations:
    - { key: risk_score, type: integer, label: Risk, show_in: [list_column, detail_panel],
        sortable: true, filterable: true }
  datasets:
    - { id: assets, schema: { ... } }
```

Contract (WIT/Rust):

```rust
pub trait FactProvider {
    /// pull mode: resolves facts for a node
    fn resolve(&self, req: FactRequest) -> Result<FactBatch, ProviderError>;
}
pub trait ReportProvider {
    fn generate(&self, ctx: &ReportContext, params: Value) -> Result<ReportResult, ReportError>;
    fn render(&self, format_id: &str, result: &ReportResult, opts: Value) -> Result<RenderedFile, ReportError>;
}
```

### 12.5 Added Host API

| Call | Capability | Note |
|---|---|---|
| `facts.put(certname, map)` | `facts:provide` | own namespace only; validates schema and limits |
| `facts.get(certname, names?)` | `facts:read` | facts from other namespaces require each fact's `requires` permission |
| `reports.query(filter)` | `reports:read` | same surface as the report endpoints |
| `reports.annotate(report_hash, key, value)` | `reports:annotate` | declared keys only |
| `datasets.query(id, filter)` | `datasets:read` | paginated |
| `ctx.emit_rows(chunk)` | `reports:provide` | chunked delivery |

### 12.6 API and UI

```
GET  /api/v1/facts?source=plugin:acme-cmdb               filter by source
GET  /api/v1/nodes/:certname/facts                        merged view, with `source` and `computed_at`
GET  /api/v1/plugins/:id/facts                            catalog, state, last run, failures
PUT  /api/v1/plugins/:id/facts/:name/settings             admin: usable_in_rules, exportable
GET  /api/v1/plugins/:id/facts/:name/preview?limit=50     values per node before enabling
GET  /api/v1/analytics/report-types                       core + plugin types (exact route to be confirmed in src/api/analytics.rs)
GET  /api/v1/reports/:hash/annotations
PUT  /api/v1/plugins/host/facts/:certname                 Host API (plugin token)
```

New slots: `node.detail.facts` (dedicated section for plugin facts), `report.list.columns`, `report.detail.panels`, `report.export.actions`, `reports.builder.sources`.

### 12.7 Security and performance

- **Namespace and no overwriting**: no plugin alters core facts or another plugin's facts. Name collisions are rejected at install.
- **Facts go to agents only with explicit approval** per fact, preview and audit. Facts never carry secrets (`sensitivity: secret` is refused in the manifest).
- **Protected classification**: opt-in per fact, warning on rules, `max_stale`, freezing on provider failure and auditing of every change caused by a plugin.
- **Reports under limits**: async job with fuel/memory/time/rows; result stored in the host with retention and RBAC; the plugin only reads what its capabilities allow; export with a type allowlist, maximum size, `attachment` and `nosniff`; text sections rendered by the host, no raw HTML.
- **Performance**: batched fact writes, *pull* with cache and *bulkhead*, a circuit breaker that marks facts as stale instead of blocking `/nodes`; per-plugin quotas (facts per node, total bytes, simultaneous reports) and telemetry per handler (§10).
- **Uninstall**: `purge` removes the plugin's `plugin_facts` and annotations; saved reports of the plugin's types become `unavailable` (read-only, retained for N days) instead of being deleted; removed facts stop appearing in the export to agents immediately.
- **LGPD**: `sensitivity: pii` is shown at approval, and those facts stay out of exports unless the admin authorizes.
- **Audit**: fact/report installation, enabling `exportable`/`usable_in_rules`, plugin report generation, export, classification change caused by a plugin fact.

## 13. Advanced classification and dynamic groups

### 13.1 Current state

The engine is in `src/services/classification.rs`, with models in `src/models/group.rs` and `src/models/classification.rs`.

- Groups form a **tree** (`parent_id`). Evaluation proceeds breadth-first from the roots, and **a child is only evaluated if the parent matched** (pinned nodes, `pinned_nodes`, bypass this and pull the ancestors in as `Inherited`).
- A rule is **flat**: `fact_path` + `operator` (`=`, `!=`, `~`, `!~`, `>`, `>=`, `<`, `<=`, …) + literal `value`. A group combines its rules only with `All` (AND) or `Any` (OR) (`RuleMatchType`). No nesting, no negation of rule groups, no comparing one fact with another, no functions.
- Groups can have `match_all_nodes`, `environment` (filter) or be `is_environment_group` (assigns an environment).
- Result: classes and variables **merged from root to leaf** (`merge_classes`, `merge_parameters`), the leaf's environment prevails, and `conflict_error` when the node matches groups from different organizations.
- The input is the facts reassembled by `build_classification_facts`. The result feeds `GET /api/v1/nodes/:certname/classification`, which Puppet queries as an ENC (that is, a **hot path with high impact**: wrong classification becomes wrong configuration in production).

Relevant limitations: membership only by static rule or pinning; implicit ordering between sibling groups; a single merge strategy; no external data or time window; no explanation of *why* a node landed in a group.

### 13.2 The staged pipeline, with extension points

```mermaid
flowchart LR
  A[1. Facts: PuppetDB + plugin facts §12] --> B[2. Candidates: static + dynamic + generated groups]
  B --> C[3. Rule and expression evaluation]
  C --> D[4. Group membership and behavior]
  D --> E[5. Merge of classes, variables, environment]
  E --> F[6. Post-merge transformers]
  F --> G[Result + provenance]
```

| Stage | Plugin extension | Nature |
|---|---|---|
| 1 Facts | Fact providers (§12) | Outside the hot path (push/cache) |
| 2 Candidates | Membership providers (dynamic groups), generated group templates | Asynchronous, materialized |
| 3 Evaluation | Pure **operators** and **functions** for rules and expressions | Pure, on the hot path |
| 4 Behavior | **Group policies** (priority, exclusivity, inheritance, window, canary) | Pure, on the hot path |
| 5 Merge | Per-key **merge strategies** | Pure, on the hot path |
| 6 Transformation | Injection of classes/variables into the plugin's own namespace | Pure; high-risk capability |

**Central principle: the hot path is pure and deterministic.** No network, state or clock inside a node's evaluation. Anything that needs I/O (querying the CMDB, AD, CVE feed) happens **beforehand**, as a fact provider (§12) or a membership provider, and reaches the classifier as already materialized, cached data. This keeps classification fast (target: p95 under 50 ms per node, plugin budget of 20 ms), reproducible and explainable, and prevents a slow external service from taking down the ENC.

### 13.3 Dynamic grouping rules

**a. Composite expressions.** Besides the flat rule, a group can have an `expression`: a boolean tree (`all`, `any`, `not`, nestable) over values and functions.

```json
{ "all": [
    { "fact": "os.family", "op": "=", "value": "RedHat" },
    { "any": [
        { "fn": "semver_gte", "args": [{ "fact": "os.release.full" }, "9.0"] },
        { "fn": "in_cidr",   "args": [{ "fact": "networking.ip" }, "10.20.0.0/16"] } ] },
    { "not": { "fact": "virtual", "op": "=", "value": "physical" } },
    { "op": ">", "left": { "fact": "memory.system.total_bytes" }, "right": { "fact": "acme_cmdb.min_memory" } },
    { "fn": "percentage", "args": [{ "fact": "certname" }, 10, "ring-1"] }
] }
```

- **Compares fact with fact**, uses functions (`lower`, `len`, `semver_gte`, `in_cidr`, `exists`, `percentage`) and lists (`in`).
- Evaluated by a **host interpreter, in Rust, not Turing-complete and bounded** (depth, number of nodes, size). Recommendation: a subset of **CEL** (Common Expression Language), with a canonical JSON form for the API and UI; the alternative is our own AST. Plugins **extend** the vocabulary (pure operators and functions in WASM), they do not replace the evaluator.
- `percentage(certname, n, salt)` is a stable hash: the same node always lands in the same ring, useful for **canary and wave rollouts**.
- `now` is an input **supplied by the host** (minute granularity), which allows time windows without making evaluation impure.
- **Compatibility**: `rules` keep working as today and are translated internally into the same AST. If a group has both `rules` and `expression`, both apply in AND. The UI editor shows the flat rule as a simple case of the expression.

**b. Dynamic groups (materialized).** Group `kind: dynamic`: the member list comes from a plugin **membership provider** (e.g. "nodes with an open critical CVE", "assets flagged as critical in the CMDB", "machines in the Servers OU in AD"). The provider runs on a schedule or event (the `*_scheduler.rs` pattern) and **writes the result** to the host (`membership.replace` or `add`/`remove`). The classifier only queries the materialized table, with no I/O.
- Each member has `computed_at`/`expires_at`. `on_stale` policy: `keep` (keeps the last one), `drop` or `freeze`. Default: `keep` until `max_stale`, then `drop` with an alert.
- **Churn guard**: if an update would add or remove more than X% of the members (default 20%), it is **held** and requires admin approval. Protects the fleet from a faulty provider that reclassifies everything at once.
- Limits: maximum members per group, update rate limit.

**c. Template-generated groups.** "One group for each value of fact X" (`group_by: fact('datacenter')`): the host creates, updates and removes groups as values appear or disappear, with `parent`, classes and parameterized variables (`{{key}}`). Generated groups are marked and read-only, with a per-template limit (default 100) and creation subject to approval when the template comes from a plugin.

**d. External facts in rules.** Any plugin fact with `usable_in_rules` (§12.2) enters expressions and flat rules like an ordinary fact.

### 13.4 Tuning group behavior

Today the behavior is fixed in code. It becomes a set of **per-group policies** (`behavior`), with defaults equal to the current ones and alternative values from the core or from plugins:

| Policy | Default (current behavior) | Alternatives |
|---|---|---|
| `inheritance` | child is only evaluated if the parent matched; classes inherited from the root | `independent` (child matches without the parent), `block` (cuts class/variable inheritance), `select` (inherits only listed keys) |
| `priority` | implicit | integer per group; ties broken by name |
| `exclusive_set` | does not exist | mutually exclusive siblings: the highest priority wins |
| `match_mode` | `All`/`Any` | `n_of(k)`, `weighted(threshold)`, `expression` |
| `merge` (per key) | deep merge, leaf wins | `unique_list`, `union`, `fail_on_conflict`, `by_priority`, plugin strategy |
| `environment` | leaf wins | `strict` (conflict is an error), `most_specific` |
| `lifecycle` | always active | `active_window`, `expires_at`, `sticky` (hysteresis: node stays for N hours after it stops matching, avoids flapping) |
| `on_conflict` | error between organizations | `error`, `first`, `priority` |
| `events` | — | `on_enter`/`on_leave` emit `group.membership.changed` (notification only) |

Plugins can provide **new policies** (`group_behaviors`, e.g. a `canary` with rings) and **new merge strategies**, always as pure functions over a read-only view of the group and the node.

**Backward compatibility**: the default set reproduces the current engine. The migration is **additive** (new columns with defaults), and the scenarios in `tests/features/node_classification.feature` must pass unchanged before any new policy is enabled.

### 13.5 Manifest

```yaml
capabilities:
  - classification:operators          # pure operators and functions for rules/expressions
  - classification:membership         # feeds dynamic groups
  - classification:templates          # creates generated groups
  - classification:behaviors          # group policies and merge strategies
  - classification:inject             # high risk: adds classes/variables to the result
  - groups:read
  - groups:write:own                  # only groups created by the plugin itself

contributes:
  classification:
    functions:
      - { id: semver_gte, args: [string, string], returns: bool, handler: fn_semver_gte }
    operators:
      - { id: cidr_contains, symbol: "cidr", arg_types: [string, string], handler: op_cidr }
    membership_providers:
      - id: cmdb-critical
        label: Critical CMDB assets
        refresh: { cron: "*/15 * * * *" }
        max_stale_s: 3600
        on_stale: keep
        churn_limit_pct: 20
        params_schema: { type: object, properties: { tag: { type: string } } }
        handler: members_cmdb_critical
    group_templates:
      - { id: by-datacenter, group_by: "fact('datacenter')", max_groups: 100, requires_approval: true }
    merge_strategies: [ { id: unique_list, handler: merge_unique_list } ]
    group_behaviors:  [ { id: canary, params_schema: { ... }, handler: behavior_canary } ]
    transformers:     [ { id: compliance-vars, namespace: acme, stage: post_merge, handler: add_vars } ]
```

Contract (WIT/Rust). The evaluation functions are **pure** (no I/O Host API) and run with minimal fuel; only the membership provider has access to the Host API:

```rust
pub trait ClassificationFunction { fn call(&self, id: &str, args: &[Value]) -> Result<Value, EvalError>; }   // pure
pub trait MergeStrategy          { fn merge(&self, key: &str, current: &Value, incoming: &Value, cx: &MergeCx) -> Result<Value, EvalError>; } // pure
pub trait GroupBehavior          { fn adjust(&self, group: &GroupView, node: &NodeView) -> Decision; }                                       // pure
pub trait MembershipProvider     { fn refresh(&self, cx: &RefreshCx, group_id: &str, params: Value) -> Result<MembershipBatch, ProviderError>; } // with Host API
```

### 13.6 Host API, events and provenance

| Call | Capability | Note |
|---|---|---|
| `groups.list/get` | `groups:read` | read-only |
| `groups.create/update/delete` | `groups:write:own` | only groups whose `owner_plugin_id` equals the plugin's; never user groups or other plugins' groups |
| `membership.replace/add/remove(group_id, certnames)` | `classification:membership` | subject to the churn guard |
| `classification.explain(certname)` | `groups:read` | read-only, for diagnostics |

Events (notify-only): `classification.changed` (before/after and cause), `group.membership.changed`, `group.created|updated|deleted`, `classification.degraded`, `membership.held` (update held by the churn guard).

**Provenance**: each class, variable and the result's environment keep their **origin** (group, rule/expression, plugin, merge strategy). The response `GET /api/v1/nodes/:certname/classification?explain=true` brings, per group, the reason for the match (including the expression trace with the evaluated values), the origin of each value, each plugin's latencies and the `degraded` markers. This is what makes it acceptable to have plugins in the classification path.

### 13.7 API and UI

```
GET/POST/PUT /api/v1/groups                       (existing) gains kind, priority, expression, behavior
GET  /api/v1/groups/:id/members                   static + dynamic, with `source` and `computed_at`
POST /api/v1/groups/:id/preview                   {expression|rules|behavior} -> nodes that enter and leave (dry-run)
GET  /api/v1/classification/functions|operators|behaviors|merge-strategies    catalog (core + plugins) with schemas
GET  /api/v1/plugins/:id/classification           providers, last update, held updates
POST /api/v1/groups/:id/membership/approve-held   approves a held update
GET  /api/v1/nodes/:certname/classification?explain=true
PUT  /api/v1/plugins/host/membership/:group_id    Host API
```

The existing routes (`/groups/:id/rules`, `/groups/:id/pinned`, etc.) do not change. New slots: `group.detail.panels`, `group.rule.editors` (visual editor for a contributed operator/rule type), `group.members.columns`, `classification.explain.panels`. The group editor gains an expression builder with a mandatory **impact preview** (how many nodes enter and leave) before saving changes to groups that affect many nodes.

### 13.8 Security, operation and performance

- **High impact**: classification defines what Puppet applies. Therefore (1) pure, deterministic evaluation, (2) plugins only extend the vocabulary, not the control flow, (3) a rule change involving a plugin goes through preview and audit.
- **Safe degradation**: results cached with a version key (facts, groups, plugin versions), invalidated by event. Slow or failing plugin → per-group policy: `freeze` (keeps the last classification, **default** for dynamic groups), `fail_closed` (the node does not receive plugin-defined groups), `fail_open` (only if the admin chooses it, with a warning). It is marked `degraded` and emits `classification.degraded`.
- **Against mass reclassification**: churn guard (§13.3b), update rate limit and an alert on abnormal variation.
- **Ownership isolation**: plugin groups and members have `owner_plugin_id`; the plugin never alters user groups or another plugin's groups. Uninstalling with `purge` removes generated groups and membership; user groups that used the plugin's functions end up with the rule in `unavailable` state (never matches) and the admin is warned, instead of failing silently.
- **Limits**: expression size and depth, members per group, generated groups per template, fuel per pure function call. Regex (`~`) stays on the `regex` crate (linear time); plugin functions go through the fuel budget.
- **`classification:inject`**: the only way for a plugin to add classes/variables; restricted to the plugin's own variable namespace, listed at approval as high risk, always with visible provenance.
- **Multi-organization**: the current logic (`classify_across_organizations`, `conflict_error`) does not change; plugin groups use the default organization while multi-tenant is deferred (§18).
- **Telemetry** (§10): latency per function/operator/policy, cache hit, `degraded` rate, churn per provider, preview runs.
- **Audit**: every classification change caused by a plugin (with the cause), creation/removal of generated groups, approval of held updates, policy activation.

## 14. Cross-cutting security and compliance

- Fail closed, deny by default, hash pinning, mandatory signing (§4.3), mTLS, SSRF guard, sanitization, no `dangerouslySetInnerHTML`: carried over from PLUGIN_SYSTEM.md §13.
- **Package supply chain**: scan of WASM imports at install (only host functions allowed), optional SBOM in the manifest, trusted ed25519 keys managed in the UI with a dedicated permission (§4.3), local revocation.
- **LGPD**: `declared_pii_fields` shown to the admin at install; PII egress requires an explicit capability; retention and *purge* on uninstall.
- **Time**: host `clock` with coarse granularity, to reduce side channels.
- Alignment with the FGV secure development standard/G-002: register each plugin as a system component and treat capability approval as a controlled change.
- Threats and mitigation: malicious plugin (sandbox + capabilities + egress allowlist), slow plugin (fuel/timeouts/bulkhead/circuit breaker), plugin reading another's data (per-plugin kv/db/config), supply chain (hash + signature + local revocation), XSS via plugin UI (iframe without same-origin + CSP + SRI on module), escalation via update (re-approval), DoS via events (filter, quotas, dead-letter).

## 15. Data model (additions)

```sql
plugins(id TEXT PK, active_version TEXT, state TEXT, schema_version INTEGER,
        trusted INTEGER DEFAULT 0, priority INTEGER DEFAULT 100,
        auto_update TEXT, update_window TEXT,
        installed_by TEXT, installed_at TEXT, updated_at TEXT)
plugin_versions(plugin_id TEXT, version TEXT, api_version INTEGER, manifest_json TEXT,
                package_sha256 TEXT, signature TEXT, signed_by_key_id TEXT,
                revoked INTEGER DEFAULT 0, added_at TEXT,
                PRIMARY KEY(plugin_id, version))
plugin_trusted_keys(key_id TEXT PK, public_key BLOB, label TEXT, origin TEXT,   -- builtin | admin
                    allowed_plugin_ids TEXT, expires_at TEXT, state TEXT,       -- active | revoked
                    added_by TEXT, added_at TEXT, approved_by TEXT,
                    revoked_at TEXT, revoked_reason TEXT)
user_factors(id TEXT PK, user_id TEXT, plugin_id TEXT, factor_id TEXT, label TEXT,
             data_encrypted BLOB, state TEXT, created_at TEXT, last_used_at TEXT)
auth_recovery_codes(user_id TEXT, code_hash TEXT, used_at TEXT)
auth_challenges(id TEXT PK, user_id TEXT, primary_provider_id TEXT, required_acr TEXT,
                satisfied_amr TEXT, attempts INTEGER, binding_hash TEXT, expires_at TEXT, consumed_at TEXT)
auth_flow_state(state TEXT PK, provider_id TEXT, nonce TEXT, return_to TEXT,
                browser_binding_hash TEXT, expires_at TEXT)
auth_policies(id TEXT PK, name TEXT, match_json TEXT, required_factors_json TEXT,
              min_acr TEXT, priority INTEGER, enabled INTEGER)
directory_sync_runs(directory_id TEXT, started_at TEXT, finished_at TEXT,
                    created INTEGER, updated INTEGER, deactivated INTEGER, errors INTEGER)
plugin_facts(plugin_id TEXT, certname TEXT, name TEXT, value_json TEXT, computed_at TEXT, expires_at TEXT,
             PRIMARY KEY(plugin_id, certname, name))
plugin_fact_settings(plugin_id TEXT, name TEXT, usable_in_rules INTEGER DEFAULT 0,
                     exportable INTEGER DEFAULT 0, approved_by TEXT, approved_at TEXT,
                     PRIMARY KEY(plugin_id, name))
report_annotations(report_hash TEXT, plugin_id TEXT, key TEXT, value_json TEXT, severity TEXT,
                   created_at TEXT, PRIMARY KEY(report_hash, plugin_id, key))
plugin_datasets(plugin_id TEXT, dataset_id TEXT, schema_json TEXT, PRIMARY KEY(plugin_id, dataset_id))
dynamic_group_members(group_id TEXT, certname TEXT, source_plugin_id TEXT, computed_at TEXT,
                      expires_at TEXT, PRIMARY KEY(group_id, certname))
group_templates(id TEXT PK, plugin_id TEXT, group_by TEXT, parent_id TEXT, spec_json TEXT,
                max_groups INTEGER, requires_approval INTEGER, approved_by TEXT)
membership_refresh_runs(group_id TEXT, plugin_id TEXT, started_at TEXT, finished_at TEXT,
                        added INTEGER, removed INTEGER, held INTEGER, error TEXT)
plugin_usage_hourly(plugin_id TEXT, version TEXT, kind TEXT, hour TEXT, calls INTEGER, errors INTEGER,
                    traps INTEGER, timeouts INTEGER, quota_rejections INTEGER, circuit_rejections INTEGER,
                    total_ms INTEGER, max_ms INTEGER, latency_buckets TEXT,
                    PRIMARY KEY(plugin_id, version, kind, hour))
plugin_circuit(plugin_id TEXT PK, state TEXT, trips INTEGER, opened_at TEXT, retry_at TEXT, last_error TEXT)
-- additive migration on node_groups (defaults reproduce the current behavior)
--   kind TEXT DEFAULT 'static', priority INTEGER DEFAULT 100, expression_json TEXT,
--   behavior_json TEXT, owner_plugin_id TEXT, template_id TEXT
plugin_grants(plugin_id TEXT, capability TEXT, scope_json TEXT,
              granted_by TEXT, granted_at TEXT, PRIMARY KEY(plugin_id, capability))
plugin_config(plugin_id TEXT, key TEXT, value_encrypted BLOB, is_secret INTEGER,
              PRIMARY KEY(plugin_id, key))
plugin_kv(plugin_id TEXT, key TEXT, value BLOB, PRIMARY KEY(plugin_id, key))
plugin_slot_overrides(slot TEXT, contribution_id TEXT, hidden INTEGER, position INTEGER)
event_outbox(id TEXT PK, type TEXT, payload TEXT, created_at TEXT, next_attempt_at TEXT, attempts INTEGER)
event_deliveries(event_id TEXT, plugin_id TEXT, status TEXT, attempts INTEGER, last_error TEXT)
plugin_usage_hourly(plugin_id TEXT, version TEXT, hour TEXT, calls INTEGER, errors INTEGER,
                    fuel INTEGER, p95_ms REAL, mem_peak_kb INTEGER, egress_bytes INTEGER,
                    PRIMARY KEY(plugin_id, version, hour))
```

`plugins`, `plugin_config`, `plugin_kv` keep the shape from PLUGIN_SYSTEM.md §11, extended with versions, versionable grants and event queues. Kept unchanged: `auth_role_mappings`, `secret_grants`.

One migration in `migrations/` following the pattern `YYYYMMDDHHMMSS_name.sql` (the latest existing one is `20260720000001_alert_rules_update_job_type.sql`).

## 16. Relationship with PLUGIN_SYSTEM.md

| Topic | Decision |
|---|---|
| Auth/user/secret extension points (§5 to §7), API proxy (§9), menus (§4.1) | **Kept**; auth and users are deepened in §11 of this document, which replaces the original §5 `AuthOutcome::MfaRequired` with the challenge pipeline; they become "typed extension points" on top of this platform, equivalent to Joomla's *groups* |
| Runtime (§2) | **Changed**: WASM moves from "later" to the default third-party backend runtime |
| Open question 1 (routes without auth) | Answered: only a signed webhook or an `/auth/*` flow |
| Open question 2 (multi-org) | **Deferred** with multi-tenant (§18) |
| Open question 3 (`module` at FGV) | Answered in M31: allowed behind `plugins.allow_trusted_modules` (off by default), only for a plugin version an administrator trusted (§17.13) |
| Tables (§11) | Extended by §15 |
| Phases (§15) | Replaced by §17 of this document |

When implementing, update PLUGIN_SYSTEM.md to point to this document as the source for the platform.

## 17. Phased delivery

| Phase | Scope | Definition of done |
|---|---|---|
| 0 | PoC of `db:own` with limits on SQLite (sqlx 0.9) and a wasmtime PoC with fuel/memory in Axum | Decision recorded on both; build/binary cost measured (RPM/DEB) |
| 1 | `PluginManager`, manifest, `.ovxp` package, **mandatory signature verification and trusted key management (API + UI, `plugins:trust`)**, tables, states, admin API, Plugins page (install by upload, list, enable/disable), `builtin` runtime; slots and menu registry; `declarative` pages | A plugin without a signature or with an untrusted key is refused; adding/revoking a key via the UI works and is audited |
| 2 | WASM runtime, Host API, Capability Gate, approval flow, `kv`, `db:own`, migrations, lifecycle hooks, limits | Example WASM plugin; §7.5 tests green; fuel/memory/timeouts proven |
| 3 | Event bus with outbox, dispatcher, filters, jobs and cron, inbound/outbound webhooks | At-least-once proven; a slow handler does not block the core |
| 4 | Telemetry, quotas, circuit breaker, administrator dashboard, `/metrics` | A plugin that overruns is isolated without affecting others or the core |
| 5 | Sandboxed iframe + TS SDK, theme via tokens, complete slots | Third-party UI inherits the theme, without same-origin |
| 6 | Batch/scheduled update, rollback, stored versions, local revocation | Update with migration and rollback demonstrated |
| 7 | **Facts and reports (§12)**: `plugin_facts`, push/pull fact providers, merged view with `source`, `usable_in_rules`/`exportable` with preview; `ReportType::Plugin`, report jobs with limits, export formats, annotations, datasets | A plugin fact appears in `/facts` and in the node view; a plugin report generated, scheduled and exported; a slow provider does not delay `/nodes` |
| 8 | **Advanced classification in the core, without plugins (§13.3 to §13.4, §13.6)**: expression AST and bounded evaluator, fact↔fact comparison, pure core functions, `percentage`/`now`, group policies, `priority`/`exclusive_set`, provenance and `?explain=true`, impact preview, additive migration. Can be done **before** the plugin runtime | Current scenarios in `tests/features/node_classification.feature` pass unchanged; new scenarios for expressions and policies |
| 9 | **Classification with plugins (§13.2, §13.5)**: pure functions/operators in WASM, membership providers and dynamic groups with churn guard and `on_stale`, generated groups, merge strategies, behaviors, `classification:inject`, safe degradation | Dynamic group updated by a plugin; suspicious update held; a slow plugin does not take down the ENC (`freeze`) |
| 10 | `SecretResolver`, `env`/`file` providers, `secret://` references (PLUGIN_SYSTEM.md §7) | Config accepts `secret://`; audited; no value in logs |
| 11 | **Authentication pipeline (§11)**: challenges, `amr`/`acr` in the JWT, step-up, policies; built-in factors TOTP + recovery codes + WebAuthn; refactor local and SAML as built-in providers; built-in OIDC; `GET /auth/providers`; `AuthProvider`/`AuthFactor` contract for plugins | Login with MFA required by policy; OIDC SSO; a client without MFA keeps receiving 200 |
| 12 | **Directories (§11.5)**: built-in LDAP/AD provider (bind authentication + lookup + JIT + scheduled sync + group mapping); `UserProvider` contract for `remote` plugins | AD login with nested groups; a user disabled in AD loses access on the next sync |
| 13 | Interceptors v2, trusted `module` (if approved), inbound SCIM | Per §9.2 and §5.2 |

Each phase requires tests (BDD in `tests/features/` for installation, permissions and isolation between plugins), an entry in `puppet/CHANGELOG.md` and a security review before merge.

### 17.1 Phase 1 implementation notes (M19)

Decisions taken while implementing phase 1; where they differ from the text above, this section prevails.

- **Package**: a zip. `MANIFEST.sha256` has one `<sha256 hex>  <path>` line per file (all files except itself and `plugin.sig`). Every file must be listed and nothing may be listed that is absent. Symlinks, duplicate (case-insensitively) names, `..`/absolute paths and oversized or over-expanded archives are refused.
- **`plugin.sig`** is JSON: `{header: {id, version, api_version, key_id, signed_at}, public_key, signature}` (base64 raw ed25519). The signed message is `"openvox-plugin-signature-v1\0"`, the header as `key=value` lines, a NUL byte, then the exact bytes of `MANIFEST.sha256`. `key_id` is the hex SHA-256 of the raw public key. The public key travels in the package only so an unknown signer can be shown to the administrator; trust comes solely from the trusted key store.
- **Storage**: the verified `.ovxp` is kept at `<plugins.data_dir>/packages/<id>/<version>.ovxp` and pinned by `package_sha256`. Every load (startup, enable, verify and a 15 minute monitor) re-checks the pinned hash, the manifest hashes and the signature against the current trust store; a hash or signature failure puts the plugin in `error` (`integrity_failed`), a revoked, expired or out-of-scope signer disables it (`signer_revoked`, `signer_expired`, `signer_scope`).
- **Permissions**: `plugins:admin` is `Resource::Plugins` with action `admin` (reading uses `read`); `plugins:trust` is `Resource::PluginTrust` with action `admin`. Neither is granted to any role by default except through the super admin bypass.
- **Step-up**: the authentication pipeline (M29) now offers step-up (`require_step_up` in `api/auth_pipeline.rs`), but trust changes are not moved to it yet, so adding or revoking a key (also trusting a key while installing) requires the acting user's current local password. Accounts without a usable local password cannot change trust until step-up lands.
- **Trust on first use**: installing a package signed by an unknown key stops with `untrusted_signer`; it continues only when the caller holds `plugins:trust` and sends the first 8 characters of the fingerprint (`X-Trust-Key-Confirm`) plus the password.
- **Built-in runtime** requires a signature from an `origin = builtin` key. The list of embedded project keys is empty until open question 7 is answered, so no built-in plugin can be installed from a package yet.
- **Runtimes**: only `builtin` plugins can be enabled in M19. `wasm` packages are enabled from M20 (see 17.2); `remote` packages can be installed and verified but `enable` answers `runtime_unavailable`.
- **Upgrades**: a new version must be semver-newer than the active one; if it adds capabilities it waits for approval (M20, see 17.2), otherwise it becomes the active version at once and the old row is kept.
- **Slot registry**: built from enabled plugins; `declarative` contributions are served from M19 and `iframe` ones from M23 (see §17.4); `module` was refused at install until M31 (see §17.13). A contribution without `requires` is visible to every signed-in user; one requiring a plugin-owned permission is visible to plugin administrators only until plugin permissions can be assigned to roles. Menu items must link under `/p/<plugin-id>/`; `core:settings` and `core:plugins` can never be hidden or renamed by a plugin; menu op `move` is not supported yet.
- **Not in M19**: two-approver rule for keys (open question 8), capability approval and grants (M20), `openvox-plugin keygen/sign` tooling (tests build packages with `build_signed_package`), the `plugin.trust.*` events (audit entries are written; the event bus is M21).

Decisions taken while implementing phase 3 (M21); where they differ from the text above, this section prevails.

- **Outbox and fan-out**: `publish` only inserts into `event_outbox` (`publish_in_tx` joins the caller's transaction). The dispatcher turns each event into one `event_deliveries` row per target, then delivers. A plugin gets at most one delivery per event: the matching subscription with the lowest `priority` number wins and supplies the handler (`handler` in the subscription, default `on_event`). Deliveries are claimed `in_flight` and requeued after a restart. Statuses: `pending`, `in_flight`, `delivered`, `dead_letter`, `dropped` (target disabled, uninstalled or removed before delivery).
- **Retry**: delay `retry_base_secs * 2^attempts` capped at `retry_max_secs`; dead-letter after `max_attempts` (defaults 30 s, 3600 s, 8). Dead letters stay until retried by an administrator (`POST /plugins/events/deliveries/{id}/retry`); other events are purged after `retention_days`.
- **Filters**: `==`, `!=`, `<`, `<=`, `>`, `>=`, `~` (substring), `in [..]`, `exists`, joined by `&&` and `||` (no parentheses), over dotted payload paths. A type mismatch is never equal.
- **Publishing**: plugins may only publish names listed in `events.publish`, which must sit under `<plugin-id>.` and be covered by an `events:publish:<pattern>` capability. The host API `events.publish` (M20) calls `EventBus::publish_from_plugin`. Core events: only `plugin.*` and `plugin.trust.*` are emitted so far; the other catalog events are added by the milestones that own those features.
- **Invocation**: every handler call goes through `HandlerInvoker`. The manager serves `builtin` plugins (`BuiltinPlugin::handle`, synchronous and expected to return quickly) and forwards other runtimes to the invoker supplied with `PluginManager::with_invoker` (M20); without one the call fails with `runtime unavailable`. Calls run under the plugin's `runtime.limits.timeout_ms` (default 5 s, ceiling 60 s).
- **Jobs**: five-field cron in UTC, checked every `job_tick_secs`. A run that is still going makes the next scheduled run skip; downtime does not cause catch-up runs. Jobs need no capability. Runs are kept in `plugin_job_runs`.
- **Inbound webhooks**: `X-OpenVox-Timestamp` (unix seconds, within `webhook_replay_window_secs`) and `X-OpenVox-Signature: sha256=<hex>` over `"<timestamp>.<raw body>"`. An unknown plugin, hook or hook without a secret answers 404 and every authentication failure answers 401, so callers learn nothing. Defaults: 256 KB body, 120 requests per minute per hook. The secret is generated on request (`POST /plugins/{id}/webhooks/{hook}/secret`), shown once and replaces the previous one. Secrets are stored as plain text in the database, like the code deploy webhook secrets.
- **Outbound webhooks**: administrator-managed endpoints (`/plugins/webhooks/outbound`) with event patterns and an optional filter, `https` only and refused for loopback, link-local and metadata hosts at creation time. The same headers and signature scheme are used, plus `X-OpenVox-Event` and `X-OpenVox-Delivery` (the event id, for idempotency). Redirects are not followed.
- **Not in M21**: a UI for events, jobs and webhooks (API only), per-handler metrics and quotas (M22), interceptors (v2), and re-checking the resolved address of an outbound URL at delivery time.

### 17.2 Phase 2 implementation notes (M20)

Decisions taken while implementing phase 2; where they differ from the text above, this section prevails.

- **ABI instead of WIT**: guests are wasm core modules, not Components. They export `memory`, `alloc(len) -> ptr` and `handle(ptr, len) -> (out_ptr << 32 | out_len)` and import only `openvox.host_call(op_ptr, op_len, req_ptr, req_len) -> packed`. Requests are `{"kind", "handler", "input"}`; results are `{"ok": v}` or `{"error": msg}`; host responses are `{"ok": v}` or `{"error": {"code", "message"}}`. Any language that targets core wasm can implement it and tests are written in WAT. A WIT/Component binding can be added later on top of the same host operations.
- **Limits**: fuel (`runtime.limits.fuel_per_call`, default 50 M, ceiling 5 G), memory (`memory_mb`, default 32 MB, ceiling 256 MB), a wall-clock deadline through epoch interruption (`timeout_ms`, default 5 s, ceiling 60 s) that also bounds time spent in host calls, 1 MiB per message, 1000 host calls per invocation and `plugins.events.per_plugin_concurrency` concurrent calls per plugin (a saturated plugin answers `Unavailable` and the dispatcher retries). Guests run in `spawn_blocking`.
- **Capability gate**: every host call re-reads `declared ∩ approved ∩ policy` from the database, so approval changes apply immediately. A grant is bound to the declared scope (for `http:egress`, the exact host list); changing the scope in a new version needs a new approval. Optional capabilities are declared as `cap: { optional: true }`. Builtin plugins are not gated (they are first-party code).
- **Approval**: `PUT /plugins/{id}/capabilities` replaces the approved set for the active or pending version. Enabling needs every non-optional capability approved. Approving the pending version activates it (migrations, `upgrade` hook); if that fails the previous version stays active.
- **Hooks**: `install` runs the first time a plugin is enabled, `enable` on every enable, `disable` on disable, `upgrade {from, to}` when a new version of an enabled plugin becomes active and `uninstall {purge}` before removal. Names can be overridden with `lifecycle.on_install|on_upgrade|on_uninstall`. A failing `disable` or `uninstall` hook is logged and does not stop the operation. Hook runs are audited as `plugin.lifecycle`.
- **Storage**: `db:own` files live in `<plugins.data_dir>/db/<id>.db`; plugin SQL cannot `ATTACH`, call `load_extension`, touch other schemas, change PRAGMAs (only a read-only allowlist) or write through `db.query`. A failed migration rolls back its transaction and blocks enabling; a downgrade needs every `.down` file and is not exposed through the API yet. Uninstall keeps kv and database unless `purge=true`; there is no automatic retention expiry yet.
- **Not in M20**: `email.send`, `notify.send` and `secrets.resolve`, `config_schema` validation of settings, a Plugins page for approvals and settings (API only), delegated (on behalf of a user) host calls, per-call metrics and quotas (M22), rollback and revocation (M24), and the `remote` runtime.

### 17.3 Phase 3 implementation notes (M22)

Decisions taken while implementing governance (T80 to T82); where they differ from section 10, this section prevails.

- **One choke point**: every handler call (events, jobs, inbound webhooks and lifecycle hooks) goes through `PluginManager::invoke`, which asks the `Governor` for admission, runs the handler and records the outcome. Nothing in the plugin needs to cooperate, and a plugin cannot opt out.
- **Metrics (T80)**: per (plugin, version, kind) calls, errors, traps (fuel, memory, host-call limit, guest crash), timeouts, refusals by quota and by breaker, total and maximum latency and a 13-bucket latency histogram. They are kept in memory and flushed every `plugins.governance.tick_secs` into `plugin_usage_hourly` (additive upsert, so a flush never double counts), kept for `usage_retention_days`. p50/p95/p99 are estimated from the histogram (upper bound of the bucket). `Unavailable` results (bulkhead full, runtime missing) are the host's condition and count as neither success nor failure.
- **Quota**: `plugins.governance.max_invocations_per_minute` (default 600, 0 = unlimited) is a sliding one-minute window per plugin; a manifest may ask for less with `runtime.limits.invocations_per_minute` and the lower value applies. A refused call answers `Unavailable`, so the event dispatcher retries it with its normal backoff. Lifecycle hooks are exempt, because an administrator is waiting for them.
- **Circuit breaker (T81)**: `breaker_failure_threshold` failures (errors, traps, timeouts; default 5) inside `breaker_window_secs` (default 60) open the breaker. The plugin is set to `error` with the reason `circuit_open` and the registry and hook index are rebuilt, which takes its slots, subscriptions, jobs and webhooks out of play; an audit entry (`plugin.circuit.opened`) and the event `plugin.circuit.opened` are written. After a backoff (`breaker_backoff_base_secs`, default 60, doubling per consecutive trip up to `breaker_backoff_max_secs`) the plugin is put back in play half open (`plugin.circuit.half_open`): one failure reopens it with the longer backoff, `breaker_close_after_successes` (default 3) successes close it (`plugin.circuit.closed`). Open and half-open breakers are persisted in `plugin_circuit` and survive a restart. Lifecycle hook failures never trip the breaker.
- **Manual control**: `POST /plugins/{id}/circuit/reset` (`plugins:admin`) closes the breaker and re-enables a plugin the breaker had disabled; an explicit enable, disable or uninstall also clears it, and uninstall deletes the plugin's usage rows. A plugin disabled by an administrator while its breaker is open is not re-enabled by the retry.
- **Dashboard (T81)**: `GET /plugins/governance` (`plugins:read`) returns, per plugin, state, health (`healthy`, `degraded` when at least 10 calls in the last hour failed more than 20% of the time, `circuit_open`, `error`, `disabled`), the breaker, the effective quota, last-hour and last-24-hour totals and revoked versions, plus the top consumers by handler time and the number of open breakers; `GET /plugins/{id}/metrics?hours=` returns the totals, the per-version totals and the hourly series. The Plugins page has a Governance tab with the same data. Only aggregates are shown, never payloads.
- **Prometheus (T82)**: `GET /api/v1/plugins/metrics` (`plugins:read`, so a scraper uses an API key) in text exposition format 0.0.4: `openvox_plugin_invocations_total{plugin,version,kind,outcome}`, `openvox_plugin_rejections_total{...,reason}`, `openvox_plugin_invocation_duration_seconds` (histogram), `openvox_plugin_circuit_state` (0 closed, 1 half open, 2 open), `openvox_plugin_circuit_trips_total`, `openvox_plugin_info{plugin,version,state}` and the event bus gauges `openvox_plugin_events_pending`, `_in_flight`, `_dead_letter` and `_oldest_pending_seconds`. Counters restart at zero with the process, as Prometheus expects.
- **Not in M22**: fuel and peak-memory metrics per call, outbound network bytes and egress-per-day quota, per-handler (rather than per-kind) metrics, the performance-regression alert after an update (needs the version history of M24), the global `plugins.enabled: false` kill switch, administrator notification channels beyond the audit entry and the event, and a plugin's `log.write` rate limit and redaction. The usage rollups of a tripped plugin do not include the events dropped while it was out of play, because the dispatcher drops deliveries to a plugin that is not enabled.

### 17.4 Phase 5 implementation notes (M23)

Decisions taken while implementing the plugin UI and SDK (T83 to T85); where they differ from sections 5.2, 8 and 9.3, this section prevails.

- **Serving (T83)**: an `iframe` contribution loads from `GET /api/v1/plugins/ui-assets/{token}/{path}`, a public route authorised by the path token alone, because a frame cannot send an `Authorization` header and relative asset URLs must inherit the token. The token is created by `POST /api/v1/plugins/ui/sessions` (`{plugin_id, contribution_id}`, any signed-in user who can see the contribution), is 256 bits of randomness, lives one hour in memory (so a restart invalidates it) and is bound to the plugin and its enabled version. Unknown, expired or malformed tokens, traversal attempts, files that are not web files and plugins that are disabled, upgraded or revoked all answer a plain 404.
- **Bundle**: only package files with a web extension (`html`, `js`, `mjs`, `css`, `json`, `svg`, images, fonts, `txt`, `map`) are served, never `plugin.yaml`, signature material, `migrations/` or WASM modules; 4 MiB per file and 16 MiB per plugin, and the `src` of an iframe contribution must be an `.html` file of the package. The bundle is read from the verified package when the registry is built, so it is exactly what was signed.
- **Isolation**: the frame has `sandbox="allow-scripts allow-forms"` without `allow-same-origin`, which gives it an opaque origin (no cookies, no storage shared with the host, no access to the host DOM), `loading="lazy"` and `referrerpolicy="no-referrer"`. A dedicated hostname is not required for this, so no extra DNS or certificate is needed. Responses add a CSP of `default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src <approved egress hosts>; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action <approved egress hosts>; frame-ancestors 'self'; sandbox allow-scripts allow-forms`, so even opening the URL directly in a tab leaves the page sandboxed. `connect-src` is built from the `http:egress` hosts that are both declared and approved (none by default). The security headers middleware keeps a CSP and Referrer-Policy a handler already set.
- **Bridge (T84)**: the page posts `hello` to its parent; the host accepts it only from that frame's own window with origin `"null"` (so a frame that is not really sandboxed is refused) and answers with `init` (context and theme) plus one end of a `MessageChannel`. All later traffic is on the channel, so no other frame can forge or observe it. Methods: `notify`, `navigate`, `resize` and `fetch`. `notify` is plain text up to 300 characters, five per ten seconds. `navigate` accepts only application routes (not `//`, schemes or `/api`). `resize` is clamped to 40-4000 px and ignored for full pages. `fetch` is read-only (GET) and limited to the areas `nodes`, `facts`, `reports`, `groups` and `users`, each needing the matching approved capability (`nodes:read`, ...), with traversal and encoded separators refused. The capabilities come from the session response, and the server still applies the signed-in user's RBAC to the real request. Because the plugin's code runs in the sandbox and can only reach the host through this bridge, the host-side check is the enforcement point for the proxy; it does not add privileges.
- **Context**: `{user: {username}, locale, theme, slot, params, plugin_id, contribution_id, api_scopes}`. `params` is the slot context as strings (for example `certname`, `environment`, `group_id`, `report_hash`, `route`) and is re-sent with `context.changed` when it changes.
- **SDK**: `@openvox/plugin-sdk` lives in `sdk/typescript` (`connect()` returns `getContext`, `showNotification`, `navigate`, `resize`, `api.fetch` and `on`). It validates the handshake source, applies theme tokens only by allowlisted name and value shape, and rejects calls with an `OpenVoxError` (`code`, `message`). The protocol constants are duplicated in the host (`frontend/src/components/plugins/pluginBridge.ts`) and a test runs the real SDK against the real bridge, so they cannot drift apart unnoticed.
- **Theme (T85)**: `--ov-color-*` (bg, surface, surface-alt, border, text, text-muted, primary, primary-contrast, success, warning, danger, info), `--ov-font-body`, `--ov-font-mono`, `--ov-font-size-base`, `--ov-radius` and `--ov-radius-lg`, defined for light and dark in `frontend/src/index.css` (declarative and host-rendered contributions inherit them) and posted to frames in the handshake and on every theme change. The host sends only allowlisted names whose value matches the token's shape (color, font stack or length) and the SDK applies the same filter, so a plugin never injects CSS.
- **Slot catalog (T85)**: `src/services/plugins/slots.rs` is the single source for slot names, kind, context keys, `max_items`, default frame height and whether the host mounts the slot; it is served at `GET /api/v1/plugins/ui/catalog` with a version, and manifest validation uses it. `max_items` is enforced when the registry is served (lowest `order` first, then plugin id). The host mounts `toolbar.global`, `footer.global`, `dashboard.widgets`, `node.detail.tabs`, `node.detail.actions`, `group.detail.panels`, `user.detail.panels`, `user.detail.actions`, `report.detail.panels`, `settings.sections`, `page` and the three menu slots, and since T119 also `profile.security` and `admin.auth` (§17.18). The slots owned by later milestones (`node.detail.facts`, `report.list.columns`, `report.export.actions`, `reports.builder.sources`, `group.rule.editors`, `group.members.columns`, `classification.explain.panels`) are in the catalog with `mounted: false`: manifests can already contribute to them, and they appear once the host feature exists.
- **Not in M23**: administrator reordering and hiding of contributions per slot (`plugin_slot_overrides`), a `@openvox/plugin-ui` component package, trusted `module` contributions, mutating calls through the SDK proxy, a published package on a registry, a dedicated origin for plugin assets, and the `docs/api/plugins/` schema publication.

### 17.5 Phase 6 implementation notes (M24)

Decisions taken while implementing updates, rollback and local revocation (T86 to T88); where they differ from sections 6.2, 7.1, 7.3 and 7.4, this section prevails. The code is in `src/services/plugins/updates.rs` and `src/api/plugin_updates.rs`; the schema change is `migrations/20261031000001_plugin_updates.sql`.

- **Where updates come from**: there is no registry yet (§18), so a new version arrives as an uploaded package. `POST /api/v1/plugins?stage=true` verifies and stores a newer version of an installed plugin without activating it; without `stage` the M19/M20 behavior is unchanged (activate now, or wait for approval). The *available* version of a plugin is the newest stored version above the active one that is neither revoked nor blocked by hash.
- **`update_pending`**: a version waiting for approval is reported as `pending_version` (with the `plugin.update_pending` audit entry and event) rather than by changing the plugin `state`, because the previous version keeps running and its own state (`enabled`, `disabled`, `error`) must stay accurate. Approving it through `PUT /plugins/{id}/capabilities` activates it, as in M20.
- **Added capabilities**: a version needs approval when it declares a capability (name and scope) that the active version does not and that is not already approved for the plugin. Grants are per plugin, so going back and forth between versions (rollback, then update again) does not ask twice for the same grant. This also applies to an upgrade by install.
- **Manual and batch updates (T86)**: `POST /plugins/{id}/update` (`{version?}`; an explicit version must be newer than the active one) and `POST /plugins/updates/apply` (`{plugin_ids}`, 1 to 100, duplicates ignored). Each plugin is updated independently and reported as `updated`, `pending_approval`, `up_to_date` or `failed` with a code; one failure does not stop the others. Activation reuses the M20 path: migrations up, `upgrade` hook, and the previous version back on failure. `GET /plugins/updates` (`plugins:read`) lists, per plugin, the available version, the capabilities it adds, the rollback warning, the policy, the window, the next window opening and the held version.
- **Scheduled updates (T86)**: `plugins.auto_update` is `off` (default), `patch` (same major and minor), `minor` (same major) or `any`, compared literally on semver also for `0.x`. `plugins.update_window` is a five-field UTC cron expression, parsed like plugin jobs; the window is the set of matching minutes, so `* 2-3 * * 6` means Saturdays 02:00 to 03:59 and an empty window means at any time. The scheduler (`plugins.updates.scheduler_enabled`, default true; `plugins.updates.tick_secs`, default 60, minimum 10) applies, in a tick whose interval `(previous tick, now]` contains a matching minute, the newest stored version the policy allows. Windows missed while the host was down are not caught up. Both fields are set with `PUT /plugins/{id}/update-policy`.
- **Hold**: `plugins.update_hold_version` is a version the scheduler skips. It is set when an automatic update fails (so the same version is not retried in every window) and when a rollback leaves a version (so the scheduler does not re-apply it at once). A successful update to the held version or a later one (by hand, in a batch or by the scheduler) clears it; versions newer than the held one are not affected.
- **Rollback (T87)**: `POST /plugins/{id}/rollback` (`{version?}`) goes to the newest older stored version that is neither revoked nor blocked, or to the given older version. Before anything changes the host checks the target package (pinned hash, signature, trust, revocation), the required capabilities of the target when the plugin is enabled, and that every applied migration above the target's schema level has a `.down` file; otherwise it answers `rollback_blocked` (with `missing_down`) and nothing is touched. The target's schema level is the highest migration in its package, capped by `migrations.target`. The `.down` files come from the version being left, because only it knows how to undo its migrations; they are read from its pinned package (hash and file list checked) even when that version is revoked, and run newest first, one transaction each, in the plugin's own sandboxed database. The plugin database is reverted even when the plugin is not enabled, so older code never starts on a newer schema. The `upgrade` hook then runs with `{from, to, rollback: true}`. If activation fails after the `.down` files ran, the version being left stays active and its migrations are applied again; data removed by the `.down` files is not restored, and a failure to re-apply puts the plugin in `error` (`migration_failed`).
- **Warning before updating**: preflight returns `rollback_warning` (and `added_capabilities`) for a newer version of an installed plugin: the migrations it adds above the active version's level that have no `.down` file. The same warning is shown in the updates list and on newer versions in the versions list, and an older version that cannot be rolled back to carries the reason in `blocked_reason`.
- **Versions (T87)**: `GET /plugins/{id}/versions` (`plugins:read`) returns every stored version, newest first, with its relation to the active one (`active`, `newer`, `older`), pending and revocation details, whether its hash is blocked, its schema level, the capabilities it adds, whether it can be activated now and why not, and its handler usage over the last 7 days from the M22 rollups, so a regression after an update can be compared side by side. Old versions and their packages are kept until the plugin is uninstalled.
- **Local revocation (T88)**: `POST /plugins/{id}/versions/{version}/revoke` (`{reason}`, 1 to 500 characters) sets `plugin_versions.revoked` with `revoked_reason`, `revoked_by` and `revoked_at`. When the revoked version is the running one (`enabled` or `error`) the plugin is set to `disabled` with the reason `version_revoked` at once, without running its `disable` hook (revoked code is not trusted to run), and its breaker is cleared and the registry rebuilt, which also ends its UI asset sessions. A revoked pending version stops being pending. A revoked version cannot be enabled, updated to or rolled back to, because `load_verified` refuses it before reading the package. `POST .../unrevoke` only clears the flag; nothing is re-enabled. Both need `plugins:admin` and no password step-up: revoking only narrows what runs, and unrevoking re-allows a version whose signature from a trusted key is still checked at every load.
- **Blocked hashes (T88)**: `plugins.blocked_hashes` in `config.yaml` lists SHA-256 values (hex, case-insensitive) of `.ovxp` packages, the `package_sha256` shown in the UI; entries that are not a SHA-256 are ignored with a warning. The list is read at startup. A listed package is refused at preflight and install (`install_blocked`), and a stored version with a listed hash is disabled with `version_blocked` at the next load (startup, enable, verify, the 15-minute integrity check, update and rollback). The API cannot lift a hash block.
- **Audit and events**: every action is audited under `resource_type = plugins` with the actor (`update-scheduler` for the scheduler): `plugin.update_staged`, `plugin.upgraded`, `plugin.update_pending`, `plugin.update_failed`, `plugin.rolled_back`, `plugin.rollback_failed`, `plugin.version_revoked`, `plugin.version_unrevoked` and `plugin.update_policy_changed`. The state changes (`plugin.update_staged`, `plugin.upgraded`, `plugin.update_pending`, `plugin.update_failed`, `plugin.rolled_back`, `plugin.version_revoked`, `plugin.version_unrevoked`) are also published as events of the same name with `plugin_id`, the versions and `trigger` (`install`, `manual`, `batch` or `schedule`), and the user or `system` as actor, like the M22 circuit events; a refused rollback and a policy change are audited only.
- **UI**: the Plugins page has an Updates tab (available versions, warnings, batch selection and update, and the automatic update dialog), the plugin details dialog lists the stored versions with update, rollback (with a confirmation that explains the `.down` migrations), revoke (reason required) and unrevoke actions, the installed list shows available and pending versions, and the install dialog shows the added capabilities and the rollback warning and offers "Store only".
- **Not in M24**: the automatic performance-regression alert after an update and an automatic rollback on regression (the per-version usage is shown, but no threshold, alert or notification is evaluated); fetching updates from a URL, a watched directory or a registry (§18); catching up update windows missed during downtime; pausing event delivery during a rollback (a handler call that arrives between the `.down` migrations and the activation still reaches the version being left); restoring data removed by `.down` files; retention or purge of old stored versions; reloading `plugins.blocked_hashes` without a restart; a two-person rule for unrevoking; and a BDD feature (the project has no plugin BDD features yet; the flows are covered by unit tests in `updates.rs`, including the phase 6 definition of done "update with migration and rollback demonstrated", and by API integration tests).

### 17.6 Phase 7 implementation notes (M25, T89: plugin facts)

Decisions taken while implementing plugin facts; where they differ from sections 12.2, 12.4 to 12.7, this section prevails. The code is in `src/services/plugins/facts.rs`, `src/api/plugin_facts.rs` and `src/db/plugin_facts_repository.rs`; the schema change is `migrations/20261101000001_plugin_facts.sql`. Plugin report types, export formats, annotations and datasets (T90) are not part of this.

- **Manifest**: `contributes.facts` takes `namespace` (2 to 64 characters of `a-z`, `0-9` and `_`, starting with a letter; a few core names such as `trusted`, `certname` and `facts` are reserved), `mode` (`push`, default, or `pull` with a `handler`), `ttl_s` (default 3600), `max_stale_s` (default 86400, not shorter than `ttl_s`) and 1 to 200 `items`. An item has a local `name` (same character rules, no dots; the fact is published as `<namespace>.<name>`), `type` (`string`, `integer`, `float`, `bool`, `list`, `object`), optional `description`, `enum` (scalar types only, 1 to 100 values of the declared type), `ttl_s`, `sensitivity` (`none` or `pii`; `secret` is refused) and `requires`. `contributes.facts` needs `facts:provide`; an item marked `exportable: true` needs `facts:export:external` declared. A namespace already used by another installed plugin blocks preflight and install (`install_blocked`), and `pii` facts are listed in the preflight `declared_pii_fields`.
- **Offer and opt-in**: `usable_in_rules: true` and `exportable: true` in the manifest are the plugin's *offer*. The administrator's opt-in is stored in `plugin_fact_settings`, off by default, and can only be enabled for an offered use (`not_offered` otherwise). Enabling export also needs `facts:export:external` approved (built-in plugins are not gated, as in M20) and the full fact name sent as `confirm` (`export_capability_missing`, `confirmation_required`). Disabling never needs a confirmation. Every change is audited as `plugin.fact.settings_changed` (resource type `plugins`). Uninstall deletes the settings and the provider status (they are approvals and start from scratch, like grants); `purge=true` also deletes the stored values.
- **Storage and limits**: values live in `plugin_facts(plugin_id, certname, name, value_json, computed_at, expires_at)` plus a `stale_notified` flag. A value must match its type and enum, be at most 16 KB as JSON, be nested at most 32 levels and have no control characters in any string or key; a plugin holds at most 200 facts per node. One value that does not fit refuses the whole batch, which is counted as `rejected` on the provider status (`plugin_fact_providers`). Certnames are 1 to 255 characters of letters, digits, `.`, `_`, `-` and `@`.
- **Push**: host API `facts.put {certname, facts}` (WASM, needs `facts:provide` approved). Keys are local or full names of the plugin's own declared facts; another namespace, an undeclared name or a disabled provider is refused, and `null` removes a fact. The remote-runtime route `PUT /api/v1/plugins/host/facts/:certname` of §12.6 is not added, because there is no plugin token or remote runtime yet.
- **Pull**: the host calls the `handler` with `{certname, names}` (handler kind `fact`, so it is metered, quota-limited and covered by the circuit breaker of M22) and expects `{"facts": {...}}`, which is validated and stored like a push. A node is resolved again only after `ttl_s` (an in-memory mark, or unexpired rows after a restart). Calls are bounded by `plugins.facts.pull_timeout_ms` (default 2000, 100 to 10000) and a per-plugin bulkhead (`pull_concurrency`, default 4, extra requests use the cached values); after a failure the node is not retried for `pull_failure_backoff_secs` (default 30). A failure, timeout or full bulkhead leaves the facts missing or stale and is recorded on the provider status; it never fails `/nodes`, a fact listing or a classification.
- **Merged views**: only enabled providers take part, and a plugin fact is dropped where an agent reports the same name or a top-level fact named like the namespace (the agent wins; the plugin screen shows `conflict` when PuppetDB is reachable). Existing shapes are unchanged for PuppetDB facts: `GET /nodes/:certname/facts` appends plugin facts with `source: "plugin:<id>"`, `computed_at` and `stale` (older than `max_stale_s`, still shown); `GET /facts/paths` appends `{path, type, source}` entries; `GET /facts/names` adds the plugin names (sorted and deduplicated only when plugin names are added); `GET /facts?name=` falls back to plugin values when PuppetDB has none. All of them accept `?source=puppetdb|plugins|plugin:<id>`; the plugin-only sources answer without PuppetDB, while the default still answers 503 when PuppetDB is not configured. A fact with `requires` is shown only to users who hold that permission (a plugin-owned permission means plugin administrators, as for UI contributions).
- **Classification**: `build_classification_facts_with_plugins` adds the enabled, offered facts with their `computed_at` and `max_stale_s`; a stale value is missing and the agent's facts are never overwritten. `build_classification_facts` is unchanged, so the BDD classification scenarios see the same input. The agent endpoints (`/nodes/:certname/classify`, `/environment`), the protected `/nodes/:certname/classification` and the facter export classify through `classify_with_plugin_facts`, which does nothing extra (no table read) while no usable plugin fact exists. Otherwise it keeps the last result per `(certname, scope)` in `plugin_fact_classifications` (`scope` is `all` for the agent endpoints, the organization id otherwise) and audits `plugin.fact.classification_changed` (resource type `plugin_facts`, resource id the certname) when a result that plugin facts influenced changes, with the groups and environment before and after and the responsible facts (those referenced by the rules of the groups that changed, otherwise all usable facts) with value, source and age. With `classification.freeze_on_provider_failure: true`, a provider that failed to resolve or whose data for the node is past `max_stale_s` makes the endpoint return the stored classification; a degraded result is never stored. The nodes of a group and the variable analytics use the stored values without pull resolution, auditing or freezing.
- **Export**: `GET /facter/export/:certname` adds the facts whose export is enabled, while `facts:export:external` is still effective, that are not stale, do not collide with an agent fact and still validate; a template fact with the same name wins, and templates themselves only read PuppetDB facts. `template` is now optional; without it only the plugin facts are exported. The plugin facts of one export are capped at `plugins.facts.max_export_bytes` (default 64 KB, extra facts are left out with a warning). In the `shell` format a plugin fact is written as `export FACTER_<NAME>='<value>'` with the name reduced to `[A-Z0-9_]` and the value single-quoted, so it is never evaluated. A change of the exported set per node is audited as `plugin.fact.exported` with names, size and digest, never values (`plugin_fact_exports` keeps the last digest).
- **Events**: `plugin.fact.updated` once per stored batch (`plugin_id`, `certname`, `names`, `removed`, `computed_at`, `mode`), and `plugin.fact.stale` once per (plugin, node) when values become older than `max_stale_s`, found by a sweep every `plugins.facts.sweep_secs` (default 300, minimum 30). Writing a value again re-arms its stale notification.
- **API and UI**: `GET /plugins/facts` and `GET /plugins/{id}/facts` (`plugins:read`) return the catalog of each provider (namespace, mode, export capability state, provider status and per fact the offer, the settings, nodes, stale nodes and conflict); `PUT /plugins/{id}/facts/{name}/settings` and `GET /plugins/{id}/facts/{name}/preview?limit=` (1 to 500, default 50) need `plugins:admin`. The Plugins page has a Facts tab with the toggles, a confirmation before enabling rules and a preview plus typed confirmation before enabling export; the node Facts tab and the Facts page show a plugin badge (and `stale`), and a group rule on a plugin fact shows a "Plugin fact" warning.
- **Not in T89**: `FactValueSource::Plugin` (plugin-supplied fact templates), reading plugin facts through the host API `facts.get`, the remote-runtime host route, the `node.detail.facts` slot, the update schedule scheduler using plugin facts for group members (it keeps PuppetDB facts only), and a BDD feature (covered by unit tests in `facts.rs`, `manifest.rs`, `host.rs` and `classification.rs` and by an API integration test).

### 17.7 Phase 7 implementation notes (M25, T90: plugin reports)

Decisions taken while implementing plugin report types, export formats, annotations and datasets; where they differ from sections 12.3 to 12.7, this section prevails. The code is in `src/services/plugins/reports.rs`, `src/db/plugin_reports_repository.rs`, `src/api/analytics.rs` and `src/api/reports.rs`; the schema change is `migrations/20261101000002_plugin_reports.sql`.

- **Report types**: `contributes.report_types[]` takes `id` (plugin-id rules), `label`, `description`, `params_schema`, `handler`, `schedulable` (default true) and `requires`, under `reports:provide`; at most 32. `ReportType` gains `Plugin { plugin_id, type_id }`, stored and served as `plugin:<plugin-id>:<type-id>` in the existing `saved_reports.report_type`; the core ids and their JSON are unchanged (the enum is no longer `Copy` and serializes through its text id). Parameters live in `query_config.custom_params`.
- **Parameter schema**: a subset of JSON Schema, checked at install and on every save and run: an `object` with up to 50 `properties` of type `string`, `integer`, `number`, `boolean` or `array`, plus `required`, `enum`, `minimum`, `maximum`, `maxLength` (default 1000) and the `date` / `date-time` formats. Unknown parameters are refused and parameters are capped at 64 KB. A wrong parameter answers 400 when the report is saved or generated.
- **Jobs**: the `generate` handler (handler kind `report`, so it is metered, quota-limited and covered by the breaker) gets `{type_id, params, job_id, requested_by, max_rows}` and returns `{title?, sections}`. It runs under the plugin's fuel, memory and `timeout_ms` (default 5 s, ceiling 60 s). Larger tables can be delivered in chunks with the host API `reports.emit_rows {job_id, section, rows}` (5,000 rows per call), accepted only for a running job of the same plugin. The rows returned plus the rows emitted may not exceed `plugins.reports.max_rows` (default 100,000), and the stored result may not exceed `max_result_mb` (default 16); over a limit the job fails instead of storing a partial result. Executing a saved plugin report from the API returns the execution as `running` and finishes in a background task. Scheduled runs (`run-scheduled-reports`, which now builds the plugin runtime) and on-demand generation (`POST /analytics/generate`) wait for the result.
- **Results**: sections are `kpi` (up to 50 items), `table` (up to 100 columns), `chart` (`bar`, `line` or `pie`, up to 20 series of 5,000 points) and `text`, at most 50 per report, with ids of letters, digits, `-` and `_`. Titles, labels and text are reduced to plain text (no control characters except newline and tab) and the UI never renders them as HTML. The result is the `ReportResult` variant `report_type: "plugin"` with `type_id`, `plugin_id`, `title`, `generated_at`, `params`, `row_count`, `truncated` and `sections`. The core JSON, CSV and PDF exports render it; the CSV quotes cells and prefixes `'` to cells that would start a spreadsheet formula.
- **Retention and uninstall**: executions of plugin report types are deleted after `plugins.reports.retention_days` (default 90, 0 keeps them), checked hourly; core report types are not touched. A saved report of a plugin that is missing or disabled stays readable and can be deleted, but running it fails with "report type ... is not available". Uninstall with `purge=true` deletes the plugin's annotations and datasets.
- **Export formats**: `contributes.export_formats[]` (`id`, `label`, `content_type`, `extension` of 1 to 10 `[a-z0-9]`, `handler`) under `reports:export:format`, at most 16. The content type must be one of `application/json`, `application/sarif+json`, `application/pdf`, `application/xml`, `application/zip`, the XLSX and ODS spreadsheet types, `text/csv` or `text/plain`; HTML, SVG and script types are never accepted. The `render` handler gets `{format, result, options}` and returns `{content_base64}` or `{content}` plus an optional `filename`. The host always sends the declared content type and `Content-Disposition: attachment` with a file name reduced to `[A-Za-z0-9._-]` and the declared extension, adds `X-Content-Type-Options: nosniff`, and caps the file at `max_export_mb` (default 10). Because a WASM message is limited to 1 MiB, a result or file larger than that cannot pass through a WASM plugin today. `GET /analytics/export-formats` lists core and plugin formats, and `GET /analytics/executions/{id}/export?format=plugin:<id>:<format>` renders.
- **Annotations**: `contributes.report_annotations[]` (`key`, `type` `string`/`integer`/`float`/`bool`, `label`, `show_in` `list_column` and/or `detail_panel`, `sortable` and `filterable` only for list columns) under `reports:annotate`. The host API `reports.annotate {report_hash, key, value, severity?}` writes one value per (report, plugin, key) into `report_annotations` and `null` removes it. The value must be of the declared type, at most 16 KB, with no control characters; the hash must be 40 to 64 lowercase hex characters; the severity is one of `info`, `low`, `medium`, `high`, `critical`. Annotations are served only for enabled plugins and declared keys: `GET /reports/annotation-columns`, `GET /reports/{hash}/annotations` and `POST /reports/annotations/lookup` (up to 500 hashes). The reports list sorts and filters on them client side, on the loaded page.
- **report.received**: the core did not publish it before. A watcher polls PuppetDB every `plugins.reports.watch_secs` (default 60, 0 turns it off) for reports with a `receive_time` after a stored cursor (`plugin_report_watch`) and publishes `report.received` (`hash`, `certname`, `status`, `environment`, `noop`, `corrective_change`, `end_time`, `receive_time`), at most 500 per poll. While no enabled plugin subscribes to it, the cursor just follows the clock, so enabling a subscriber later does not replay old reports.
- **report.generated** is published for every core or plugin report generation, saved or on demand, with `report_type`, `report_id`, `execution_id`, `parameters`, `status`, `row_count`, `duration_ms` and `requested_by` (a user id or `schedule`).
- **Datasets**: `contributes.datasets[]` (`id`, `label`, `description`, `schema.columns[]` of `{name, type, label?}` with 1 to 64 scalar columns, `key` defaulting to the first column, `requires`), under `reports:provide`, at most 16. The data is held by the host (`plugin_datasets`, `plugin_dataset_rows`), not computed on demand. The owner writes it with the host API `datasets.put {dataset, rows, replace?, delete?}` (declared columns and types only, 16 KB per row, 5,000 rows per call, at most `max_dataset_rows` rows per dataset, default 100,000; an over-limit batch writes nothing). It is queried with up to 4 equality filters on columns and up to 1,000 rows per page: by the owner and by plugins holding `datasets:read` through `datasets.query`, by users who satisfy `requires` through `GET /analytics/datasets` and `POST /analytics/datasets/query`, and by the custom report builder (`custom_params.dataset`, `filter`, `limit`, giving `{dataset, columns, rows, total}`). A custom report without `dataset` still returns `{}`.
- **Authorization**: the catalogs and data follow `requires` for the signed-in user. Saving or generating a plugin report type, or a custom report on a dataset, checks that the user may use it. A scheduled run executes what was saved without a user check.
- **Not in T90**: the `report.list.columns`, `report.detail.panels`, `report.export.actions` and `reports.builder.sources` UI slots for plugin frames (the host renders annotations and datasets itself); scheduling a plugin export format as a schedule's `output_format` (schedules keep the core formats); server-side sorting and filtering of the PuppetDB report list by annotation; an `unavailable` flag on saved reports of uninstalled plugins; a dedicated retention of saved plugin reports after uninstall; the remote-runtime host routes; and a BDD feature (covered by unit tests in `reports.rs`, `manifest.rs`, `host.rs` and `models/analytics.rs` and by an API integration test).

### 17.7 Phase 8 implementation notes (M26: advanced classification)

- **Expression language (decision 15)**: a custom JSON AST, not CEL: `src/services/classification_expr.rs`. Forms: `{"all":[..]}`, `{"any":[..]}`, `{"not":x}`, `{"fact","op","value"}`, `{"op","left","right"}` and `{"fn","args"}` (boolean functions only at expression level). Operands are `{"fact"}`, `{"fn","args"}`, `{"now":true}` or literals. Limits: depth 16, 200 nodes, 16 KiB, regex size limit 1 MiB (linear time). Ordering compares only numbers with numbers and strings with strings; `~` and `!~` need strings; a missing fact makes a comparison not match whatever the operator (use `not` for the negation). Expressions are parsed once per service instance; an invalid stored expression never matches and is reported in the explanation.
- **Compatibility**: flat `rules` are untouched; with an `expression` both apply in AND. The migration `20261102000001_advanced_classification.sql` adds `priority` (100), `expression_json` and `behavior_json` to `node_groups`; the existing BDD scenarios and the 66 pre-existing classification unit tests pass unchanged.
- **Policies implemented**: `inheritance` (inherit, independent, block, select), `priority`, `exclusive_set`, `match_mode` (all, any, n_of), `merge` (deep, replace, union, fail_on_conflict), and `active_from` / `expires_at`. Siblings are walked by ascending priority (stable) so the highest priority merges last and wins; in an exclusive set a pinned node wins first, then priority, then name. `independent` groups are evaluated after the normal walk and inherit only from ancestors that matched. `block` and `select` change what a group inherits, not its membership. A `fail_on_conflict` conflict keeps the first value and sets `conflict_error`. Not implemented yet: `sticky`, `events`, `on_conflict` and the `environment` policy (they need state or belong to the plugin milestones).
- **Explain and provenance**: `ClassificationService::classify_explained` returns the same result as `classify` plus `ClassificationExplain`; groups never reached are `not_evaluated`. Provenance lists the contributing groups per class and variable (the last one won, except under `fail_on_conflict`) and the environment origin.
- **Preview**: `POST /groups/{id}/preview` classifies up to 2000 nodes (sorted by certname, the rest counted as skipped) before and after the proposed change with the same instant, and lists at most 200 entering, 200 leaving and 100 changed nodes. The preview is mandatory in the UI, not enforced by the API.

### 17.8 Phase 9 implementation notes (M27: classification extensions for plugins)

Decisions taken while implementing T94 to T96; where they differ from section 13, this section prevails. The code is in `src/services/plugins/classification.rs`, `src/services/classification_expr.rs`, `src/services/classification.rs`, `src/db/plugin_classification_repository.rs` and `src/api/plugin_classification.rs`; the schema change is `migrations/20261103000001_plugin_classification.sql`.

- **Manifest**: `contributes.classification` takes `functions` (`id`, `args` of `string|number|bool|list|any`, `returns`, `handler`), `operators` (`id`, `arg_types` for the left and right operand, `handler`), `membership_providers` (`id`, `label`, `refresh.cron`, `max_stale_s` default 3600, `on_stale`, `churn_limit_pct` default 20, `max_members` default 10,000, `params_schema`, `handler`), `group_templates` (`id`, `group_by: "fact('<path>')"`, `max_groups` default 100, `requires_approval` default true) and `merge_strategies` (`id`, `handler`). Ids are lower case letters, digits, `_` and `-`, starting with a letter. Each section needs its capability (`classification:operators` for functions and operators, `classification:membership`, `classification:templates`, `classification:behaviors`); `group_behaviors` and `transformers` (and with them `classification:inject`) are accepted by the schema and refused by validation, because plugin-defined group policies and post-merge injection are not part of this milestone. The operator `symbol` of section 13.5 is not used: a plugin operator is written by its full name.
- **Naming**: a plugin function, operator or merge strategy is always `plugin:<plugin-id>:<id>`: `{"fn": "plugin:acme-cmdb:semver_ok", "args": [...]}`, `{"op": "plugin:acme-cmdb:cidr_contains", "left": ..., "right": ...}`, `"merge": "plugin:acme-cmdb:unique_list"`. Core names are unchanged, and a core name can never be shadowed.
- **Calls**: a handler of kind `classification` receives `{kind: "function", id, args}` and answers `{value}`, `{kind: "operator", id, left, right}` and answers `{result: bool}`, or `{kind: "merge", id, key, current, incoming}` and answers `{value}`. They go through the same governor as every handler (metrics, quota, circuit breaker). The call runs under `plugins.classification.fuel_per_call` (the lower of the plugin's own limit and this one, default 5,000,000) and `call_timeout_ms` (default 200); the total spent on plugin calls for one node is capped by `node_budget_ms` (default 20) and reset for every node. Results of pure calls are cached in memory by `(plugin, version, handler, input)` for `cache_ttl_secs` (default 300, at most `cache_entries`, 8 KB per value). The classifier itself stays synchronous: a plugin call blocks one worker of the multi-thread runtime (`block_in_place`), and on any other runtime plugin calls are unavailable instead of blocking it.
- **Unavailable means no match, and fails closed**: a plugin that is not enabled, a handler that fails, times out or is refused by the governor, an exhausted node budget, a wrong answer type or a function whose arity no longer matches make the call unavailable. The whole expression that needed it then does not match, **also under `not`**, so a plugin outage never turns a negated condition into a match. A fact of another type than the function declares is not a failure: the function does not apply, the value is missing and the comparison does not match, as for a missing fact. An unavailable merge strategy falls back to `deep` for that key. This replaces the per-group `freeze`, `fail_closed` and `fail_open` choice of section 13.8 for functions and merges (there is no `fail_open`); membership has its own policy. Every unavailable call is listed in the `degraded` array of the explanation (`?explain=true`) and published as `classification.degraded`, at most once per reason every five minutes. The `classification.changed` event is not published (the audit of changes caused by plugin facts from M25 is unchanged).
- **Saving a group**: a group whose expression uses a plugin function or operator, whose merge is a plugin strategy or that is dynamic is checked against the enabled plugins: unknown names, a wrong number of arguments, a function that does not return a boolean used as a condition, an unknown provider are refused with HTTP 400. Later, when the plugin is disabled or uninstalled, the stored group is not touched: it is unavailable (never matches) and `GET /api/v1/plugins/classification` lists it under `unavailable`.
- **Group kinds** (`behavior.kind`, stored in `behavior_json`, so no column on `node_groups`): `static` (the only kind before M27, nothing is serialized for it), `dynamic` and `generated`. `behavior.membership {plugin_id, provider_id, params}` binds a dynamic group to a provider; `behavior.owner_plugin_id` and `behavior.generated {instance_id, key}` are written by the host only and refused in any create or update request. A dynamic group matches a node that is in its materialized member list (and passes the environment filter and the parent rule of the tree); its rules and expression do not apply. A generated group cannot be updated or deleted through the groups API.
- **Members and the stale policy**: members live in `plugin_group_members(group_id, certname, computed_at)`, `computed_at` being the last time the provider confirmed the member; every applied refresh confirms all members. A certname is 1 to 255 characters of letters, digits, `.`, `_`, `-` and `@`, and the group holds at most `max_members`. `keep` (default) uses the members until `max_stale_s` after the last refresh and then drops them with a `classification.degraded` alert; `freeze` keeps them whatever their age (shown as stale); `drop` additionally ignores them as soon as the last refresh failed. The classifier reads a snapshot of the table cached for five seconds and refreshed after every change.
- **Refresh**: the host calls the provider `handler` (kind `classification`, `{kind: "membership", provider, group_id, group_name, params, known_members}`) at the provider's cron, checked every `plugins.classification.refresh_tick_secs` (default 30, 0 turns the scheduler off), under `refresh_timeout_ms` (default 30,000) and with one refresh per group at a time. It answers `{members: [...]}` (replace) or `{add: [...], remove: [...]}` (patch); anything else is refused, and an empty answer changes nothing. The plugin can instead push with the host API `membership.replace|add|remove {group_id, certnames}` (capability `classification:membership`), only for dynamic groups bound to one of its own providers. A group's provider status is `never`, `ok`, `failed` or `held`.
- **Churn guard** (answers open question 17: per group, with the provider's limit): a change that adds plus removes more than `churn_limit_pct` of the current members is not applied but stored in `plugin_membership_held` (one per group, a newer one replaces it), with the certnames entering and leaving; the group keeps its members, `membership.held` is published and the hold is audited. The first load of an empty group is not limited. An administrator (`plugins:admin`) approves it, which applies exactly the stored delta, or discards it. Applied changes publish `group.membership.changed` (counts and up to 100 certnames each way) and are audited as `plugin.membership.changed` or `plugin.membership.approved`.
- **Generated groups** (answers open question 18: approval once per instance, not per group): an administrator creates an instance of a template under a parent group with a name, classes and variables (`{{key}}` is replaced in strings and keys), which is stored in `plugin_group_template_instances` and generates nothing until approved, unless the template sets `requires_approval: false`. Every `template_secs` (default 300, minimum 30) and on `POST /api/v1/plugins/classification/instances/{id}/run`, the host collects the distinct scalar values of the fact (PuppetDB, plus the non-expired values of plugin facts), keeps the first `max_groups` in sorted order and creates, updates and removes the groups `<instance name>: <value>`, each with one rule `fact = value`, a `generated` marker and `owner_plugin_id`. Values outside letters, digits, `.`, `_`, `-` and space, or longer than 100 characters, are ignored; more than 5,000 distinct values fail the run; a name already taken is skipped with a warning; going over `max_groups` records `ok (limited to N groups)` and publishes `classification.degraded`. Creating, approving, running and deleting an instance are audited, as is every reconciliation that changed groups.
- **API**: `GET /plugins/classification` (`plugins:read`: catalog, per plugin the vocabulary, providers with the status of each dynamic group, templates with instances, held updates and unavailable groups), `GET /plugins/{id}/classification`, `POST /plugins/{id}/classification/templates/{template}/instances`, `PUT|DELETE /plugins/classification/instances/{id}`, `POST .../approve` and `.../run` (`plugins:admin`); `GET /groups/{id}/members` (pinned, dynamic with `computed_at`, and rule members), `POST /groups/{id}/membership/refresh`, `GET|DELETE /groups/{id}/membership/held` and `POST /groups/{id}/membership/approve-held` (the last four that change anything need `plugins:admin`). The catalogs of section 13.7 add the plugin entries with `source: "plugin"` and `plugin_id`; core entries carry `source: "core"`. The route `PUT /plugins/host/membership/{group_id}` of section 13.7 is not added, for the same reason as the other remote-runtime host routes in M25.
- **Uninstall**: generated groups and template instances are always removed (the host owns them); dynamic groups stay, keep their last members unless `purge=true`, and use the default stale policy while their provider is missing. Disabling a plugin leaves everything in place and makes its functions and providers unavailable.
- **UI**: the Plugins page has a Classification tab (vocabulary, provider status with refresh now, held updates with a review step that lists the nodes entering and leaving, template instances with approve, run, pause and delete); the group editor has the group kind and provider (static groups show nothing while no plugin offers a provider), shows generated groups as read-only and keeps a dynamic group dynamic when it is saved again.
- **Not in M27**: plugin `group_behaviors` and `transformers` (`classification:inject`), the `sticky`, `events`, `on_conflict` and `environment` policies, the per-group `freeze` / `fail_open` degradation choice, a rate limit on membership updates, the `classification.changed` event, the slots `group.detail.panels`, `group.rule.editors`, `group.members.columns` and `classification.explain.panels`, a visual rule editor for contributed operators (they are written in the JSON expression editor), and a BDD feature (covered by unit tests in `classification.rs`, `classification_expr.rs` and `manifest.rs`).

### 17.9 Phase 10 implementation notes (M28: secret providers)

- **Resolver** (`services/secrets.rs`): `SecretRef` parses `secret://<provider>/<path>[#<key>][?version=<n>]`; `SecretResolver::resolve(ref, ctx)` is the only code that talks to providers and returns the value plus a `SecretAccess` for the audit (requester, purpose, provider, path, result, never the value). `Secret` prints `[REDACTED]`, is zeroized on drop and has no `Serialize`. Errors are `Invalid`, `NotFound`, `Denied`, `Unavailable` and `Timeout`, with stable codes. The provider trait is synchronous because the built-in providers read local state and must work while the configuration loads.
- **Providers**: `env` (`secret://env/NAME`) and `file` (`secret://file//abs/path`: absolute, no `..`, resolved through symlinks before the `secrets.file_allowed_dirs` check, regular file, at most 64 KB, one trailing newline removed). Neither has versions. `#key` selects a field of a JSON object value.
- **Configuration**: after the file and the environment overrides are applied, `AppConfig::load` resolves every `secret://` string (only when there is one; otherwise the configuration is not touched) and fails the load, naming the field and the reference, when one cannot be resolved. Values are bound at startup; there is no hot reload. The accesses are audited (`secrets` / `secret.resolved`) once the database is up.
- **API**: `GET /api/v1/secret-providers` and `POST /api/v1/secret-providers/{id}/test` (`plugins:admin`; the value is never returned; tests are audited as `secret.tested`).
- **Not in M28**: resolution for plugins and users (the context model exists and denies them, the `secret_grants` table and the `secrets:resolve:<prefix>` capability are not wired), the host API `secrets.resolve`, `remote` secret providers, the TTL cache and stale-while-error window (the built-in providers are local and need none), references inside `plugin_config` values and a BDD feature (covered by unit tests in `secrets.rs` and `config/mod.rs`).

## 18. Deferred: multi-tenant and marketplace

Out of scope for now. What was recorded, so that coming back does not require redoing work:

**Multi-tenant**
- The core already has `organizations` and `organization_id` in several tables (`migrations/20251218000001_multitenancy.sql`), and `AuthUser.organization_id` (`src/middleware/auth.rs`), but it has **not been audited** whether all handlers filter by organization, and **PuppetDB nodes have no organization column**. This is a precondition for any per-tenant scoping.
- Planned for later: global package, per-organization installation/permissions/config/data; `db:own` database per (organization, plugin); `org_id` in the Host API context and in the event envelope; per-organization telemetry; per-organization branding (`organization_branding`: logo, colors, fonts), since today there is only a light/dark theme.
- To avoid blocking: the implicit Host API context is a structure (today `plugin_id`, `version`) to which `org_id` can be added; no plugin API takes identifiers of data owned by someone else as a parameter; `plugins`, `plugin_grants`, `plugin_config`, `plugin_kv` would gain `org_id` in the primary key.

**Marketplace**
- Planned for later: catalog with search/categories/ratings, signed index, official and private registry (Puppet installations are often isolated from the internet), review and publication, central revocation, canary across tenants.
- To avoid blocking: the `.ovxp` package and the ed25519 signature already exist; installation by upload/URL uses the same validation the marketplace would use; `plugin_versions` already stores hash, signature and revocation flag.

## 19. Open questions

1. ~~**wasmtime vs Extism** (§3.1)~~ Resolved by the M18 PoC: wasmtime accepted, about +1.7 to +2.7 MB compressed in the packages and +103 s on a clean build; no RPM/DEB constraint (PLUGIN_POC_RESULTS.md).
2. **Plugin languages in v1**: only Rust and TypeScript (via jco) or also Go/Python?
3. ~~**`module` (Module Federation) in the FGV context** (inherited): allow it, or build it out?~~ Answered in M31: allowed, off by default (`plugins.allow_trusted_modules: false`) and only for a plugin version an administrator trusted (§17.13).
4. ~~**Synchronous interceptors** (§9.2): really needed, or does notify-only serve the known use cases?~~ Answered in M31: added, restricted to a host catalog of interceptable events (§17.12).
5. **Default quotas** (memory 64 MB, kv 10 MB, 2 s per call): initial values to be calibrated with a real plugin.
6. **Installation without a marketplace**: accept upload and URL, or only a local server directory (more restrictive)? Mandatory signing (§4.3) already reduces the upload risk.
7. **Who holds the OpenVox project signing key** (`builtin` keys) and how is it rotated?
8. **Two-approver rule** for adding a trusted key (§4.3): on by default or optional?
9. **WASM and non-HTTP protocols** (§11.5): v1 with only `http.fetch`, or add a `net:connect` capability (TCP+TLS with a host:port allowlist) so that WASM plugins can speak LDAP/RADIUS?
10. **Default MFA policy** (§11.3): opt-in by policy, or mandatory for administrative roles from the start?
11. **MFA asserted by the IdP** (§11.4): accept the SSO's `amr`/`acr` as meeting the policy, so as not to ask for MFA twice?
12. **WebAuthn behind a reverse proxy** (§11.6): how to define the RP ID and allowed origins when the WebUI serves under more than one hostname?
13. **Plugin facts and PuppetDB** (§12.2): keep the facts only in the host, or allow a plugin to send facts to PuppetDB (appearing to any PuppetDB consumer)? The proposal is host only.
14. **Facts exported to agents** (§12.2): is the delivery path (`/facter/export` via `facts.d`, script or pluginsync) already defined in FGV operations, or does it need to be designed?
15. **Expression language** (§13.3): answered in M26, our own JSON AST (§17.7).
16. **Hot path limits** (§13.2): are the 20 ms per-node plugin budget and the expression limits realistic for the current fleet? Measure with a real volume.
17. ~~**Churn guard** (§13.3): is 20% a good default? Should it be per group or global?~~ Answered in M27: per group (the provider's `churn_limit_pct`), default 20% (§17.8).
18. ~~**Generated groups** (§13.3c): can automatic creation be approved once per template, or does each new group require approval?~~ Answered in M27: once per template instance (§17.8).
19. **Heavy reports** (§12.3): do the 100,000-row limit and the maximum time cover the current analytical reports? Are there reports that exceed it today?

### 17.10 Phase 11 implementation notes (M29: authentication pipeline)

- **Code**: `services/auth_pipeline/` (`mod.rs` pipeline, `factors.rs` the `AuthFactor` trait with TOTP, recovery and WebAuthn, `policy.rs`, `store.rs`, `oidc.rs`, `crypto.rs`, `totp.rs`, `config.rs`) and `api/auth_pipeline.rs`. Migration `20261104000001_auth_pipeline.sql` adds `auth_challenges`, `user_factors`, `auth_policies`, `auth_flow_state`, `user_identities` and `amr`/`acr` on `auth_sessions`.
- **Session authority**: the session row holds `amr`/`acr`; the JWT copy is informational. Step-up reads the row, refresh keeps the levels, step-up revokes the old session.
- **Factor state**: records are sealed with ChaCha20-Poly1305 (key derived from `auth.mfa.factor_key` or `jwt_secret`); factors return updated state and the host writes it with compare-and-set, so a replayed TOTP step or recovery code loses. Recovery codes are one record holding argon2 hashes.
- **Policies**: conditions are `roles` and `providers` (all non-empty lists must match); the highest required level among enabled policies applies. Network and new-device conditions are not implemented.
- **OIDC**: configured under `auth.mfa.oidc`; discovery and JWKS are fetched per login without caching. A successful callback redirects to `/saml-callback` (tokens) or `/login?challenge_id=` (second factor needed), as SAML does.
- **Not in M29**: plugin `AuthProvider`/`AuthFactor` runtimes, LDAP/AD (M30), group-to-role mapping, single logout, WebAuthn UI, a QR image (the API returns the `otpauth://` URI).

### 17.11 Phase 12 implementation notes (M30: directory providers)

- **Code**: `services/directory/` (`mod.rs` the `DirectoryTransport` trait and `Directory`, which holds the security logic over any transport; `ldap.rs` the `ldap3` transport behind the Cargo feature `ldap`, on by default; `fake.rs` an in-memory server for tests that parses and evaluates RFC 4515 filters, including `LDAP_MATCHING_RULE_IN_CHAIN`; `escape.rs` RFC 4515/4514 escaping, login parsing and AD value decoding; `mapping.rs`; `service.rs` linking, provisioning, deactivation and the sync run; `config.rs`), `services/directory_sync_scheduler.rs` and `api/directories.rs`. Migration `20261105000001_directories.sql` adds `users.directory_id`, `users.deactivated_at`/`deactivated_reason`, `api_keys.revoked_at`, `auth_role_mappings`, `directory_role_grants` and `directory_sync_runs`.
- **Configuration** (`auth.directories`, validated at startup): `ldaps://`, or `ldap://` with StartTLS, certificates always verified against `ca_file` (or the system store); plain `ldap://` only on loopback; service account mandatory (`bind_password` usually `secret://`); server failover, connect and per-operation timeouts, RFC 2696 paging, referrals never followed (the `EntriesOnly` adapter drops them).
- **Login order**: the local account is tried first; when the name is not a local account with that password (or is a directory account, which has no local password), the enabled directories are tried in configuration order. The first directory that finds the user decides; one that is down is skipped. Every failure is the same `401`. A directory identity is linked by `(directory id, objectGUID | entryUUID | nsUniqueId)` in `user_identities`, never by name or e-mail; a name or e-mail already used by another account blocks provisioning (`username_conflict`, `email_already_registered`). The directory id is the `provider` of the pipeline, so MFA policies match it and break-glass stays local-only.
- **Search-then-bind**: empty passwords (and NUL) are refused before any network call; user input is escaped; an unknown, ambiguous, disabled, expired or locked account costs one dummy bind with a random DN and password (never the user's); AD state comes from `userAccountControl`, `accountExpires` and `msDS-User-Account-Control-Computed` (falling back to `lockoutTime`), 389-ds `nsAccountLock` and OpenLDAP `pwdAccountLockedTime`. Accepted logins: `user`, and `user@realm` / `REALM\user` for the realms listed in `domains`.
- **Roles**: `auth_role_mappings` by group DN (normalized), SID or objectGUID; reconciled at every login, provisioning and sync. `directory_role_grants` records what a directory granted, so only those roles are removed; manual roles are untouched and `super_admin` can never be mapped or granted. With `deny_without_role` (default) a user with no role at all is refused and never created.
- **Deactivation**: users are never deleted. `AuthService::deactivate_user` sets `deactivated_at`, revokes all sessions and API keys in one transaction; it is enforced at login (`start_login`), challenge verification, every authenticated request and refresh (`ensure_auth_session_active` joins `users`), and API key authentication. A successful directory login or sync reactivates the account; revoked keys stay revoked. Password reset by e-mail and password change are refused for directory accounts.
- **Sync**: one run per directory at a time; refreshes identity fields and roles, deactivates accounts missing or disabled in the directory, reactivates returning ones and creates users who match a mapping. A listing error, or an empty listing while active accounts exist, fails the run without changes. Each run writes `directory_sync_runs`, the audit entry `directory.sync` and the event `directory.sync.finished`. The scheduler ticks every minute and runs directories whose `sync.interval_secs` (minimum 300) elapsed.
- **API** (`users:admin`; changes need step-up): `GET /api/v1/directories[/{id}]` (never the bind password), `POST /directories/{id}/test`, `GET /directories/{id}/users|groups?q=`, `POST /directories/{id}/users/provision`, `POST /directories/{id}/sync[?wait=true]`, `GET /directories/{id}/sync-runs`, `GET|POST|PUT /directories/{id}/role-mappings`, `DELETE /directories/{id}/role-mappings/{mapping_id}`. `GET /auth/providers` lists enabled directories as `credentials` providers. User responses carry `directory_id` and `active`.
- **UI**: a Directories admin page (test, sync now, history, mapping CRUD with group search); the Users page marks directory and deactivated accounts and shows their identity as read-only; Profile hides the password change of directory accounts. The login page is unchanged.
- **Not in M30**: incremental sync (`uSNChanged`, DirSync), Global Catalog / multi-domain forests (configure one directory per domain), `tokenGroups`, nested groups on non-AD servers, connection pooling (each operation opens a connection), the `UserProvider` runtime for `remote` plugins, editing directories from the UI (they come from `config.yaml`), a step-up dialog in the UI, manual deactivation of local accounts, and a BDD feature (covered by unit tests and `tests/integration/directory_tests.rs`, plus `ldap3` transport tests for TLS refusal, failover and timeouts).

### 17.12 Phase 13 implementation notes (M31, T104: restricted interceptors)

Decisions taken while implementing T104; where they differ from §9.2, this section prevails. The code is in `src/services/plugins/interceptors.rs` (catalog, dispatcher, telemetry, limit check), `src/services/plugins/invoke.rs` (`HandlerKind::Interceptor`, the parsed interceptors in the hook index), `src/services/plugins/manifest.rs` (validation), `src/api/plugin_interceptors.rs`, and the call sites in `src/services/plugins/facts.rs` and `src/api/groups.rs`. There is no schema change.

- **Manifest**: `events.intercept: [{type, priority (default 100), filter, handler (default on_intercept)}]`. Only exact events of the host catalog are accepted (no patterns), at most one interceptor per event per plugin, and the declaration has no field for the fail mode, the timeout or what may be changed, so a plugin cannot choose them (an unknown field is refused). The filter uses the M21 filter language over the payload and is evaluated by the host before the plugin is woken.
- **Capability** (decision: a new capability, not a reuse of `events:subscribe`): `events:intercept:<event>`, one per event, risk `high`, described on the approval screen with the operation, the 50 ms limit and what a failure does. `events:subscribe` is medium risk and notify-only; an interceptor can stop or change a core operation, so it needs its own, per-event approval, and an update that intercepts a new event adds a capability and waits for approval (§6.2). The capability must name an event of the catalog. Approval is re-read on every call for `wasm` and `remote` plugins (an optional capability that is not approved keeps the interceptor out of play); `builtin` plugins are not gated, as elsewhere. The policy ceiling applies to every runtime, so `events:intercept:*` in `plugins.policy.denied_capabilities` turns all interceptors off.
- **Catalog** (versioned with the plugin API; served by the admin API): `before.node.classify` (payload `{certname, scope, environment, facts}`, may veto or change `facts`, **fails open**) `before.group.change` (payload `{action, organization_id, group_id, group_name, actor, change}` with `action` one of `create`, `update`, `delete`, `add_rule`, `delete_rule`, `pin`, `unpin`, veto only, **fails closed**) and `before.user.update` (payload `{organization_id, user_id, actor, current: {username, email}, proposed: {username, email}, password_changed, force_password_change}`, never a password, veto only, **fails open**). M32 adds `before.bolt.job.run` (§17.21). All have a 50 ms timeout and at most three interceptors. Fail open for classification because the ENC serves every agent run and a slow plugin must not stop it (the M27 principle); fail closed for group changes because the event is a policy gate; fail open for user updates so that a broken plugin cannot lock administrators out of user management. Interceptable events are hooks, not bus events: they are never published to the outbox.
- **Answers**: the handler (kind `interceptor`) receives `{type, schema_version, fail_mode, payload}` and answers `{"decision": "allow"}`, `{"decision": "veto", "reason": "..."}` (reason cleaned to one line of at most 200 characters) or `{"decision": "alter", "changes": {...}}`. Changes are only accepted for the fields the event lists; for `before.node.classify`, `changes.facts` is an object of 1 to 32 top-level fact names (lowercase identifiers), never one of the names reserved for fact namespaces in §17.6 (`certname`, `clientcert`, `catalog_environment`, `environment`, `trusted`, `server_facts`, `facts`, `facterversion`, `puppetversion`, `openvox`), at most 16 KB in all; a name replaces that top-level fact. Anything else (unknown decision, unknown field, a change the event does not allow) is a failure of the interceptor.
- **Chain**: interceptors run one after the other by ascending priority, then plugin id, each seeing the payload as changed by the previous ones. A veto stops the chain. A failure (error, trap, governor refusal, invalid answer, input over 512 KB, or an answer that arrives after the deadline) is skipped on a fail-open event and stops the chain on a fail-closed one. Every call goes through `PluginManager::invoke` (governor admission, quota, metrics, circuit breaker) under the event's timeout, with the plugin's `timeout_ms` replaced by 50 ms and its fuel capped at 5,000,000; an answer that arrives later than 50 ms is discarded as a timeout, because built-in handlers cannot be preempted and the WASM wait has a grace period. The worst case added to one operation is therefore about 150 ms.
- **Limit**: enabling a plugin, or activating a new version of an enabled one (upgrade, approval, rollback), is refused with `409 interceptor_limit` when an event already has three interceptors; the message names them. Plugins isolated by the circuit breaker keep their place, because they come back on their own. If more than three are ever in play (for example after a manual database change), only the first three in run order run and the listing marks the rest `active: false`.
- **Wiring**: `before.node.classify` runs inside `classify_with_plugin_facts`, so it covers `GET /nodes/{certname}/classification`, the agent routes `/classify` and `/environment`, and `GET /facter/export/{certname}` with a template. The changed facts apply to the classification with and without plugin facts (the M25 influence signature is unchanged). A veto answers `409` on all of them, including the agent routes. Bulk views (group members, analytics, the preview of a group change) do not run interceptors, because they classify many nodes at once; they show the classification before interception. `before.group.change` runs in the seven group mutation handlers after authorization and validation and before anything is stored; a veto answers `409`, a missing answer `503` without the plugin's error. Changes made by the host itself (generated groups, dynamic members) are not intercepted. `before.user.update` runs in `PUT /api/v1/users/{id}` after authorization and the directory guard and before anything is stored (so before the username and e-mail uniqueness checks), only when the username, e-mail, a temporary password or the forced-change flag changes; a veto answers `409`. The same handler publishes `user.updated` with `source: admin` and `changed_fields` after a successful change (SCIM publishes the same event with its own payload).
- **Audit**: vetoes (`plugin.interceptor.vetoed`) and fail-closed refusals (`plugin.interceptor.refused`) are audited with the event, version, subject and reason or error. With a user (group changes) every one is audited; without one (agent runs, which repeat every few minutes) the same decision about the same subject is audited once per five minutes. Alterations and fail-open failures are not audited per call; they are counted in the telemetry, a fail-open failure is logged at most once per five minutes per interceptor, and alterations are logged at debug level with the changed field names only.
- **Telemetry**: the governor counts the calls under the kind `interceptor` (hourly rollups, breaker, `openvox_plugin_invocations_total{kind="interceptor"}`). In addition, per event and plugin, in memory since the process started: calls, allowed, altered, vetoed, failures, timeouts, skipped (filter or grant), failed open, failed closed, total and maximum time, last error and last call. Prometheus adds `openvox_plugin_interceptor_decisions_total{event,plugin,decision}`, `openvox_plugin_interceptor_fail_mode_total{event,plugin,mode}` and `openvox_plugin_interceptor_duration_seconds` (summary).
- **API**: `GET /api/v1/plugins/interceptors` and `GET /api/v1/plugins/interceptors/{event}` (`plugins:read`) list the catalog and, per event, the interceptors of the enabled plugins in run order with priority, handler, filter, position, `active`, `granted` and the telemetry. Only counters, never a payload.
- **Not in T104**: a UI for the listing (API only), interceptors for other operations (node removal, report ingestion, plugin lifecycle), per-interceptor audit of alterations, persistence of the dedicated counters across restarts (the governor rollups persist), counting invalid answers as breaker failures (the governor sees a successful call), the `remote` runtime, and a BDD feature (covered by unit tests in `interceptors.rs` and `manifest.rs` and by an API integration test in `tests/integration/plugin_tests.rs`).

### 17.13 Phase 13 implementation notes (M31, T105: trusted module pages)

Decisions taken while implementing T105; where they differ from §5.2, §8.3 and §17.1, this section prevails. The code is in `src/services/plugins/modules.rs` (SRI, approval and withdrawal, the admin view), `src/services/plugins/registry.rs` (module entries), `src/services/plugins/ui_assets.rs` (session kinds and response headers), `src/api/plugin_modules.rs` and, in the frontend, `components/plugins/moduleLoader.ts`, `TrustedModule.tsx` and `ModuleTrustPanel.tsx`; the schema change is `migrations/20261106000001_plugin_module_trust.sql`.

- **Off by default**: `plugins.allow_trusted_modules` (default `false`, read at startup; a warning is logged when it is on). While it is off, module contributions are never listed, no module session is issued, nothing is served and trusting answers `409 trusted_modules_disabled`. Packages with module contributions still install and their other contributions work; existing approvals are kept but inert.
- **Manifest**: `render: module` takes `src` (a `.js` or `.mjs` file of the package: the ES module entry, typically the Module Federation `remoteEntry.js`), `integrity` (`sha384-<base64>` or `sha512-<base64>`, one value without options; `sha256` is refused) and optional `expose` (`./Name`, default `./Page`). `integrity` and `expose` on other render kinds are refused. A plugin that declares `auth:provider`, `auth:factor`, `auth:credentials` or `users:provider` cannot declare a module (§11.9). Whenever a package is read (preflight, install and every load) the host hashes `src` again and refuses the package (`invalid_manifest`) on a mismatch, so a signed package with a wrong SRI never installs and a tampered one never loads.
- **Who is trusted** (decision): only an explicit, audited approval of one version by an administrator. First-party plugins (signed by a `builtin` key) are not trusted implicitly: there are no embedded project keys yet (open question 7), and an implicit path would let an update run new unsandboxed code that nobody approved.
- **Approval**: `POST /api/v1/plugins/{id}/module-trust` (`{password, version?}`) needs `plugins:trust`, because it widens what runs without a sandbox, as adding a signing key does, and the acting user's password (the step-up of §17.1). Only the active version can be trusted (`409 version_not_active`); the package is verified again (pinned hash, signature, trust store, revocation) and its SRI rechecked (`422 module_integrity_mismatch`); authentication plugins are refused (`422 auth_plugin_not_trustable`), as is a version without module contributions (`422 no_module_contributions`). The approval is stored in `plugin_module_trust` with the version, the package hash, the module entries with their SRI, who and when. `DELETE /api/v1/plugins/{id}/module-trust` withdraws it; this only narrows what runs, so `plugins:admin` is enough (as is `plugins:trust`) and no password is asked; it answers `404` when nothing is trusted. Both are audited under `plugin_trust` (`plugin.trust.module_trusted`, refused attempts included, and `plugin.trust.module_untrusted`) and published as events of the same name.
- **Re-approval**: the approval is bound to the version and its package hash. It is removed, audited with `reason: version_changed` or `version_revoked` and actor `system`, when another version becomes active (update by install, by hand, in a batch or by the scheduler, approval of a pending version, rollback) and when the trusted version is revoked; uninstall removes it too. A failed activation keeps the previous approval, going back to a version trusted earlier needs a new approval, and disabling and enabling the same version keeps it.
- **Serving**: the registry adds a module only for an enabled plugin whose stored package is the trusted one, while the flag is on, and checks the SRI against the bytes once more (4 MiB limit). The slot listing returns the contribution with `integrity` and `expose`. `POST /api/v1/plugins/ui/modules` (`{plugin_id, contribution_id}`; any signed-in user who can see the contribution) returns `{url, integrity, expose, version, expires_in_secs}` with a one-hour token like the M23 ones, bound to the plugin, version and contribution and of kind `module`: a module token is refused by the iframe asset route and the reverse. `GET /api/v1/plugins/ui-modules/{token}/{src}` serves only that entry file, with `Content-Type: text/javascript; charset=utf-8`, `X-Content-Type-Options: nosniff`, `Cross-Origin-Resource-Policy: same-origin`, no CORS header, `Cache-Control: private, no-store`, `Referrer-Policy: no-referrer`, `X-OpenVox-Integrity` and a CSP `default-src 'none'; frame-ancestors 'none'; sandbox` that keeps the file inert when opened directly; a request whose `Sec-Fetch-Site` is present and not `same-origin` is refused. Disabling, revocation, an integrity failure at the periodic check, the circuit breaker, a withdrawal or a new version rebuild the registry, so the next session or file request answers 404. As with iframes, a page that already imported the module keeps it until it is reloaded.
- **Loading (frontend)**: `TrustedModule` asks for a session when the contribution first renders and loads the module with `React.lazy` inside `Suspense` and an error boundary, so a failing module shows "This content could not be loaded" and the rest of the page keeps working. The loader refuses anything but a valid `sha384`/`sha512` SRI, a URL of the host module route and a valid `expose`, and the component refuses a session whose SRI differs from the one listed with the slot. The file is fetched with `fetch(url, {integrity})`, which the browser rejects on a mismatch, then, where `modulepreload` is supported, preloaded with the same `integrity` so the module map holds the verified module, and only then imported with `import(url)`. A browser without `modulepreload` fetches the file again for the import; the server serves the same bytes, checked against the same SRI. The host page CSP is unchanged (`script-src 'self'` allows the import; no `blob:` source is needed). A module is loaded once per plugin version, contribution and SRI.
- **Module contract**: the entry is either a Module Federation container (an ES module exporting `init(shareScope)` and `get(name)`, as built by webpack 5 or `@module-federation/vite` with an ES module library type) or a plain ES module with a default export. The host calls `init` with a share scope holding its own `react`, `react-dom`, `react-dom/client` and `react/jsx-runtime` (one eager version each, so they are singletons), then `get(expose)`, and renders the `default` export with the props `{context, host}`: `context` is `{user: {username}, locale, theme, slot, params, plugin_id, contribution_id}` and `host` offers `navigate(path)` and `notify(level, text)`. The SRI covers only the entry file, so the entry must be self-contained: chunks it loads would not be integrity checked and the module route does not serve them.
- **Admin UI**: the plugin details dialog lists the module contributions with their SRI and shows whether the configuration allows them, the approval (version and who) or why the plugin can never be trusted, a "Trust version" action with the password for `plugins:trust`, and "Withdraw trust" for plugin administrators.
- **Not in T105**: a dedicated origin or a per-module CSP (a trusted module runs under the host page's CSP and with the signed-in user's access), integrity of further chunks, approving a staged or pending version in advance, an expiry for approvals, a two-person rule, use of the `plugins.trusted` column of §15 (the approval lives in `plugin_module_trust`), and a BDD feature (covered by unit tests in `modules.rs`, `manifest.rs`, `ui_assets.rs` and `config/mod.rs`, API integration tests in `tests/integration/plugin_tests.rs`, and vitest tests for the loader, the component and the admin panel).

### 17.14 Phase 13 implementation notes (M31, T106: inbound SCIM)

Decisions taken while implementing T106; where they differ from §11.2, §11.5 and §11.9, this section prevails. The code is in `src/services/scim/` (`config.rs`, `tokens.rs`, `filter.rs` the filter and PATCH path grammar, `resources.rs` the attributes and their JSON, `patch.rs`, `mapping.rs`, `store.rs` provisioning, deactivation, memberships, roles and SSO links, `schemas.rs` the discovery documents), `src/api/scim.rs` (the service and its gate), `src/api/scim_admin.rs` and, in the frontend, `pages/Scim.tsx`; the schema change is `migrations/20261107000001_scim.sql` (`scim_tokens`, `scim_users`, `scim_groups`, `scim_group_members`).

- **Built in, not a plugin** (decision): SCIM is a host service, like the M30 directories, rather than a `users:provider` plugin. The inbound side needs routes without a session, which §9.4 only allows as signed webhooks or host `/auth/*` flows; a host service keeps the token custody, the isolation from local accounts and the deactivation path in the core. A SCIM-capable `UserProvider` runtime for `remote` plugins stays possible later.
- **Mount point** (decision): `/api/v1/scim/v2` rather than `/scim/v2`, so the service sits beside the API, keeps the API cache headers and needs no change to the SPA fallback. It is mounted outside the public and protected routers: it has neither the session middleware nor the login rate limit (1 request per second per address), which would break the bursts of an initial provisioning cycle. The admin API is `/api/v1/scim` (status, tokens, groups, mappings), which does not overlap with `/api/v1/scim/v2`.
- **Configuration**: `auth.scim` (`enabled`, default `false`, `rate_limit_per_minute` 600, `max_auth_failures_per_minute` 10, `max_body_bytes` 1 MiB, `max_page_size` 200, `max_token_lifetime_days`, `base_url`, `sso_provider`, `sso_link_attribute`), validated at startup. While SCIM is disabled every request under `/api/v1/scim/v2` answers a SCIM `404`. The directory id `scim` is reserved.
- **Gate**: every request, discovery included, needs `Authorization: Bearer ovscim_<id>_<secret>`; no cookie, session, JWT or API key is accepted and a SCIM token opens nothing else. The secret is 32 random bytes, stored as a domain-separated SHA-256 hash (the secret has full entropy, so a slow hash adds nothing), compared in constant time, and an unknown id costs the same hash and comparison. Expired and revoked tokens fail like unknown ones; the reason only reaches the audit entry `scim.auth_failed` (with the token id when the token is well formed, never the secret) and the log. After `max_auth_failures_per_minute` failures an address gets `429` for the rest of the minute; a valid token then spends from its own `governor` budget (`429` with `Retry-After`). The body is read with a `max_body_bytes` limit (`413`), and a body that is not `application/scim+json` or `application/json` gets `415`. `last_used_at` is written at most once a minute per token.
- **Tokens**: issued, rotated and revoked by administrators (`users:admin` and step-up, like the M30 mappings) from the SCIM Provisioning page; shown once. Rotation replaces the secret of the same token at once and keeps a future expiry unless a new lifetime is given; a change without downtime is a second token, then a revocation. With `max_token_lifetime_days` an expiry is required and capped.
- **Accounts**: a SCIM user is a `users` row with `directory_id = 'scim'`, the M30 password placeholder and the legacy role `directory`, so every M30 rule applies unchanged: no local login, no password change or reset, identity fields read-only in the admin API and UI, deactivation enforced on login, refresh, sessions and API keys. The SCIM `id` is the user id; `externalId` is unique among SCIM users (also deleted ones). Only `userName`, `externalId`, `name.givenName|familyName|formatted`, `displayName`, one e-mail (primary, else work, else first) and `active` are stored; other attributes and extension schemas are accepted and ignored, `password` is never stored, and `groups` is read-only. Without an e-mail the account gets `<id>@scim.invalid`, which is never returned.
- **Isolation from the break-glass account**: every read and write is restricted to SCIM accounts, so local and directory accounts are not listed, found or changed (`404`). A `userName` or e-mail used by any other account, compared without case, is `409 uniqueness`: SCIM never takes over an account by name. Group members must be SCIM accounts that are not deleted (`400 invalidValue` otherwise), and `super_admin` can never be mapped or granted.
- **Single sign-on**: SCIM accounts sign in through `sso_provider`. With `saml` the account gets `auth_provider = saml` and `users.external_id` = the linked value (the NameID the SAML flow looks up); with an OIDC provider id the value is written to `user_identities` as `(provider, sub)`, which is how M29 pre-provisions an OIDC account. The linked value is `userName` or `externalId` (`sso_link_attribute`); a value linked to another account is `409`. Links are rewritten when the value changes and removed by DELETE.
- **Lifecycle**: `active: false` (PATCH, including Entra's string `"False"`, or PUT) calls `AuthService::deactivate_user` (sessions and API keys revoked in one transaction), audited `scim.user_deactivated`, event `user.deactivated`; `active: true` reactivates (revoked keys stay revoked). DELETE deactivates too, removes the memberships, the SCIM-granted roles and the SSO link, and marks `scim_users.deleted_at`: the resource answers `404` and the account is kept for audit and ownership. A POST with the externalId of a deleted account (or its userName when neither has an externalId) brings that account back with the same id; any other clash is `409`. Events: `user.created`, `user.updated` (with the changed attributes and `reactivated`) and `user.deactivated` (`reason` `inactive` or `deleted`), actor `system` with id `scim:<token id>`.
- **Groups and roles**: groups (`displayName` unique without case, `externalId` unique) only exist to be mapped. Mappings reuse `auth_role_mappings` with `directory_id = 'scim'` and the kinds `display_name` (without case), `external_id` and `scim_group`; grants reuse `directory_role_grants` and `directory::mapping::reconcile`, so only mapped roles are granted, only SCIM-granted roles are removed and roles assigned by hand stay. Reconciliation runs at once for the users a change touches: membership changes, a rename (every member), a group deletion, a user deletion and every mapping change (all SCIM users). Nested groups are refused.
- **Protocol**: Users and Groups support GET (list and one), POST, PUT, PATCH and DELETE. The filter grammar of RFC 7644 §3.4.2.2 is complete (`eq ne co sw ew gt ge lt le pr`, `and`, `or`, `not`, grouping, value paths; `id`, `externalId` and `meta.version` compare with case, the rest without); an `eq` on `userName`, `externalId`, `id`, `emails` or `displayName` narrows the query, other filters are evaluated in memory over at most 100,000 resources (`400 tooMany` beyond). Pagination is `startIndex` and `count` (capped to `max_page_size`, `0` returns only `totalResults`), ordered by creation; `attributes` and `excludedAttributes` work on top-level attributes. PATCH accepts `add`, `replace` and `remove` in any letter case, with or without a path, value filters such as `emails[type eq "work"].value` and `members[value eq "<id>"]`, Entra's `remove` with a value list, and paths prefixed by the core schema URN; at most 1,000 operations. A user PATCH answers `200` with the resource, a group PATCH `204` with the new `ETag`. Every resource has `meta.version` (`W/"<n>"`, raised on every change, including membership changes for the users concerned), sent as `ETag`; `If-Match` (weak comparison, `*`) guards PUT, PATCH and DELETE (`412`) and `If-None-Match` answers `304`. Errors use the `urn:ietf:params:scim:api:messages:2.0:Error` schema with `scimType` (`invalidFilter`, `invalidSyntax`, `invalidPath`, `noTarget`, `invalidValue`, `mutability`, `uniqueness`, `tooMany`) and `application/scim+json`.
- **Audit**: under the resource type `scim`: `scim.auth_failed`, `scim.token_created|rotated|revoked`, `scim.user_created|updated|deactivated|deleted`, `scim.group_created|updated|deleted`, `scim.roles_changed` and `scim.mapping_created|deleted`, with the token id and name and the client address, never a secret or a request body.
- **Admin UI**: the SCIM Provisioning page (`users:admin`) shows whether SCIM is enabled, the tenant URL, the SSO provider, user, group and token counts, the last request and recent activity; issues tokens (shown once), rotates and revokes them; maps groups to roles (never `super_admin`); lists the pushed groups with their members and roles. The Users page shows SCIM accounts as directory accounts (`directory_id: scim`).
- **Not in T106**: `/Bulk`, `/Me`, `POST /.search`, sorting, the enterprise user extension, password synchronization, nested groups, more than one e-mail per user, a per-token scope or organization (SCIM users go to the default organization), a grace period for rotated secrets, an outbound SCIM client, and the `UserProvider` contract for plugins. Covered by unit tests in `src/services/scim/` and `src/api/scim.rs`, API integration tests in `tests/integration/scim_tests.rs`, a BDD feature over the filter, PATCH and mapping logic (`tests/features/scim_provisioning.feature`) and vitest tests for the page.

### 17.15 Plugin second factors (T116: H-1, H-2 and H-9 of the mfa-fido2 module)

Decisions taken while implementing T116; where they differ from §11.7 and §17.10 ("Not in M29: plugin `AuthFactor` runtimes"), this section prevails. The code is in `src/services/plugins/auth_factors.rs` (registry, adapter and wire format), `src/services/plugins/manifest.rs` (`contributes.auth_factors`), `src/services/plugins/host.rs` (`crypto.random`) and `src/services/auth_pipeline/mod.rs` (availability).

- **Manifest**: `contributes.auth_factors: [{id, kind, label, amr, enrollment, fields}]` is optional and `api_version` stays 2. It needs `auth:factor` declared and not optional, the `wasm` or `builtin` runtime and at most 4 factors. `id` is `[a-z][a-z0-9-]`, 1 to 32 characters, not ending in `-`; `kind` is `otp`, `webauthn` or `push`; `amr` is `otp` or `hwk`, the methods that reach level 2 (`rcv` and `mfa` are the host's); `enrollment` is `host-managed` or `external` (the host stores the record in both cases today); `fields` holds up to 8 names `[a-z][a-z0-9_]`; `label` is 1 to 64 characters. Authentication plugins still cannot contribute `module` UI (§17.13).
- **Qualified id** (H-9): `<plugin-id>:<factor-id>` is the `FactorDescriptor.id`, the id in `factors[]`, the `factor_id` of the factor routes and challenges and the `user_factors.kind` of the records. Plugin and factor ids cannot contain `:` and no built-in id does, so a plugin can never shadow `totp`, `recovery`, `webauthn` or another plugin's factor; `AuthPipeline::with_plugin_factors` also drops an unqualified or duplicate id. Records are read by kind, so a plugin only receives the records of its own factor.
- **Registry**: `PluginFactorRegistry` belongs to the `PluginManager` and is rebuilt from the hook index on every `reload`, so it follows enable, disable, uninstall, version activation, the circuit breaker and the integrity checks. `AuthPipeline::for_state(&AppState)` builds the per-request pipeline from the built-in factors and a snapshot of the registry (`PluginManager::auth_factors`); `AuthPipeline::new` keeps the built-ins only. Before every call the adapter checks again that the factor is registered, that the plugin is enabled with the same active version, that `plugins.policy` does not deny `auth:factor` and, for other runtimes than `builtin`, that the capability is approved.
- **Invocation**: handler kind `factor` with the handlers `begin_enroll`, `complete_enroll`, `begin_challenge` and `verify`, through `PluginManager::invoke` (quota, circuit breaker, metrics under the kind `factor`) and under the runtime's `timeout_ms`; a late answer is discarded.
- **Inputs**: enrollment handlers get `{factor, user_id, username, existing: [{id, data}], pending: {id, data} | null, now_unix, response?}`, challenge handlers `{factor, user_id, username, records: [{id, data}], flow_state: string | null, now_unix, response?}`. `factor` is the local factor id (a plugin may contribute several); `response` is the client body of `complete_enroll` and `verify`. `now_unix` is also sent for enrollment (H-3).
- **Answers**: `begin_enroll` `{client, mode: {pending: v} | {immediate: v}}`; `complete_enroll` `{data, label?}`; `begin_challenge` `{client, flow_state?}`; `verify` `{outcome: "verified", amr, updates?: [[record id, data]]}`, `{outcome: "failed", retryable}` or `{outcome: "pending"}`. Any handler may answer `{error: {kind: "unavailable" | "invalid" | "internal", code}}`, mapped one to one onto `FactorError`; the code is passed on when it matches `[a-z0-9_.-]{1,64}`, else it becomes `plugin_error`. Unknown fields are refused.
- **Fail closed**: a refusal (quota, breaker, busy, disabled, unapproved), a trap, a timeout, a late answer and a malformed answer all become `FactorError::Unavailable("factor_unavailable")`, logged with the plugin, version, factor, handler and failure class, never with a payload. `verify` yields `Verified` only for an exact `verified` answer with the factor's declared `amr` and updates of records it was given, each at most once. A `label` over 64 characters or with control characters is `invalid_label`; `flow_state` is limited to 64 KiB. Sealed records, compare-and-set, single-use challenges, the IP and User-Agent binding and `max_attempts` are unchanged.
- **Availability**: the pipeline offers and counts only the enrolled kinds whose factor is registered (`AuthPipeline::available`). A user whose enrolled factors are all unavailable is refused at login with `403 factor_unavailable` (audited as `auth.login_denied`), never through the break-glass path, which stays for accounts with nothing enrolled; step-up answers `503 factor_unavailable`; and `require_step_up` still counts every enrolled factor, so an outage never waives step-up. As a side effect, records of the built-in WebAuthn factor are no longer offered while `auth.mfa.webauthn` is not configured.
- **`crypto.random`** (H-2): `{len}` from 1 to 64 answers `{bytes}` in base64url without padding, from the operating system CSPRNG (`rand::rngs::SysRng`, the rand 0.10 name of `OsRng`). It needs the low-risk capability `crypto:random` and counts against the 1000 host calls per invocation; another length answers `invalid` and a failing entropy source `unavailable`.
- **Not in T116**: the ceremony `purpose` in the challenge context (H-4), a `random` field in the contexts (replaced by `crypto.random`), stable codes and i18n for the errors the host raises (H-8), the WebAuthn browser client (H-5), factors on the `remote` runtime and plugin `AuthProvider`s. Covered by unit tests in `auth_factors.rs` (WAT guests and a builtin plugin), `manifest.rs` and `host.rs`, API integration tests in `tests/integration/auth_pipeline_tests.rs` and a BDD feature (`tests/features/plugin_auth_factors.feature`).

### 17.16 Plugin API routes (T117: H-7, OQ-9 and OQ-21 of the mfa-fido2 module)

Decisions taken while implementing T117; where they differ from §4.2 (`api_routes`) and PLUGIN_SYSTEM.md §9, this section prevails. The code is in `src/services/plugins/routes.rs` (declarations, matching, rate limits, admission, invocation and wire format), `src/api/plugin_routes.rs` (HTTP), `src/services/plugins/manifest.rs` (validation), `src/services/plugins/invoke.rs` (`HandlerKind::Route`, `DelegatedActor`) and `src/services/plugins/wasm.rs` and `host.rs` (audit actor). There is no schema change.

- **Manifest**: `contributes.api_routes: [{method, path, handler?, requires?, rate_limit?, step_up?}]`; unknown keys are refused and `api_version` stays 2. It needs the new medium-risk capability `api:routes`, declared and not optional, the `wasm` or `builtin` runtime, at most 32 routes and a plugin id that is not a static segment under `/api/v1/plugins/` (`trust`, `ui`, `events`, `jobs`, `facts`, ...). `method` is `GET`, `POST`, `PUT`, `PATCH` or `DELETE`. `path` is `/` and 1 to 8 segments (at most 128 characters), each a fixed segment `[a-z0-9][a-z0-9_-]` or a whole-segment parameter `{[a-z][a-z0-9_]}`; the first is fixed and not a core segment (`config`, `enable`, `jobs`, `webhooks`, ...), and two routes of one method may not have the same shape. `handler` defaults to `on_request`; `rate_limit` is `<n>/s`, `<n>/min` or `<n>/h` with `n` from 1 to 10000 (default `60/min`); `requires` names a core permission that exists or one of the plugin's own (`plugin.<id>.*`); `step_up` defaults to false. `request_schema`, `response_schema` and `openapi` (PLUGIN_SYSTEM §9) are not supported.
- **Mounting**: `/api/v1/plugins/{id}/{*rest}` for the five methods (HEAD runs the GET route), behind the authentication middleware, so there is no unauthenticated plugin route. Core routes under `/api/v1/plugins/` are static segments and always win in the router; the host also refuses core first segments and reserved ids when it resolves a request. A raw path with `%2F`, `%5C` or `%00`, an empty or a dot segment never matches; fixed segments rank before parameters.
- **Checks, in order**: (1) the route belongs to the active version of an enabled plugin, `plugins.policy` does not deny `api:routes` and, except for builtin plugins, the capability is approved, else `404 not_found`, the same answer as an unknown plugin or route; (2) `requires`: none means any signed-in user, a plugin-owned permission means plugin administrators (as for slots, until plugin permissions can be assigned to roles), a core permission goes to RBAC and anything else is denied, else `403 forbidden`; (3) the rate limit per route and per user (in memory, pruned on every reload), else `429 rate_limited` with `Retry-After`; (4) `step_up: true` runs `require_step_up` (`401 step_up_required`); (5) the query: the credential keys `token`, `access_token`, `api_key` and `apikey` are dropped, at most 32 keys, none repeated, keys up to 64 and values up to 1024 bytes, else `400 invalid_request`; (6) the body: at most 256 KiB (`413 request_too_large`), `application/json` (`415 unsupported_media_type`) and valid JSON (`400 invalid_json`). Admission is checked again right before the call.
- **Invocation**: handler kind `route` through `PluginManager::invoke` (quota, circuit breaker, metrics under `route`) under the runtime's `timeout_ms`; a late answer is discarded. Guest request: `{"kind":"route","handler":"<handler>","input":{...}}`.
- **Input**: `{method, route, params, query, body, user: {id, username, organization_id, roles}, request_id, now_unix}`. `route` is the declared path, `params` the decoded parameters, `query` the filtered query as strings, `body` the JSON or `null` and `roles` the role names of the session. No header, cookie, token, session id, IP address or e-mail address is passed.
- **Answer** (inside the ABI `{"ok": ...}`): `{status?, body?}`; unknown fields are refused, so a plugin cannot set headers. `status` defaults to 200 and must be 200, 201, 202, 204, 400, 403, 404, 409, 413, 422 or 429: 401, 3xx and 5xx stay the host's, so a plugin can neither imitate a step-up demand nor redirect. A 204 has no body. Every answer carries `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`.
- **Fail closed**: a refusal (quota, breaker, busy), a trap, a timeout and a late, malformed or out-of-set answer are `503 plugin_unavailable` with a fixed message, logged with the plugin, version, method, route, request id and failure class, never a payload.
- **Audit actor (OQ-21)**: `HandlerCall` and the WASM `HostContext` carry a `DelegatedActor {user_id, organization_id, username}` that the host sets from the authenticated request for route calls only; the WASM runtime drops it for any other kind. An `audit.write` during a route call is stored with that user and organization, nothing in the request (`user_id`, `actor`, ...) can change it, and outside route calls entries still have no user. The host also audits every non-GET route call as `plugin.route.invoked` (resource type `plugins`) with the user, version, method, route, status and request id.
- **Not in T117**: per-route body limits, request and response schemas, the OpenAPI merge, routes on the `remote` runtime (the reverse proxy of PLUGIN_SYSTEM §9), plugin permissions assignable to roles, `events.publish` with the delegated actor and a route listing in the admin API. Covered by unit tests in `src/services/plugins/routes/tests.rs` (a builtin plugin and WAT guests) and a BDD feature that goes through the HTTP router (`tests/features/plugin_api_routes.feature`).

### 17.17 Enrollment grace windows (T118: OQ-12 of the mfa-fido2 module)

Decisions taken while implementing T118; where they differ from §11.3 and §17.10 (break-glass as the only way around a policy), this section prevails. The code is in `src/services/auth_pipeline/grace.rs` (windows), `src/services/auth_pipeline/mod.rs` (login, enrollment and step-up), `src/middleware/auth.rs` (session scope and the gate), `src/api/auth_pipeline.rs` and, in the frontend, `components/auth/EnrollmentSession.tsx`; the schema change is `migrations/20261109100000_auth_enrollment_grace.sql` (table `auth_enrollment_grace`, column `auth_sessions.scope`).

- **Configuration**: `auth.mfa.enrollment_grace_secs`, default `0` (disabled: a user with nothing enrolled under a policy is denied `403 mfa_enrollment_required`, as before), otherwise 60 to 604,800 (seven days); another value is refused at startup. `auth.mfa.enrollment_grace_on_policy` (default `false`) also grants one window the first time a policy stops a user with nothing enrolled.
- **Windows**: granted by `POST /api/v1/users/{id}/factors/reset` (reason `factor_reset`, actor the administrator; the answer gains `enrollment_grace: {expires_at, reason}` or `null`) or, with `enrollment_grace_on_policy`, at the first denied login of an account that never had a window of any kind (reason `policy`, actor `system`). At most one window is open per user (partial unique index); a new reset closes the open one as `superseded` and ends its sessions. The expiry is fixed when the window is granted. A window closes as `enrolled` at the first enrolled factor (from any session), `expired` when a login finds it past its expiry and `exhausted` after 10 enrollment-only logins. A user can never open, extend or re-open a window: once it is closed, only an administrator's reset opens another. Rows are kept as history.
- **Login**: only the password login (`POST /api/v1/auth/login`, local and directory accounts) can open an enrollment-only session; single sign-on redirects (OIDC, SAML) keep the denial (`AuthPipeline::start_login` never opens one, `start_login_allowing_enrollment` does). When a policy requires level 2 and nothing is enrolled, the local super-administrator break-glass path is checked first and is unchanged, then the window, then the denial. Enrolled but unavailable factors stay `403 factor_unavailable`, never a window. Each login spends one use of the window with a compare-and-set `UPDATE` that checks the cap, the expiry and closure at once.
- **Enrollment-only session**: the login answers `202 {status: "enrollment_required", session_scope: "enrollment", access_token, token_type, expires_in, user}` without a refresh token. The session row has `scope = 'enrollment'`, `acr = 1` and the provider's `amr`; it lasts at most 15 minutes and never past the window, its token carries no roles, and a new enrollment-only login revokes the previous one of the same user.
- **Gate**: the session row is the authority. `ensure_auth_session_active` refuses an enrollment-only session (`403 enrollment_only_session`), so refresh, optional authentication and any code that only asks whether a session is active fail closed. `auth_middleware` is the only place that accepts one (`active_session_scope`), and only when the method and axum's `MatchedPath` are `GET /api/v1/users/me/factors`, `POST /api/v1/users/me/factors/{factor_id}/enroll/begin` or `POST .../enroll/complete` (the routes are declared with the same constants); every other protected route, plugin API routes included, answers `403 enrollment_only_session`, and the `AuthUser` extractor checks again. An unknown scope value is refused. `require_step_up` and `start_step_up` refuse the session, so it never satisfies step-up or level 2, and recovery codes cannot be enrolled on their own from it (they come with the first factor).
- **End of the session**: the first enrolled factor (`complete_enroll`, or a `begin_enroll` in immediate mode) closes the window and revokes every enrollment-only session of the user; `enroll/complete` answers `reauthenticate: true` with the recovery codes. The user signs in again and passes the normal challenge; sealed records, compare-and-set, single-use challenges, the IP and User-Agent binding and `max_attempts` are unchanged.
- **Audit** (resource type `auth`): `auth.enrollment_grace_granted` (`window`, `target`, `reason`, `actor`, `expires_at`, `ttl_secs`, `superseded`), `auth.enrollment_grace_login` (`window`, `reason`, `provider`, `logins`, `session_expires_in`, `window_expires_at`), `auth.enrollment_grace_consumed` (`window`, `factor`, `sessions_revoked`), `auth.enrollment_grace_expired`, `auth.enrollment_grace_exhausted` (`alert: true`), and `auth.login_denied` with `enrollment_grace` set to `expired`, `exhausted` or `not_offered_for_provider`.
- **Frontend**: the login page keeps the enrollment-only token in memory only (never stored, never a signed-in state), shows an "Add a verification method" panel with the security-key enrolment of the profile (`SecurityKeys` with `onEnrolled`), the recovery codes once, then the sign-in form again.
- **Rollback**: the migration is additive. After downgrading the binary: drop the indexes `idx_auth_enrollment_grace_open` and `idx_auth_enrollment_grace_user` and the table `auth_enrollment_grace`, run `ALTER TABLE auth_sessions DROP COLUMN scope` (SQLite 3.35 or later) and delete version `20261109100000` from `_sqlx_migrations`.
- **Residual risk**: while a window is open the password alone enrolls the account's factor (trust on first use). Keep windows short, reset only on a verified request and watch `auth.enrollment_grace_login` and `auth.enrollment_grace_consumed`.
- **Not in T118**: enrollment-only sessions through SSO redirects, a TOTP enrolment screen (the web UI enrolls WebAuthn factors; TOTP stays API-only), an admin listing or revocation of windows, notifying the user, and a grace-specific limit per address (the login rate limit applies). Covered by unit tests in `grace.rs`, `config.rs` and `middleware/auth.rs`, API integration tests in `tests/integration/auth_pipeline_tests.rs` (module `enrollment_grace`), a BDD feature (`tests/features/enrollment_grace.feature`) and vitest tests (`enrollment-session.test.tsx`).

### 17.18 Declarative panels and the authentication slots (T119: H-6 and OQ-8 of the mfa-fido2 module)

Decisions taken while implementing T119; where they differ from §5.2, §8, §17.1 and §17.4 (the declarative format), this section prevails. The code is in `src/services/plugins/ui_spec.rs` (format and validation), `src/services/plugins/slots.rs` (catalog), `src/services/plugins/manifest.rs` and `package.rs` (install-time checks), `src/services/plugins/registry.rs` and `src/api/plugins.rs` (contribution detail), `src/api/plugin_routes.rs` (shared permission check) and, in the frontend, `components/plugins/DeclarativeRenderer.tsx`, `DeclarativeData.tsx`, `declarativeSpec.ts` and `declarativeContext.ts`, `pages/Profile.tsx` and `pages/Settings.tsx`. There is no schema change. The structure is published as JSON Schema in `docs/architecture/plugin-declarative-spec.schema.json`; the Rust validator is normative and adds the cross-field rules below.

- **Slots**: `profile.security` (context `user`, the username) is mounted on the Profile page below the host's security keys section; `admin.auth` (no context) is an Authentication tab of Settings that appears only when the server lists at least one `admin.auth` contribution for the user. Both are now `mounted: true` and carry two new catalog flags: `declarative_only` (both: `render: iframe` and `module` are refused at install, so no plugin markup or script can imitate a host security prompt there) and `requires_permission` (`admin.auth`: a contribution without `requires` is refused). Visibility is unchanged from §17.1: the registry and the contribution endpoint filter by `requires` on the server; a plugin-owned permission is held by plugin administrators until plugin permissions can be assigned to roles.
- **Format**: a spec is one block; `layout` is `markdown`, `notice`, `stats`, `table`, `detail`, `form` or `stack` (nesting at most 4, at most 32 blocks, file at most 64 KiB). Every block may have `title` (120) and `description` (500). Unknown keys are refused everywhere. Static content keeps working as before (`table.rows`, `stats.items[].value`, `detail.fields[].value`, `markdown.content`); the old table key `data_source` is refused, use `source`.
- **Binding**: `source: {route, path?, params?, query?}` reads a `GET` route of the plugin's own `api_routes` (exact declared path); `path` picks the data inside the answer (`credentials`, `items`); `query` adds static query values (credential keys such as `token` refused). `stats.items[].key`, `detail.fields[].key`, `table.columns[].key`, `notice.when` and `table.filters`/`paging`/`row_actions` need a `source`. Paths are dotted names of `[A-Za-z0-9_-]` (8 segments at most, no `__proto__`, `prototype` or `constructor`). Values are shown with `format` (`text`, `number`, `boolean`, `date`, `datetime`, `list`, `status`), `labels` (value to text), `tones` (`status` only: `neutral`, `info`, `success`, `warning`, `danger`; the chip always shows text, never colour alone) and `empty` (text for a missing value).
- **Actions and forms**: `row_actions`, `actions` (table and detail) and `form.submit` call a `POST`, `PUT`, `PATCH` or `DELETE` route of the plugin: `{id, label, method, route, params?, fields?, confirm?, danger?, success?, when?}`. Each `{param}` of the route takes `row.<path>` (the default in row actions and in actions of a bound detail block) or `context.<key>` of the slot (the default elsewhere); any other source, or a context key the slot does not have, is refused. `fields` (`text`, `textarea`, `number`, `checkbox`, `select`, `json`; `required`, `min_length`, `max_length`, `min`, `max`, `options`, `default`, `placeholder`, `help`, `initial` to prefill from the row) become the JSON body `{name: value}` (`json` fields are parsed, empty optional fields left out); a `DELETE` sends no body. `danger: true` and every `DELETE` must declare `confirm: {title?, message, confirm_label?}`, which the host shows in a dialog before the call. `when: {key, equals | not_equals | in}` shows a row action only for matching rows. Tables may declare `filters` (sent as query parameters) and `paging: {cursor_param, next_key}`; forms may declare `result.fields` shown from the answer.
- **Validation**: every declarative spec of a package is validated whenever the package is read (preflight, install and every load, like the module SRI of §17.13), so a bad spec refuses the package with `422 invalid_manifest` and one problem per finding, located in the JSON (`spec 'ui/admin-auth.json' of contribution 'security-key-admin': spec.blocks[3].row_actions[0].route: POST /admin/credentials/{credential_ref}/suspnd is not one of the plugin's api_routes`). Markdown links must point to host routes (`/nodes`), never a scheme, `//` or `/api`. The registry validates again when it is built and skips a contribution whose spec fails, never serving it half-checked.
- **Who may do what**: `GET /api/v1/plugins/ui/contributions/{plugin}/{id}` now also answers `routes: [{method, path, allowed, step_up}]` for the routes the spec uses, `allowed` being the same check the route itself applies (`requires`). The UI hides actions and forms whose route is not allowed and shows a notice instead of data it may not read; the route still checks on every call, so this is a convenience, not the enforcement point.
- **Rendering (sandbox)**: host components only, every value is React text (no `dangerouslySetInnerHTML`, no plugin HTML, CSS or JavaScript), links only to host routes (a react-router link; other link targets are shown as plain text). Data and actions go only through the host API client (`pluginsApi.callPluginRoute`) to `/api/v1/plugins/<id><filled path>`: the path is built from the declared template, each parameter encoded as one segment, and checked again (no `.`/`..`, encoded separators, query or scheme) before the request, so the session, the `401 step_up_required` retry through the step-up dialog and the error handling are the host's. Error answers show a host message per status; a plugin's own `message` is shown as text only for 400, 409, 413 and 422 and when it is at most 300 characters. The iframe CSP, the egress allowlist and the iframe bridge are unchanged.
- **Accessibility and language**: tables have a caption from the title and column headers (`scope="col"`), every form field has a label (required, help and error text tied with `aria-describedby`/`aria-invalid`), action dialogs are modal (`role="dialog"`, labelled and described, focus moved in, trapped and returned, Escape cancels), results and errors are announced (`role="status"`/`role="alert"`). Host text uses the frontend catalog (`plugin_ui.*`, `settings.authentication_*`); spec text is shown as written by the plugin.
- **Not in T119**: plugin message catalogs (`<plugin>.*` keys from the package `i18n/*.json`, follow-up H-8), charts, row selection and bulk actions, sorting, a JSON editor for `json` fields, the configuration form generated from `config_schema` (SPEC 13.4 "host plugin settings"), and declarative specs on the `remote` runtime. Covered by unit tests in `src/services/plugins/ui_spec/tests.rs`, `slots.rs`, `manifest.rs` and `package.rs`, a BDD feature through the HTTP router (`tests/features/plugin_declarative_ui.feature`) and vitest tests (`declarative-panels.test.tsx`, `declarative-renderer.test.tsx`, `plugin-auth-slots.test.tsx`), all using the mfa-fido2 example specs in `tests/fixtures/plugins/mfa-fido2-ui/`.

### 17.19 Second-factor contracts, Phase C (T120: OQ-3 to OQ-23 of the mfa-fido2 module)

Decisions taken while completing the host side of the mfa-fido2 open questions; where they differ from §17.10 and §17.15 to §17.18, this section prevails. The code is in `src/services/auth_pipeline/` (`mod.rs`, `factors.rs`, `policy.rs`, `config.rs`, `store.rs`), `src/services/plugins/auth_factors.rs` and `manifest.rs`, `src/models/plugin.rs` (`FactorAmr`), `src/api/auth_pipeline.rs` and `src/api/plugins.rs`; the schema change is `migrations/20261110100000_auth_policy_phishing_resistant.sql`. The wire format of §17.15 stays valid: every new field a plugin receives is additive and every new answer form is optional, so installed plugins keep working and `api_version` stays 2.

- **Enrollment time (H-3, OQ-3)**: `EnrollContext` gains `now_unix: u64`, set once per call by the pipeline like `ChallengeContext.now_unix`. Plugin factors receive it as `now_unix` in the `begin_enroll` and `complete_enroll` input (`{factor, user_id, username, existing, pending, now_unix, response?}`); the built-in TOTP factor checks the enrolment code at that time.
- **Ceremony purpose (H-4, OQ-4)**: `ChallengeContext` gains `purpose: ChallengePurpose` (`Login` or `StepUp`, named `login` and `step_up`), read from the challenge row the host wrote; any other stored value makes the challenge invalid (fail closed). Plugin factors receive it in the `begin_challenge` and `verify` input: `{factor, user_id, username, records, flow_state, now_unix, purpose, response?}`.
- **Multi-valued `amr` and `swk` (OQ-5)**: `acr_of` reaches level 2 when the methods contain one of `MULTI_FACTOR_METHODS` = `otp`, `hwk`, `swk`, `rcv`, `mfa`; qualifiers never do on their own (`["pwd", "pin"]` stays level 1). In the manifest `contributes.auth_factors[].amr` is one value (unchanged) or a list of at most 4 distinct values; each is a method a plugin may add (`FACTOR_AMR` = `otp`, `hwk`, `swk`) or a qualifier (`FACTOR_AMR_QUALIFIERS` = `pin`, `user`, `fpt`, `face`, `iris`, `retina`, `vbm`), and the list needs at least one method (`factor 'k': amr needs one of otp, hwk, swk`). The `verify` answer `amr` is a string or a list of distinct declared values with at least one method, e.g. `{"outcome": "verified", "amr": ["hwk", "pin"]}`; anything else is malformed (`factor_unavailable`). `FactorOutcome::Verified.amr` and `FactorDescriptor.amr` are now `Vec<String>`; descriptors serialize one value as a string (as before) and several as a list. Every value is added to the session's `amr`.
- **Phishing-resistant policies (OQ-6)**: decision: a policy flag, `require_phishing_resistant` (column `auth_policies.require_phishing_resistant`, migration `20261110100000`, default `0`), rather than `required_factors` (a list of factor ids would tie policies to plugin ids that can be uninstalled; phishing resistance is a property of the ceremony). It needs `required_acr: 2`; `required_acr: 3` stays refused. Internally the policy demands level 3, `ACR_PHISHING_RESISTANT`. A factor qualifies when `FactorDescriptor.phishing_resistant` is true: `kind` is `webauthn` (the host runs an origin-bound WebAuthn ceremony) and its `amr` holds `hwk` or `swk` (`PHISHING_RESISTANT_METHODS`); a one-time code, even from a hardware token, never does. Descriptors serialize the flag (`"phishing_resistant": true|false`). Sign-in: at level 3 the challenge offers only qualifying available factors and `required_acr: 3`; `begin` and `verify` refuse any other factor with `400` before it runs, without spending an attempt; a qualifying verification records `acr: 3` (only when the challenge required it, so sessions outside such a policy keep `acr: 2`). A user with enrolled factors of which none qualifies follows the T118 path: an enrollment-only session during a grace window, else `403 phishing_resistant_factor_required` (audit `auth.login_denied` with that reason); when an enrolled factor is unavailable the answer is `403 factor_unavailable` instead, since that factor may be the qualifying one. Break-glass is unchanged (only for accounts with nothing enrolled). In an enrollment-only session such a user may only enroll a qualifying factor (`403 phishing_resistant_factor_required`). Step-up: `AuthPipeline::step_up_level` is 2, or 3 when an enabled policy whose role condition matches requires phishing resistance, whatever its provider condition (the session does not record its provider, so the stricter answer wins); `require_step_up` answers `401 step_up_required` with `required_acr: 3`, `POST /auth/step-up` offers only qualifying factors and answers `403 phishing_resistant_factor_required` when there is none.
- **Stable factor error codes (H-8, OQ-10)**: decision: a coded variant, not a code on every variant, so built-in and test factors that construct `Unavailable`, `Invalid` and `Internal` keep compiling. `FactorError::Coded {kind: FactorErrorKind, code, message}` with `FactorErrorKind` = `unavailable | invalid | internal`; `FactorError::coded(kind, code, message)` replaces an unsafe code (not `[a-z0-9_.-]{1,64}`) with `plugin_error`; `kind()` and `code()` work on every variant (`factor_unavailable`, `factor_invalid`, `factor_internal` for the uncoded ones). A plugin's `{"error": {"kind", "code"}}` becomes `Coded` with that code as code and message (the message was the code before, so nothing changes for people reading it). `PipelineError::Factor {kind, code, message}` carries it to the API: `503 {"error": "service_unavailable", "code": "factor_unavailable", "message": "<code>", "details": {"factor_error": {"kind": "unavailable", "code": "<code>"}}}` and `400 {"error": "bad_request", "code": "factor_invalid", "message": "...", "details": {"factor_error": {"kind": "invalid", "code": "<code>"}}}`; `internal` stays `500` "Authentication failed" without details (the code goes to the log). `code` stays the category, so clients that switch on `factor_unavailable` keep working. In `verify`, any `invalid` error is still a retryable failure answered as `401 factor_failed` (no enumeration at authentication). The web UI reads `details.factor_error.code` (`factorErrorCode`) and shows `auth.factor_error.<code>` from the host catalog when it exists, else the category message.
- **Step-up freshness (OQ-13)**: `auth.step_up.max_age_secs` (`AuthConfig.step_up: StepUpConfig`), `0` (default) or 60 to 2,592,000 seconds, refused at startup otherwise. `AuthPipeline::step_up_check` (used by `require_step_up`) passes a session at the step-up level only when `now - auth_sessions.created_at <= max_age`; an unreadable time counts as stale. No schema change: every second-factor verification (login challenge or step-up) issues a new session, and a refresh keeps the session row, so `created_at` is the time of the last verification (for a session whose level came from an identity provider's `mfa`, the sign-in time). Answer: `401 {"code": "step_up_required", "details": {"required_acr", "step_up", "reason": "max_age", "max_age_secs"}}`. A user with no usable factor still passes, an enrollment-only session is still refused.
- **Step-up before adding a credential (OQ-14)**: `AuthPipeline::adding_needs_step_up(user, factor_id)` is true when the user holds a verified record of that factor id; `enroll/begin` and, again, `enroll/complete` then run `require_step_up` (this generalises the earlier rule for replacing recovery codes). Every enrolled credential (pending completed or immediate) writes the audit entry `auth.factor_enrolled` `{factor, record, additional}` and publishes the core event `auth.factor.enrolled` `{user_id, factor, record_id}` (actor `user`, the username), the hook a notification can use. Notifying the user is a follow-up: the host op `notify.send` is still refused, so the host sends nothing itself.
- **Rename (OQ-15)**: `PATCH /api/v1/users/me/factors/{id}` with `{"label": string}` (unknown keys refused) renames the caller's own verified record: the label is trimmed and must be 1 to 64 characters without control characters (`400 {"code": "factor_invalid", "details": {"factor_error": {"kind": "invalid", "code": "invalid_label"}}}`), another user's, an unknown or a pending record is `404`, success answers `200 {"id", "label"}` and writes the audit entry `auth.factor_renamed` `{factor, record, label}`. Decision: no step-up (the label is cosmetic and the record keeps its data), and the route is not on the enrollment-only allow-list. The plugin is not called; a plugin that keeps a nickname in its own database reconciles from the host record or offers its own route.
- **`auth.factor.removed` (H-10, OQ-20)**: `AuthPipeline::remove_factor` (behind `DELETE /api/v1/users/me/factors/{id}`) and `remove_all_factors` (behind `POST /api/v1/users/{id}/factors/reset`) delete with `DELETE ... RETURNING` and publish, in the same transaction (`EventBus::publish_in_tx`, so the event exists only if the removal commits), one core event `auth.factor.removed` per verified record: payload `{user_id, factor, record_id}` only (`factor` is the factor id, qualified for plugins, e.g. `mfa-fido2:security-key`), actor `{kind: "user", id: <username of the acting user>}` (the owner, or the administrator for a reset). Pending enrolments publish nothing. The audit entries `auth.factor_removed` and `auth.factors_reset` are unchanged. A plugin subscribes with `events.subscribe: [{type: auth.factor.removed}]` and reconciles its index (SPEC section 10.5).
- **Disabled and uninstalled plugin factors (OQ-23)**: `AuthPipeline::usable_kinds(user)` is `FactorStore::usable_kinds` without the qualified kinds whose plugin has no row in `plugins` (uninstalled) or is in the state `disabled`; it replaces the store call in sign-in, step-up (`start_step_up`, `step_up_check`) and the first-factor check of `enroll/complete`. Records are kept, so a re-enable restores them. This changes §17.15 ("`require_step_up` still counts every enrolled factor") for administrator decisions only: a plugin in any other state (`error` after the circuit breaker, `installed`, `update_pending`, an enabled plugin with a withdrawn `auth:factor`) keeps its factors counted, so outages still fail closed (`403 factor_unavailable` at sign-in, `503` at step-up). A user whose only factors are excluded is treated as having none: the enrollment path at sign-in (break-glass for a local super administrator, a grace window, else `mfa_enrollment_required`), and step-up lets them through as it does every user without a factor. Warning, never blocking: after a disable or uninstall `AuthPipeline::users_without_usable_factor(plugin)` lists the active users with a verified record of the plugin's factors and no usable factor left; when there is one, the audit entry `plugin.users_without_usable_factor` (resource `plugins`, `{actor, count, user_ids (first 100), alert: true}`) is written and the answer carries `warnings: [{"code": "users_without_usable_factor", "message": "1 user has no usable second factor left: viewer", "count", "users" (first 20 names)}]`: `POST /api/v1/plugins/{id}/disable` adds it to the plugin detail, `DELETE /api/v1/plugins/{id}` answers `200 {"uninstalled", "warnings"}` instead of `204`. The Plugins page shows it.
- **Delegated audit actor (OQ-21)**: done in T117 (§17.16), no change: covered by `audit_entries_of_a_route_call_carry_the_calling_user_only` in `src/services/plugins/routes/tests.rs` and the scenario "Audit entries written during a route call carry the calling user" of `tests/features/plugin_api_routes.feature`.
- **Not in T120 (follow-ups)**: notifying the user of a new credential (OQ-14) waits for a `notify.send` host operation; `auth.factor.enrolled` is the hook. Plugin message catalogs (H-8, OQ-10): the web UI does not resolve `<plugin>.*` keys such as `mfa_fido2.error.<code>` from a package's `i18n/*.json`, which needs a served, validated catalog per plugin version and locale; it shows host messages for host codes and the category message otherwise. `/.well-known/webauthn` for Related Origin Requests when the WebUI serves several registrable domains (OQ-18): the host would serve `{"origins": [...]}` built from configuration, with the relying-party settings of `auth.mfa.webauthn` (and a plugin's) extended to several origins. A `metrics.inc` host operation for plugin-defined Prometheus counters (OQ-22): a declared allow-list of counter names and label keys in the manifest, a new low-risk capability, bounded label cardinality, exported under `openvox_plugin_custom_total{plugin, name, ...}`. Also not done: an enrollment-only session through single sign-on, and recording the sign-in provider on sessions (step-up applies phishing-resistance policies by role whatever their provider condition). Covered by unit tests in `src/services/auth_pipeline/` (`mod.rs`, `factors.rs`, `policy.rs`, `config.rs`), `src/services/plugins/auth_factors.rs`, `manifest.rs` and `src/api/auth_pipeline.rs`, API integration tests in `tests/integration/auth_pipeline_tests.rs`, BDD scenarios tagged with the open question in `tests/features/plugin_auth_factors.feature`, and vitest tests (`enrollment-session.test.tsx`, `security-keys.test.tsx`, `plugin-lifecycle-warnings.test.tsx`).

### 17.20 mfa-fido2 host dependencies: status and end-to-end check (T121)

The host side of every dependency the mfa-fido2 module lists (SPEC.md §4.2) is in place and was run end to end with a test-only stand-in of the module (`tests/fixtures/plugins/mfa-fido2-standin`: Rust for `wasm32-unknown-unknown`, real WebAuthn checks and ES256 verification), a software P-256 authenticator (`tests/integration/mfa_fido2_e2e_tests.rs`, part of `cargo test`) and Chrome's virtual authenticator against the real server and web UI (`scripts/e2e-mfa-fido2-browser.mjs`). No physical security key was used. The run, what it does not prove and the module-facing contracts are in [e2e-mfa-fido2-transcript.md](e2e-mfa-fido2-transcript.md) and [MFA_FIDO2_HOST_HANDOFF.md](MFA_FIDO2_HOST_HANDOFF.md).

| ID | Status | Contract | Section | Checked end to end |
|---|---|---|---|---|
| H-1 | done (details differ from SPEC 8.3) | `contributes.auth_factors`, handler kind `factor` (`begin_enroll`, `complete_enroll`, `begin_challenge`, `verify`) | §17.15, §17.19 | yes (A, B) |
| H-2 | answered differently | host op `crypto.random` `{len: 1..=64}` -> `{bytes}`, capability `crypto:random` | §17.15 | yes (A, B) |
| H-3 | done | `now_unix` in the enrolment input (`EnrollContext.now_unix`) | §17.19 | yes (A, B) |
| H-4 | done | `purpose: login \| step_up` in the challenge input | §17.19 | yes (A: `purpose` in the plugin audit) |
| H-5 | done | web UI WebAuthn client for factors of kind `webauthn` (sign-in, step-up dialog, profile, enrollment-only screen) | CHANGELOG (H-5) | yes (B) |
| H-6 | done | `profile.security` and `admin.auth` mounted; declarative specs bound to plugin routes | §17.18 | yes (A: contribution routes; B: panel shown) |
| H-7 | done | `contributes.api_routes`, handler kind `route`, `step_up` per route, `api:routes` | §17.16 | yes (A, B) |
| H-8 | partly done | `FactorError::Coded`, `details.factor_error {kind, code}`; plugin i18n catalogs deferred | §17.19 | yes (A 7b: `no_usable_credential`) |
| H-9 | done | qualified id `mfa-fido2:security-key` | §17.15 | yes (A, B) |
| H-10 | done | `auth.factor.removed` `{user_id, factor, record_id}` in the removal transaction | §17.19 | yes (A 9: delivered to the plugin) |

Bugs the check found, each fixed with a test: module loading and compilation were charged to the handler timeout, so the first call of a plugin version (here the `install` hook, then the first factor call) could time out (`HandlerInvoker::prepare` now runs before the clock starts, in `invoke_with_timeout` and before the late-answer checks of factors, routes and interceptors); `db.query` returned `0`, `0.0` or `""` for NULL values of typed columns (now `null`); the sign-in page showed "Request failed with status code 403" for fail-closed refusals (now host messages for `mfa_enrollment_required`, `factor_unavailable` and `phishing_resistant_factor_required`, announced with `role="alert"`). The draft `plugin.yaml` needs `api:routes` and `crypto:random`, the `unsuspend` route that `ui/admin-auth.json` uses and a `min_webui_version` this host satisfies (MFA_FIDO2_HOST_HANDOFF.md §6). Not in T121: the deferred items of §17.15 to §17.19 (plugin i18n catalogs, `notify.send`, `/.well-known/webauthn`, `metrics.inc`, SSO enrollment sessions) and an HTTP test of the `max_age` step-up answer.

### 17.21 OpenBolt orchestration (M32)

M32 adds the interceptable event `before.bolt.job.run` (payload `{organization_id, kind, name, parameter_names, targets, target_count, noop, actor}`; veto only, **fails closed** because the operation acts on nodes; the platform limits of 50 ms and three interceptors apply) and the slot `orchestration.job.panels` (context `{job_id}`). It runs in `POST /api/v1/orchestration/bolt/jobs` after authorization and before the job is stored; a veto answers `409`, a missing answer `503`. The interceptor never receives parameter values. The notify-only events `bolt.job.requested`, `bolt.job.approved` and `bolt.job.completed` carry ids, status and counts (never parameters or output). The full design is [BOLT_INTEGRATION.md](BOLT_INTEGRATION.md).

### 17.22 Plugin maintenance operations (M34)

Host side of the `system-tidy` plugin. Host operations `maintenance.purge`, `maintenance.files.list` and `maintenance.files.delete` let a plugin delete old data. Every operation follows these rules:

- **Capabilities**: `maintenance:purge:audit_log` (critical), `maintenance:purge:report_executions`, `maintenance:files:puppet_reports` and `maintenance:files:log_files`. Unknown scopes are refused at install. Plugins should declare them `optional: true` so an administrator can approve some and not others. The call goes through the usual `declared ∩ approved ∩ policy` gate, so `plugins.policy.denied_capabilities` can forbid them host-wide (an approval is then refused).
- **Background only**: accepted only when the handler kind is a job and there is no delegated user; route, event, fact and lifecycle calls answer `forbidden`. An unknown target or area answers `invalid`, never `unknown_op`.
- **Floors**: `before` (RFC 3339 UTC) later than `start of today (UTC) - floor days` answers `invalid` and deletes nothing. Built-in floors: `audit_log` 30, `report_executions` 7, `puppet_reports` 7, `log_files` 7; `plugins.maintenance.min_retention_days.<target>` can only raise them. Nothing of the current UTC day is ever deleted. The host uses its own clock.
- **Batches**: one purge deletes at most `limit` rows (1 to 10 000, lowered by `plugins.maintenance.max_rows_per_call`, default 5000), oldest first, in one transaction. File calls take at most 100 paths and directories and list at most 1000 entries.
- **Kill switch**: `plugins.maintenance.enabled: false` answers `forbidden` for every operation.
- **Host audit**: every call that deletes something writes `maintenance.purged` or `maintenance.files_deleted` (resource type `maintenance`, resource id the target or area, details `{plugin_id, version, before, deleted, skipped}`) after the deletion commits. Dry runs and listings write nothing. The plugin cannot suppress it, and an audit purge never deletes its own entry because it is written afterwards.
- **Errors**: `forbidden`, `not_configured` (a file area without its root), `invalid`, `failed` (messages never carry a path).

`maintenance.purge` takes `{target, before, limit, dry_run}` and answers `{matched, deleted, remaining}`. `audit_log` purges every organization; `plugins.maintenance.audit_keep_actions` lists actions that are never purged (exact, or a trailing `*`). `report_executions` deletes only `completed` and `failed` rows older than `before` (`COALESCE(completed_at, started_at)`); saved reports, schedules, templates and the dashboard summaries are not touched.

`maintenance.files.list` takes `{area, cursor, limit}` and answers `{entries: [{path, kind, size, modified_at}], next_cursor}`. `maintenance.files.delete` takes `{area, paths, dirs, before, dry_run}` and answers `{dry_run, deleted, dirs_removed, skipped: [{path, reason}], counts}`; every requested item appears in exactly one of the three lists. Skip reasons: `not_found`, `not_regular_file`, `not_a_directory`, `not_empty`, `outside_root`, `pattern_mismatch`, `too_recent`, `permission_denied`, `duplicate`, `io_error`.

- **`log_files`**: the host deletes directly, from `logging.log_dir`, one level, with descriptor-based traversal (`O_NOFOLLOW`, `unlinkat`). Eligible names are exactly `<logging.log_prefix>.YYYY-MM-DD` and `.gz`; the file of the current day and the un-dated file are never eligible. The listing adds `name_prefix`. With `logging.target: console` the area is empty.
- **`puppet_reports`**: the WebUI never touches these files. Requests go to the helper `contrib/prune-puppet-reports`, which runs as `puppet` behind the socket `/run/openvox-webui-prune.sock` (systemd socket activation, `contrib/systemd/`; the socket and helper paths are compiled in). Set `plugins.maintenance.puppet_reports.root` to the helper's root; while it is unset, or the helper is unreachable or reports another root, the area answers `not_configured`. The host applies the shape rule `<certname>/<YYYYMMDDHHMM[SS]>.json` itself, forwards only valid items and rejects a helper answer that does not account for each item exactly once. Deployment steps and the `sudo` alternative are in `contrib/README.md`.

`logging.max_log_files` is now applied: with `daily_rotation` the appender keeps that many daily files (0 keeps all).

Jobs may take their schedule from a setting: `cron_setting: schedule.cron` next to (or instead of) `cron`. The scheduler reads the dotted key from the stored settings (a flat key `schedule.cron` or a nested object), falls back to `cron` when the value is missing or invalid (logged once), refuses expressions that fire more often than every 5 minutes, and recomputes `next_run_at` when the settings are saved. Day-of-week numbers follow the `cron` crate (1 to 7 from Sunday), not POSIX; names (`MON`, `TUE`) mean the same in both.
