---
ptf: 1
project: openvox-webui
---

# Changelog

All notable changes to OpenVox WebUI are documented in this file. The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) with the Project Tracking Format (PTF) v1 extensions (`Postponed` and `Abandoned` categories, task and milestone references), and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

Maintenance: add every user-facing change under `## [Unreleased]` before committing, and update `ROADMAP.md` in the same commit; when releasing, move the unreleased entries to a new version section with the release date.

## [Unreleased]

## [1.2.1] - 2026-12-28

### Changed
- Updated the Rust minor dependency group (7 crates) and the frontend npm minor dependency group (16 packages) from Dependabot.

## [1.2.0] - 2026-12-17

### Added
- Node group version history: every change to a group (edits, rules added or removed, nodes pinned or unpinned, restores) is recorded as a version with who made it and when, and the new History tab on the Groups page shows what changed in each version. A previous version can be restored, which re-applies its fields, rules and pinned nodes and is itself recorded as a new version. Backed by `GET /api/v1/groups/:id/versions`, `GET /api/v1/groups/:id/versions/:version` and `POST /api/v1/groups/:id/versions/:version/restore`. Groups that already exist get an initial-state version the first time they change; changes made through group templates, SCIM or node removal are not recorded yet.
- Dashboard: the Healthy, Failed, Warning and Unreported stat cards are now clickable and open a list of the nodes in that state, with each node's environment, last report time and the reason it is in that state (stale report, never reported, unrecognised status, or the failing resources from its latest run). Backed by the new `GET /api/v1/nodes/by-category` endpoint, which uses the same bucketing rules as the card counts.

### Security
- Refreshed the lockfile with `cargo update` (`rustls` 0.23.49, `hyper-rustls`, `tokio` 1.54.2, `aws-lc-rs` 1.20 / `aws-lc-sys` 0.48, `tar` 0.4.47, `tracing`, `socket2` and other patch-level releases). `cargo audit` reports no vulnerabilities; the four remaining unmaintained-crate warnings (`chrono`, `bincode`, `humantime`, `rustls-pemfile`) have no fixed upgrade available.

### Changed
- Upgraded `argon2` to 0.6 and `webauthn-rs` to 0.6. Password hashing now lets `argon2` generate the salt, and the hash format is unchanged, so existing passwords and backups keep working.

## [1.1.3] - 2026-12-10

### Security
- Cleared every RustSec advisory reported by `cargo audit` (51 vulnerabilities down to 0). `cargo update` moved the patch-level dependencies to fixed releases: `wasmtime` 51.0.1 (plugin sandbox), `lettre`, `openssl`, `quinn-proto`, `rustls-webpki`, `webpki-roots`, `serde_json`, `h2`, `url` and `libz-sys`.
- Major upgrades that remove the remaining advisories: `jsonwebtoken` 12 (and with it `rsa` 0.10, `ed25519-dalek` 3), `ssh-key` 0.7 (`curve25519-dalek` 5.1), `printpdf` 0.13 (`lopdf` 0.47, which also drops the unmaintained `ttf-parser`) and the `p256` test dependency 0.14 (`crypto-bigint` 0.7).

### Changed
- JWT signing and validation now handle the `jsonwebtoken` 12 key API, which rejects an empty secret; an empty secret fails validation with an invalid-token error instead of being accepted.

## [1.1.2] - 2026-12-02

### Fixed
- RPM and DEB package builds failed at install time (`install: cannot stat 'contrib/prune-puppet-reports'`) because `contrib/` was not copied into the build container or the staged source tree. Both builds now include it.

## [1.1.1] - 2026-12-02

### Fixed
- RPM and DEB package builds failed at the frontend `tsc` step because the Docker build copied only `frontend/` and not `sdk/`, which `plugin-bridge.test.ts` imports. Both builds now copy `sdk/` too.

## [1.1.0] - 2026-12-01

### Added
- Plugin maintenance operations for the `system-tidy` plugin: host operations `maintenance.purge`, `maintenance.files.list` and `maintenance.files.delete` behind the new capabilities `maintenance:purge:audit_log`, `maintenance:purge:report_executions`, `maintenance:files:puppet_reports` and `maintenance:files:log_files`. They run only from scheduled jobs, enforce retention floors (30 days for the audit log, 7 for the rest) and never touch the current UTC day, can be switched off with `plugins.maintenance.enabled`, and write their own `maintenance.purged` / `maintenance.files_deleted` audit entry. Settings: `plugins.maintenance.{enabled, min_retention_days, max_rows_per_call, audit_keep_actions, puppet_reports.root}`.
- Optional helper `contrib/prune-puppet-reports` with systemd socket units that deletes Puppet server report files as the `puppet` user; packaged as `openvox-webui-puppet-reports-helper`. `make test-contrib` runs its tests.
- A plugin job can read its cron expression from a setting (`cron_setting`), with the manifest `cron` as fallback; expressions firing more often than every 5 minutes are refused, and saving the settings recomputes the next run.

### Fixed
- `logging.max_log_files` is now applied: daily log files beyond that count are removed when the log rotates (it was declared but never used).

## [1.0.1] - 2026-12-01

### Fixed
- The OpenVox version selector on the Add Node page now renders as a bordered combo box instead of borderless text.

## [1.0.0] - 2026-12-01

### Added
- The agent bootstrap scripts (Linux `bootstrap-agent.sh` and Windows `bootstrap-agent.ps1`) now support both OpenVox 8 and OpenVox 9, and install **OpenVox 9 by default** (they used to be pinned to OpenVox 8). Pick the release with `node_bootstrap.openvox_version` (`NODE_BOOTSTRAP_OPENVOX_VERSION`, Puppet parameter `node_bootstrap_openvox_version`), per download with `?version=8` on `/api/v1/bootstrap/script` and `/api/v1/bootstrap/windows-script`, or when running the script with `--openvox-version 8` / `OPENVOX_VERSION_OVERRIDE=8` (Linux) or `-OpenVoxVersion 8` (Windows). An unsupported value is rejected. The repository, release package (`openvox<N>-release-*`) and APT component follow the chosen release. `GET /api/v1/bootstrap/config` reports `openvox_version` and `supported_openvox_versions`, and the Add Node page has an OpenVox version selector.

### Changed
- Nodes bootstrapped without choosing a version now get OpenVox 9 instead of OpenVox 8. To keep installing OpenVox 8, set `node_bootstrap.openvox_version: "8"`. A custom `repository_base_url` is still used as given and must match the chosen release.

## [0.60.2] - 2026-12-01

### Fixed
- A user who has a second factor enrolled (YubiKey, authenticator app, plugin factor) is now always asked for it at sign-in, including through SAML and OIDC. The sign-in level used to come from MFA policies alone, so an enrolled user outside every policy got a session on the IdP assertion alone and the factor was never requested. An enrolled usable factor now raises the required level to at least 2 for every provider; policies can still require more (such as phishing resistance), and an IdP that asserts MFA (`asserts_mfa`) still satisfies level 2. Users with no factor enrolled are unaffected.

## [0.60.1] - 2026-11-30

### Security
- Stop writing credentials to the access logs. The HTTP trace span now records the request path only, never the query string. SAML and OIDC sign-in used to redirect to `/saml-callback?access_token=...&refresh_token=...` and the notification stream took `?token=<access token>`, so valid tokens were logged in full (`/var/log/openvox/webui/*`) and could reach reverse-proxy logs. The SSO callback now carries the tokens in the URL fragment (`/saml-callback#access_token=...`), which browsers never send to servers, and the notification stream uses a single-use 30-second ticket (`POST /api/v1/notifications/stream-ticket`, then `GET /api/v1/notifications/stream?ticket=...`, honoured on that path only). Access tokens in a URL (`?token=`) are no longer accepted for authentication anywhere. After upgrading, delete or rotate old log files and consider rotating `auth.jwt_secret`: existing logs hold refresh tokens.

## [0.60.0] - 2026-11-30

### Fixed
- "Require enrollment" now actually enforces enrollment. It used to open a grace window that only mattered when an MFA policy already matched the user, so a user outside every policy (such as an analyst signing in through SAML) kept getting full sessions and was never asked to enroll. The request is now a per-user requirement (new table `auth_enrollment_required`, migration `20261130000001`): while it is pending, every sign-in of that user, whatever the provider (local, SAML, OIDC) and whatever the policies, ends in an enrollment-only session, and the user's open sessions are ended when it is set. It has no expiry and does not need `auth.mfa.enrollment_grace_secs`. Only the requested factor kind can be enrolled in that session, and enrolling it clears the requirement (audit `auth.enrollment_grace_consumed` with `requirement_cleared`).

### Added
- `DELETE /api/v1/users/{id}/factors/require` withdraws a pending enrollment requirement (audit `auth.factor_enrollment_withdrawn`); sign-ins that carry an enrollment requirement are audited as `auth.enrollment_required_login`.
- SAML and OIDC sign-ins can now carry an enrollment-only session: the callback redirects to `/login#enrollment_token=...` (URL fragment, so the token never reaches server access logs) and the login page opens the factor enrollment. This also applies to enrollment grace windows and policy denials for SSO users, which were previously refused outright.

### Changed
- `POST /api/v1/users/{id}/factors/require` answers `{kind, required, sessions_ended}` instead of `enrollment_grace`.

## [0.59.0] - 2026-11-24

### Added
- Users list: new MFA column showing each user's active second factors (authenticator app, FIDO security key)
- User edit: administrators can require a user to enroll an authenticator app or FIDO key (`POST /api/v1/users/{id}/factors/require`); the user enrolls it at next login in an enrollment window, so the secret never reaches the administrator

## [0.58.1] - 2026-11-23

### Changed
- Update dependencies: axum-server 0.9, the Rust minor group and the npm minor group

## [0.58.0] - 2026-11-13

### Added
- Add OpenBolt orchestration (M32, T113, T123 to T128): an Orchestration page and API (`/api/v1/orchestration`) that run allowlisted OpenBolt tasks and plans on nodes or node groups over SSH and WinRM, with a default-deny allowlist, approval by a second user, target and concurrency limits, maintenance windows, noop dry runs, cancellation, redacted per-node results and retention; it is off until `orchestration.bolt.enabled` is set, and OpenBolt is not bundled
- Add the `orchestration` RBAC resource (`read`, `create`, `approve`, `admin`; group-scoped runs) and the `approve` action
- Add the plugin hooks `before.bolt.job.run` (fail-closed interceptor), the events `bolt.job.requested`, `bolt.job.approved` and `bolt.job.completed`, and the slot `orchestration.job.panels`
- Add the OpenBolt design (`docs/architecture/BOLT_INTEGRATION.md`), the API reference (`docs/api/orchestration.md`) and configuration and user guide sections
- Add `bolt_*` parameters to the Puppet module that render the `orchestration.bolt` block

## [0.57.1] - 2026-11-13

### Fixed
- Fix overlapping text in Settings > Server Info: long values such as the SAML SP Entity ID and Login URL now wrap instead of spilling over the neighbouring field

## [0.57.0] - 2026-11-12

### Added
- Add an API Keys page (user menu) to list, create and revoke your own API keys: optional expiry date, last-used time, and the secret shown only once at creation

## [0.56.1] - 2026-11-12

### Changed
- Make `make publish-puppet-module` use Regent (`regent validate`, `test`, `build` and `publish`) instead of the Puppet Development Kit; PDK is no longer required

## [0.56.0] - 2026-11-12

### Added
- Add an MFA Policies page (Administration menu, needs `settings:admin`) to define who must present a second factor at sign-in: roles, sign-in providers, priority, and whether any factor or only a security key or passkey is accepted; it warns that without an enabled policy sign-in needs only the password
- Log a warning when a security key registration starts from a browser origin that does not match `auth.mfa.webauthn` (`rp_id` and `origin`), the cause of the browser or password manager error `OriginRpMissmatch`

## [0.55.1] - 2026-11-11

### Fixed
- Fix the browser offering the password manager instead of the YubiKey when registering a security key through a plugin factor (mfa-fido2): when a WebAuthn plugin asks for a roaming authenticator (`authenticatorAttachment: cross-platform`) and sets no `hints`, the host now adds the `security-key` hint to the creation options; the plugin's own hints are kept

## [0.55.0] - 2026-11-10

### Added
- Add a settings form to the plugin details dialog, generated from the plugin's `config_schema` (nested settings, lists, choices, numbers and switches; "Use <address>" shortcuts offer this browser's host name or origin where the schema's pattern accepts it), and `GET /api/v1/plugins/{id}/config/status` (schema, stored settings, `valid` and the list of problems)

### Changed
- Validate plugin settings against `config_schema`: `POST /api/v1/plugins/{id}/enable` answers `422 config_invalid` while required settings are missing or invalid (the Plugins page then opens the settings form), and `PUT /api/v1/plugins/{id}/config` refuses settings that do not satisfy the schema with the list of problems. A plugin that needs settings, such as mfa-fido2 with its relying party, can no longer be enabled and then fail every call with a generic "verification method is unavailable"
- Show a specific message on the Profile page when a plugin factor answers `config_missing`, `config_invalid` or `not_configured` (an administrator must finish the plugin settings)

### Fixed
- Fix the browser offering the password manager instead of the YubiKey when registering or using a security key: WebAuthn options now request a roaming authenticator (`authenticatorAttachment: cross-platform`, hint `security-key`); keys enrolled earlier keep working

## [0.54.1] - 2026-11-10

### Fixed
- Fix inputs with an icon (such as the password fields on the Profile page) showing their text and placeholder underneath the icon: the base `.input` padding no longer overrides the `pl-10`/`pr-10` utilities

## [0.54.0] - 2026-11-10

### Added
- Add editing of users on the Users page: an Edit action in the user panel changes the username and e-mail, sets an optional temporary password and can require a password change at next login (`PUT /api/v1/users/{id}` gains `force_password_change`; a temporary password implies it). Directory-managed users stay read-only and SSO-only users have no password options. Every change is audited as `user.updated` with the changed field names only (T122)
- Let plugins extend user editing (T122): the slots `user.detail.panels` and `user.detail.actions` (context `user_id`) are mounted in the user panel, the core event `user.updated` is now also published for administrator edits (`source: admin`, `changed_fields`, no password data), and the interceptable event `before.user.update` can veto a change of username, e-mail or password policy (payload without passwords, 50 ms, **fails open**)

### Security
- Require `users:admin` for `PUT /api/v1/users/{id}`; before, any signed-in user could change another account. Creating and deleting users and assigning roles through `/api/v1/users` still have no permission check of their own (to be fixed separately)

## [0.53.0] - 2026-11-10

### Added
- Add capability approval to the Plugins page: the plugin details dialog lists every declared capability with its risk and approval state, and an administrator ticks and approves them with one button (also reachable from a new checklist icon on each row); capabilities blocked by policy cannot be ticked. Previously approval was possible only through `PUT /api/v1/plugins/{id}/capabilities`

### Changed
- Add the official plugin platform overview `docs/PLUGINS.md` (extension points, security model, administration, writing plugins and status), link it from the README, the project overview and the architecture index, and mark PLUGIN_PLATFORM.md as implemented; remove the internal hand-off draft notes

## [0.52.0] - 2026-11-10

### Added
- Add an end-to-end check that the host runs the mfa-fido2 module: a test-only stand-in of the module (`tests/fixtures/plugins/mfa-fido2-standin`, Rust for `wasm32-unknown-unknown` with real WebAuthn and ES256 checks) is installed over the API and used for enrolment, step-up, sign-in, a wrong signature and the fail-closed cases, by `cargo test` with a software authenticator (`tests/integration/mfa_fido2_e2e_tests.rs`) and by `scripts/e2e-mfa-fido2-browser.mjs` with the real server, the web UI and Chrome's virtual authenticator. No physical security key is involved. The run is recorded in `docs/architecture/e2e-mfa-fido2-transcript.md`, and `docs/architecture/MFA_FIDO2_HOST_HANDOFF.md` gives the module authors the status and exact contracts of H-1 to H-10 and OQ-1 to OQ-23, the manifest changes the draft needs and the residual risks (T121)
- Publish the core event `auth.factor.removed` `{user_id, factor, record_id}` when a user removes a second factor (`DELETE /api/v1/users/me/factors/{id}`) and for every credential an administrator reset removes (`POST /api/v1/users/{id}/factors/reset`), in the same transaction as the removal and with the acting user as actor; pending enrolments publish nothing (H-10, OQ-20, T120)
- Let users rename their second factors (OQ-15): `PATCH /api/v1/users/me/factors/{id}` with `{"label": "..."}` renames one of the caller's own verified records (the label is trimmed and must be 1 to 64 characters without control characters, else `400 factor_invalid` with `details.factor_error.code: invalid_label`; another user's or a pending record is `404`), answers `{id, label}` and is audited as `auth.factor_renamed`. No step-up is needed and enrollment-only sessions cannot call it. The security keys section of the profile has a Rename action per key (T120)
- Publish the core event `auth.factor.enrolled` `{user_id, factor, record_id}` for every enrolled credential (OQ-14), the hook for telling users about a new credential; the host itself notifies nobody yet (there is no `notify.send`). The audit entry `auth.factor_enrolled` gains `record` and `additional` (T120)
- Add step-up freshness (OQ-13): with the new `auth.step_up.max_age_secs` (default `0` = off, otherwise 60 to 2592000, refused at startup otherwise), a session that holds the step-up level but whose last second-factor verification is older than that must step up again before a sensitive action; `401 step_up_required` then carries `reason: max_age` and `max_age_secs`. The verification time is the session's creation time, since every verification issues a new session and a refresh keeps it (T120)
- Give second-factor errors stable codes (H-8, OQ-10): `FactorError` gains the variant `Coded {kind, code, message}` and the methods `kind()` and `code()` (the uncoded variants answer `factor_unavailable`, `factor_invalid` and `factor_internal`). Plugin errors are now coded with the plugin's code (`plugin_error` when it is not `[a-z0-9_.-]{1,64}`), and the built-in factors use codes such as `totp_already_enrolled`, `invalid_code`, `no_enrollment_in_progress`, `malformed_credential`, `credential_not_verified` and `no_usable_credential`. API error bodies of factor screens keep `code` as the category (`factor_unavailable` for 503, now `factor_invalid` for 400) and add `details.factor_error: {kind, code}`; internal errors stay generic and `verify` failures stay `factor_failed`. The web UI shows a host message for the codes it knows and falls back to the category; plugin message catalogs (`<plugin>.*` keys) are not served yet (T120)
- Let MFA policies require a phishing-resistant factor (OQ-6): `PUT /api/v1/auth/policies` accepts `require_phishing_resistant: true` (default `false`, needs `required_acr: 2`; new column `auth_policies.require_phishing_resistant`). Only factors whose WebAuthn ceremony proves a key method (`kind: webauthn` with `hwk` or `swk`, such as the built-in `webauthn` factor or `mfa-fido2:security-key`) satisfy it: sign-in and step-up offer only those, TOTP, recovery codes and other factors are refused before they run, and the session records level 3 (`acr: 3`, only when the challenge asked for it). A user with factors but none that qualifies follows the enrollment path (an enrollment-only session during a grace window, which may then only enroll a qualifying factor) or is refused with `403 phishing_resistant_factor_required`, never a fallback to a weaker factor; step-up answers `403 phishing_resistant_factor_required` for them and `401 step_up_required` carries `required_acr: 3`. Step-up applies a policy that matches the user's roles whatever its provider condition. Factor descriptors gain `phishing_resistant`, and the web UI translates the new code (T120)
- Add the browser WebAuthn client for second factors of kind `webauthn` (H-5): the built-in `webauthn` factor and plugin factors with qualified ids such as `mfa-fido2:security-key` can now be used on the login screen, in a new step-up dialog and from a new "Security keys and passkeys" section of the profile. Server options in the WebAuthn Level 3 JSON encoding (with or without a `publicKey` wrapper) are read with `PublicKeyCredential.parseCreationOptionsFromJSON`/`parseRequestOptionsFromJSON` when the browser has them and a base64url decoder otherwise; the credential (native `toJSON()` or a manual base64url encoder) is sent as `{credential}` to challenge verify and as `{credential, label}` to enrolment complete, and recovery codes issued with a first factor are shown once. A `401 step_up_required` answer now opens the step-up dialog (any enrolled factor), stores the new session and repeats the call once. Unsupported browsers, insecure contexts, cancellation, timeouts and WebAuthn errors (`NotAllowedError`, `InvalidStateError`, `SecurityError`, `NotSupportedError`) get screen-reader announced messages from a new English message catalog
- Accept plugin second factors in the manifest (H-1): `contributes.auth_factors` (optional, `api_version` stays 2) lists factor descriptors `{id, kind, label, amr, enrollment, fields}`. A plugin that declares one must declare the critical capability `auth:factor` as non-optional and run on the `wasm` or `builtin` runtime; ids are 1 to 32 characters of `a-z`, `0-9` and `-` (at most 4 factors per plugin), `kind` is `otp`, `webauthn` or `push`, `amr` is `otp` or `hwk` (`rcv` and `mfa` stay reserved to the host), `enrollment` is `host-managed` or `external`, and such a plugin still cannot contribute trusted `module` UI. Factor descriptors now carry owned strings so plugin factors can be described (T116)
- Add the `crypto.random` host operation for WASM plugins (H-2): `{len}` from 1 to 64 answers `{bytes}` (base64url without padding) from the operating system CSPRNG, behind the new low-risk capability `crypto:random`; other lengths answer `invalid`, and each call counts against the per-invocation host-call limit (T116)
- Run plugin second factors (H-1, OQ-1): handler kind `factor` with the handlers `begin_enroll`, `complete_enroll`, `begin_challenge` and `verify` implements the host `AuthFactor` contract for plugins. Inputs carry the M29 context with its field names plus `factor` and `now_unix` (`{factor, user_id, username, existing, pending, now_unix, response?}` for enrollment, `{factor, user_id, username, records, flow_state, now_unix, response?}` for challenges); answers are `{client, mode: {pending}|{immediate}}`, `{data, label}`, `{client, flow_state}` and `{outcome: "verified", amr, updates: [[id, data]]}`, `{outcome: "failed", retryable}` or `{outcome: "pending"}`, and `{error: {kind: unavailable|invalid|internal, code}}` maps one to one onto the factor errors. Factors are served under the qualified id `<plugin-id>:<factor-id>` (H-9, OQ-11), so they never collide with the built-in `webauthn` and a plugin only receives records of its own factor. The factors of the enabled plugins live in a registry swapped on every plugin reload: a factor appears when its plugin is enabled and disappears when it is disabled, uninstalled, isolated by the circuit breaker or fails its integrity check, and every call re-checks that the plugin is enabled with an approved `auth:factor`. Every call goes through the governor (quota, circuit breaker, metrics under the kind `factor`) and the handler timeout, and any refusal, trap, timeout, late or malformed answer (including a `verified` with another `amr` or an update of a record the plugin was not given) is `factor_unavailable`, never a pass. Records of a factor that cannot run are neither offered nor counted as usable: such a login is refused with `403 factor_unavailable` (the break-glass path stays for accounts with nothing enrolled), step-up answers `503 factor_unavailable`, and step-up stays required (T116)
- Serve plugin API routes (H-7, OQ-9): `contributes.api_routes` entries `{method, path, handler?, requires?, rate_limit?, step_up?}` are now executed at `/api/v1/plugins/<plugin-id><path>` for signed-in users, through the new handler kind `route` and the governor (quota, circuit breaker, handler timeout). A plugin that declares routes needs the new medium-risk capability `api:routes` (declared, not optional, approved) and the `wasm` or `builtin` runtime; paths are fixed segments and `{param}` segments that cannot start with a core segment such as `config` or `jobs`, and core routes always take precedence. The host checks, in order, that the plugin is enabled (`404 not_found` otherwise, as for unknown routes), the route's `requires` permission (deny by default, `403`), the manifest `rate_limit` per route and per user (`429` with `Retry-After`, default `60/min`), step-up for `step_up: true` routes (`401 step_up_required`), and the query and JSON body (at most 256 KiB). The handler receives `{method, route, params, query, body, user: {id, username, organization_id, roles}, request_id, now_unix}` and never a header, cookie or token (`?token=` and similar query keys are dropped); it answers `{status, body}` with a status among 200, 201, 202, 204, 400, 403, 404, 409, 413, 422 and 429. Traps, timeouts, refusals and malformed or out-of-set answers are a generic `503 plugin_unavailable`. Non-GET calls are audited by the host as `plugin.route.invoked` (T117)
- Record the acting user on plugin audit entries written during a route call (OQ-21): `audit.write` now stores the signed-in user the route call runs for, taken from the host's call context and never from the plugin's request; entries written by events, jobs and other handlers still have no user (T117)
- Let users enroll a second factor after an administrator reset without the break-glass path (OQ-12): with the new `auth.mfa.enrollment_grace_secs` (default `0` = off, otherwise 60 to 604800), `POST /api/v1/users/{id}/factors/reset` opens a time-boxed, audited enrollment grace window (the answer gains `enrollment_grace: {expires_at, reason}`), and `auth.mfa.enrollment_grace_on_policy` optionally grants one window to an account that never had one the first time a policy stops it. During the window a password login that used to be denied `mfa_enrollment_required` answers `202 {status: "enrollment_required", session_scope: "enrollment", ...}` with an enrollment-only session: level 1, no refresh token, no roles, at most 15 minutes, one per user and at most 10 per window. The authentication middleware lets it reach only `GET /api/v1/users/me/factors` and `POST /api/v1/users/me/factors/{factor_id}/enroll/begin|complete`; every other route, refresh and step-up included, answers `403 enrollment_only_session`, and it never satisfies step-up or level 2. The first enrolled factor closes the window and ends the session (`reauthenticate: true`), so the user signs in again through the normal challenge. A window expires, cannot be extended or re-opened by the user and is replaced by a new reset; single sign-on logins keep the denial and the local super-administrator break-glass path is unchanged. New audit entries `auth.enrollment_grace_granted`, `auth.enrollment_grace_login`, `auth.enrollment_grace_consumed`, `auth.enrollment_grace_expired` and `auth.enrollment_grace_exhausted`; new table `auth_enrollment_grace` and column `auth_sessions.scope`. The login page shows the security-key enrolment and the recovery codes for such a session, then asks to sign in again (T118)
- Mount the `profile.security` and `admin.auth` plugin slots and render declarative panels bound to the plugin's own API routes (H-6, OQ-8): `profile.security` appears on the Profile page below the security keys section and `admin.auth` in a new Authentication tab of Settings, shown only when the server lists a contribution the user may see. Both slots accept `render: declarative` only, and `admin.auth` contributions must declare `requires`. Declarative specs gain the `notice` and `form` layouts, `source: {route, path?, params?, query?}` to read a `GET` route of the plugin (tables, details, stats and notices), table `filters` and cursor `paging`, value `format` (`text`, `number`, `boolean`, `date`, `datetime`, `list`, `status`), `labels`, `tones` and `empty`, and actions (`row_actions`, `actions`, `form.submit`) that call the plugin's `POST`, `PUT`, `PATCH` or `DELETE` routes with typed, labelled fields; `danger` and `DELETE` actions need a confirmation dialog, and routes with `step_up: true` go through the existing step-up dialog. Specs are validated at preflight, install and every load (at most 64 KiB, unknown keys refused, every route must be one of the plugin's own `api_routes` with the right method and every route parameter must come from the row or the slot context), and problems refuse the package with `invalid_manifest` and their JSON location. The contribution endpoint now lists the routes a spec uses with `allowed` and `step_up` for the caller, so the UI offers only what the user may do. The slot catalog gains `declarative_only` and `requires_permission`. The format is described in `docs/architecture/PLUGIN_PLATFORM.md` section 17.18 and `docs/architecture/plugin-declarative-spec.schema.json` (T119)

### Changed
- Second factors of plugins an administrator disabled or uninstalled no longer count as usable (OQ-23): their records are kept for a re-enable, but sign-in, step-up and the first-factor check treat them as absent, so a user who has nothing else is in the enrollment path (`mfa_enrollment_required`, a grace window or break-glass) instead of `403 factor_unavailable`, and step-up no longer waits for them. Factors of a plugin that failed (circuit breaker, error state) or is otherwise not enabled still count, so an outage keeps failing closed. `POST /api/v1/plugins/{id}/disable` adds `warnings: [{code: "users_without_usable_factor", message, count, users}]` and `DELETE /api/v1/plugins/{id}` answers `200 {uninstalled, warnings}` instead of `204` when users are left without a usable factor; both are audited as `plugin.users_without_usable_factor` and never blocked, and the Plugins page shows the warning (T120)
- Adding a credential of a factor the user already has (a second security key, new recovery codes) now needs step-up at `POST /api/v1/users/me/factors/{factor_id}/enroll/begin` and again at `enroll/complete` (`401 step_up_required`), so a session that only proved the password cannot add a key next to the user's; the first credential of a factor needs none, as before (OQ-14, T120)
- Plugin second factors may report several authentication methods and synced keys (OQ-5): `swk` (software-secured key, such as a synced passkey) now reaches level 2 like `otp` and `hwk`, and a factor's `amr` may be a list such as `[hwk, pin]` in the manifest (one value, the old form, keeps working) and a string or a list in the `verify` answer. A list holds at most 4 distinct values, each a method (`otp`, `hwk`, `swk`) or a qualifier (`pin`, `user`, `fpt`, `face`, `iris`, `retina`, `vbm`), and needs at least one method; a `verified` answer may only use declared values and must name a method, so qualifiers alone never reach level 2. Factor descriptors serialize one value as a string and several as a list (T120)
- Second-factor challenges now say why they run (H-4, OQ-4): `ChallengeContext` gains `purpose` (`login` or `step_up`), taken from the challenge and refused when unknown, and plugin factors receive it as `purpose` in the `begin_challenge` and `verify` input, so a factor can for example demand user verification for step-up only (T120)
- The enrollment context of second factors now carries the host time (H-3, OQ-3): `EnrollContext` gains `now_unix`, read once per call like the challenge context, and plugin factors receive that value as `now_unix` in the `begin_enroll` and `complete_enroll` input (the field was already sent; it now comes from the context instead of a second clock read). The built-in TOTP factor checks the enrolment code at that time (T120)
- Declarative plugin specs are now validated when a package is read, and links in their markdown may only point to host routes such as `/nodes`: external, `javascript:`, protocol-relative and `/api` links refuse the package and, in the renderer, show as plain text. The table key `data_source` is refused (use `source`), and a spec file may be at most 64 KiB (was 256 KiB) (T119)

### Fixed
- Plugin handlers are no longer charged for loading and compiling their WASM module: the first call of a plugin version (after enabling, upgrading or restarting) used to include that one-off work in the handler timeout, so a module that takes long to compile (about 2 s for the 220 KB mfa-fido2 stand-in in a debug build, against the 2000 ms `timeout_ms` of its manifest) made enabling fail with `lifecycle_failed` (install hook timed out) or failed the first second-factor, API route or interceptor call closed. The module is now loaded and compiled before the timeout starts, once per plugin version (`HandlerInvoker::prepare`); a module that cannot be loaded or compiled still fails the call and counts for the circuit breaker (T121)
- `db.query` of the plugin private database (`db:own`) now answers `null` for NULL values: SQLite reports a NULL with the column's declared type, so a NULL in an `INTEGER`, `REAL`, `TEXT` or `BLOB` column came back as `0`, `0.0` or `""` and a plugin could not tell a missing value (such as a credential that was never used) from a real one (T121)
- The sign-in page now explains why a password sign-in is refused instead of showing "Request failed with status code 403": a policy that needs a second factor the account does not have (`mfa_enrollment_required`), enrolled factors that cannot run (`factor_unavailable`, for example while a plugin factor is failing), the phishing-resistant policy and a locked account have host messages, other refusals show the server's message, and the error box is announced to screen readers (`role="alert"`) (T121)

## [0.51.1] - 2026-11-09

### Changed
- Update dependencies: the Rust minor group (2 crates), the frontend npm minor group (9 packages) and jsdom 31.0.0

## [0.51.0] - 2026-11-03

### Fixed
- Make the Plugins page reachable from the web UI: the Plugins menu entry and `/plugins` route were hidden for the super admin because no role was granted `plugins`/`plugin_trust` and the UI, unlike the API, did not treat the super admin role as holding every permission. The UI now grants the super admin role every permission and a migration stores `plugins:admin` and `plugin_trust:admin` for it, so installing and updating plugins from the GUI works again

### Added
- Provide rollback guidance for update jobs: `GET /api/v1/inventory/updates/{job_id}/rollback-guidance` and a panel in the expanded job list of the Updates tab show, for each node the job changed, the commands for its package manager (dnf/yum, zypper, apt, Homebrew, Chocolatey, winget) to undo or downgrade the update, undo an install or reinstall a removal, with warnings for partial failures, security patches and system patches. Nothing is executed, previous versions are not recorded so version-pinned commands use a `<previous-version>` placeholder, and unsafe package names are left out of the commands (T64)

## [0.50.0] - 2026-11-03

### Added
- Enforce maintenance windows and concurrency limits for update jobs: a target is handed to its node only while the job's maintenance window is open (queued targets wait for the window to open and are not started after it closes), and the new `update_jobs.max_concurrent_targets` (all jobs) and `update_jobs.max_concurrent_targets_per_job` settings, editable under Settings > Update Jobs and `PUT /api/v1/settings/update-jobs`, cap how many targets run at once (0 = unlimited); targets over the limit stay queued and are offered again on the node's next poll (T63)

## [0.49.1] - 2026-11-03

### Changed
- Build RPM packages in the latest Rocky Linux release (`rockylinux/rockylinux:10`, currently 10.2) instead of Rocky Linux 9, so package file names now carry the `.el10` dist tag and the release notes install example points to it (T24)

## [0.49.0] - 2026-10-30

### Added
- Add restricted plugin interceptors (M31, T104): a plugin can declare `events.intercept: [{type, priority, filter, handler}]` to run synchronously before a core operation and veto it or, where the event allows, change it. Only events of the host's interceptable catalog can be intercepted, each behind its own high-risk capability `events:intercept:<event>` approved by an administrator (an update that intercepts a new event waits for approval; `events:intercept:*` in `plugins.policy.denied_capabilities` turns all interceptors off). The event, not the plugin, fixes the 50 ms timeout, the fail mode and what may be changed, and at most three interceptors per event are in play: enabling or activating a fourth is refused with `409 interceptor_limit` naming the others. Interceptors run by ascending priority, then plugin id, each seeing the earlier changes; a veto stops the chain, and a failure, a late or invalid answer is skipped (fail open) or refuses the operation (fail closed). Every call goes through the governor (quota, circuit breaker, metrics under the kind `interceptor`). The catalog starts with `before.node.classify` (fails open; may veto or change top-level facts other than reserved names such as `certname` and `trusted`), wired into the node classification, the agent `/classify` and `/environment` routes and the fact export, where a veto answers `409`, and `before.group.change` (fails closed; veto only), wired into group create, update, delete, rule and pinned-node changes, where a veto answers `409` and a missing answer `503`. Vetoes and fail-closed refusals are audited (`plugin.interceptor.vetoed`, `plugin.interceptor.refused`); dedicated counters per event and plugin are listed by `GET /api/v1/plugins/interceptors[/{event}]` (`plugins:read`) and exported as `openvox_plugin_interceptor_*` Prometheus metrics. Bulk views (group members, analytics, change preview) do not run interceptors.
- Add trusted module pages (M31, T105), off by default: with `plugins.allow_trusted_modules: true` in `config.yaml`, a plugin may contribute `render: module` pages, panels and widgets that run in the host page (same origin and JavaScript context, no sandbox) once an administrator trusts the exact version. The manifest names the ES module entry (`src`, typically a Module Federation `remoteEntry.js`), its Subresource Integrity (`integrity`, sha384 or sha512) and optionally the exposed module (`expose`, default `./Page`); the host checks the SRI against the package at install and at every load, and authentication and user-provider plugins can never declare or be trusted with a module. `POST /api/v1/plugins/{id}/module-trust` (`plugins:trust` and the password) trusts the active version and `DELETE` (`plugins:admin` or `plugins:trust`) withdraws it; both are audited and published as `plugin.trust.module_trusted` / `plugin.trust.module_untrusted`. A new active version (update, approval, rollback) or revoking the trusted one removes the approval, so new code always needs a new approval. Trusting answers `409 trusted_modules_disabled` while the setting is off, `422 auth_plugin_not_trustable` for authentication plugins and `422 module_integrity_mismatch` on a hash mismatch. Trusted modules are served only to signed-in users through a short-lived token (`POST /api/v1/plugins/ui/modules`), same origin only, with `nosniff`, no caching and the SRI exposed to the frontend, which verifies it with the browser before a lazy `import()`, shares its own React and React DOM as singletons with Module Federation containers and isolates failures in an error boundary. A disabled, revoked or untrusted plugin stops being served at once. The plugin details dialog shows the module pages and the trust and withdraw actions.
- Add inbound SCIM 2.0 provisioning (M31, T106; RFC 7643, RFC 7644), off by default: with `auth.scim.enabled: true` an identity provider (Entra ID, Okta, ...) manages users and groups at `/api/v1/scim/v2` (`ServiceProviderConfig`, `ResourceTypes`, `Schemas`, and `Users` and `Groups` with GET, POST, PUT, PATCH and DELETE). Requests carry only `Authorization: Bearer` with a SCIM token issued on the new SCIM Provisioning page: tokens are shown once, stored as SHA-256 hashes, compared in constant time, may expire (`auth.scim.max_token_lifetime_days` caps them) and can be rotated or revoked (`users:admin` and step-up, audited); no session, cookie, JWT or API key is accepted and a SCIM token opens nothing else. Each token has its own rate limit (`rate_limit_per_minute`, default 600), failed authentications are limited per client address (`max_auth_failures_per_minute`, default 10) and audited (`scim.auth_failed`), bodies are capped (`max_body_bytes`, default 1 MiB, `413`), and every error uses the SCIM error schema and `application/scim+json`. Filters support the full RFC 7644 grammar (`userName eq` without regard to case), with `startIndex`/`count` pagination (`max_page_size`), `attributes`/`excludedAttributes`, PATCH `add`/`replace`/`remove` with paths, value filters and Entra and Okta variants, and `ETag`/`meta.version` with `If-Match` (`412`) and `If-None-Match` (`304`). Provisioned accounts follow the M30 directory model: no local password (they sign in through `auth.scim.sso_provider`, `saml` or an OIDC provider, linked by `userName` or `externalId`), read-only identity fields, and `active: false` or DELETE deactivate the account and revoke its sessions and API keys at once; DELETE keeps the account, removes its groups, SCIM-granted roles and SSO link, and a later POST of the same identity brings it back. SCIM only sees accounts it provisioned: the local break-glass administrator and other local or directory accounts are never listed or changed, a name or e-mail they use is a `409 uniqueness` conflict, they cannot be group members, and `super_admin` cannot be mapped. Pushed groups map to roles by display name, external id or SCIM group id (`/api/v1/scim/role-mappings`), applied as soon as a membership or mapping changes; roles assigned by hand are kept. User changes publish `user.created`, `user.updated` and `user.deactivated`, and every change is audited under `scim`. New admin API (`users:admin`): `GET /api/v1/scim` (status, counts, recent activity), `GET|POST /api/v1/scim/tokens`, `POST /api/v1/scim/tokens/{id}/rotate`, `DELETE /api/v1/scim/tokens/{id}`, `GET /api/v1/scim/groups`, `GET|POST /api/v1/scim/role-mappings` and `DELETE /api/v1/scim/role-mappings/{id}`. Not supported: `/Bulk`, `/Me`, `/.search`, sorting, the enterprise extension, password sync and nested groups.

### Changed
- The directory id `scim` is reserved for SCIM-provisioned accounts; a directory configured with that id is refused at startup

## [0.48.0] - 2026-10-30

### Added
- Add LDAP and Active Directory directories (M30, T103): users sign in with a directory account through the same `POST /api/v1/auth/login` and authentication pipeline (MFA policies match the directory id as provider; break-glass stays local). Directories are configured under `auth.directories` (Cargo feature `ldap`, on by default) with failover servers, `ldaps://` or StartTLS with mandatory certificate validation and an optional `ca_file` (plain `ldap://` only on localhost), a service account whose password can be a `secret://` reference, a user filter with `{u}`, attribute mapping, group search (nested groups on AD through `LDAP_MATCHING_RULE_IN_CHAIN`), timeouts, RFC 2696 paging and no referrals. The local account is tried first; otherwise the directories are tried in order with search-then-bind: empty passwords are refused before contacting the server, user input is escaped (RFC 4515/4514), an unknown user costs a dummy bind and gets the same `401` as a wrong password, disabled, expired and locked AD accounts are refused, and any directory error fails closed; the reason is audited, never the password. `user`, `user@realm` and `REALM\user` are accepted for the realms in `domains`. Accounts are linked by `objectGUID`, `entryUUID` or `nsUniqueId`, never by name or e-mail, and created on first login with `jit: true`, from the admin page, or by the scheduled sync. Group-to-role mappings (`auth_role_mappings`, by group DN, SID or objectGUID) are applied at every login and sync: unmapped roles are never granted, `super_admin` cannot be mapped, only roles a directory granted are removed, and a user with no role at all is refused (`deny_without_role`). The sync (`sync.enabled`, `interval_secs`) refreshes names, e-mails and roles, provisions mapped users, and deactivates (never deletes) accounts that are gone or disabled in the directory, revoking their sessions and API keys; it records `directory_sync_runs`, is audited and publishes `directory.sync.finished`, and refuses to deactivate anyone when the directory returns no users. Deactivated accounts cannot log in, refresh tokens, use sessions or API keys. New admin API (`users:admin`, changes need step-up): `GET /api/v1/directories[/{id}]`, `POST /api/v1/directories/{id}/test`, `GET /api/v1/directories/{id}/users|groups?q=`, `POST /api/v1/directories/{id}/users/provision`, `POST /api/v1/directories/{id}/sync`, `GET /api/v1/directories/{id}/sync-runs`, `GET|POST|PUT /api/v1/directories/{id}/role-mappings` and `DELETE /api/v1/directories/{id}/role-mappings/{mapping_id}`; the bind password is never returned. A new Directories page manages connection tests, sync and mappings; the Users page shows directory and deactivated accounts with read-only identity fields. Not in M30: incremental (DirSync/`uSNChanged`) sync, Global Catalog multi-domain search, connection pooling and the `UserProvider` runtime for plugins.

### Changed
- User responses include `directory_id` and `active`; username, e-mail and password of directory accounts cannot be changed through `PUT /api/v1/users/{id}`, `POST /api/v1/auth/change-password` or the password reset flow
- A `401 step_up_required` answer no longer signs the user out of the web interface

## [0.47.0] - 2026-10-30

### Added
- Add the authentication pipeline (M29): login is now a stateful pipeline. `POST /api/v1/auth/login` (and the SAML and OIDC callbacks) validate the primary identity, then MFA policies decide the level the session must reach: with no policy it still returns `200` with a session, and only when a policy requires a second factor does it return `202 {challenge_id, factors[]}`. A challenge is opaque, single use, valid for 5 minutes and bound to the client (IP and User-Agent); `POST /api/v1/auth/challenge/{id}/begin|verify` complete it, wrong responses burn the challenge after `auth.mfa.max_attempts` (5) and lock the account for a window, and every step issues a new session. Sessions and JWTs carry `amr` (`pwd`, `fed`, `otp`, `hwk`, `rcv`, `mfa`) and `acr` (1 primary, 2 multi-factor). Built-in factors: TOTP (RFC 6238, ±1 step, each step accepted once), recovery codes (10 codes, argon2 hashes, single use, shown once, use is audited as an alert) and WebAuthn/FIDO2 (needs `auth.mfa.webauthn` with `rp_id` and `origin`). Seeds and credentials are sealed in `user_factors` (key `auth.mfa.factor_key`, default `jwt_secret`). Enrollment: `GET /api/v1/users/me/factors`, `POST /api/v1/users/me/factors/{factor}/enroll/begin|complete` (the first factor also returns recovery codes), `DELETE /api/v1/users/me/factors/{id}`, `POST /api/v1/users/{id}/factors/reset` (admin). Removing or resetting factors and changing policies need step-up: a user with an enrolled factor whose session is below level 2 gets `401 step_up_required`, and `POST /api/v1/auth/step-up` opens the challenge that raises the session. `GET|PUT /api/v1/auth/policies` (`settings:admin`) define policies by role and provider. The pipeline fails closed: a user without a usable factor is denied (`mfa_enrollment_required`) when a policy requires one, except a local super administrator, who gets a session with an audited `auth.break_glass` alert so they can enroll. Built-in OIDC (`auth.mfa.oidc`, authorization code with PKCE; `GET /api/v1/auth/providers/{id}/begin|callback`) keeps `state`, `nonce` and the verifier on the server, binds the flow to the browser with a cookie, restricts `return_to` to local paths, validates `iss`, `aud`, `exp`, `nonce` and an asymmetric signature from the JWKS, links accounts by `(provider, subject)` and never by e-mail, provisions users only with `jit: true` and a configured `default_role`, and accepts the IdP's MFA only when `asserts_mfa` is set (also `saml.asserts_mfa`). `GET /api/v1/auth/providers` (public) lists providers and factors. The login page asks for the code when a challenge is returned. Not in M29: WebAuthn in the login page, third-party factor and provider plugins, network and new-device policy conditions, group-to-role mapping from the IdP, single logout and JWKS caching.
- Add secret references in configuration (M28): any string in `config.yaml`, or set by an environment override, can be `secret://<provider>/<path>[#<key>]` instead of the credential. The host resolves it once at startup with the built-in `env` (`secret://env/NAME`) and `file` (`secret://file//run/secrets/x`, absolute path, no `..`, at most 64 KB, optional `secrets.file_allowed_dirs`) providers; `#key` picks a field of a JSON value. The resolver fails closed with a typed error (`not_found`, `denied`, `invalid`, `unavailable`, `timeout`) that names the field and the reference and never a value, a resolved `Secret` prints as `[REDACTED]` and is wiped on drop, and every resolution is audited (`secret.resolved`: provider, path, purpose, result). `GET /api/v1/secret-providers` lists the providers and `POST /api/v1/secret-providers/{id}/test` checks that a reference resolves without returning it (both need `plugins:admin`, tests are audited). Plugins cannot resolve secrets yet.

## [0.46.0] - 2026-10-29

### Added
- Add classification extensions for plugins (M27): a plugin declares `contributes.classification` with pure `functions` and `operators` (used in group expressions as `plugin:<plugin-id>:<id>`, in `fn` and `op`), `membership_providers`, `group_templates` and `merge_strategies`, under the capabilities `classification:operators`, `classification:membership`, `classification:templates` and `classification:behaviors` (`group_behaviors` and `transformers` are refused until they exist). Plugin functions run sandboxed on the classification hot path with a small fuel and time budget (`plugins.classification.call_timeout_ms` 200, `fuel_per_call`, `node_budget_ms` 20 per node), their results are cached, and a missing, slow or failing plugin makes the expression unavailable: it never matches, also under `not`, the node is still classified by every other group, the explanation lists what was `degraded` and `classification.degraded` is published at most once per reason every few minutes; a plugin merge strategy that fails falls back to `deep` for that key. A group of kind `dynamic` takes its members from a plugin membership provider that the host refreshes on the provider's cron (`POST /api/v1/groups/{id}/membership/refresh` runs it now) or that the plugin pushes with the host API `membership.replace|add|remove`; the classifier reads only the stored members. The churn guard holds an update that adds or removes more than the provider's `churn_limit_pct` (default 20) of the members until an administrator approves it (`GET|DELETE /api/v1/groups/{id}/membership/held`, `POST .../approve-held`, event `membership.held`), and the provider's `on_stale` policy (`keep`, `drop`, `freeze`) with `max_stale_s` decides what happens to members that are not refreshed. A group template generates one read-only group per value of a fact (`fact('<path>')`, at most `max_groups`, default 100) under a parent group, with `{{key}}` in classes and variables; an administrator creates and approves an instance (`/api/v1/plugins/{id}/classification/templates/{template}/instances`) and the host creates, updates and removes the groups (`group.created|updated|deleted`). `GET /api/v1/groups/{id}/members` lists pinned, dynamic and rule members with their source, `GET /api/v1/plugins/classification` the catalog, providers, held updates and groups that depend on a plugin that is not enabled, and the catalogs `/api/v1/classification/{functions,operators,merge-strategies}` include the plugin entries. Uninstalling a plugin removes its generated groups and template instances (`purge` also its member lists); every membership change, held update, approval and generated group change is audited. The Plugins page has a Classification tab, the group editor has the group kind and provider, and the node explain panel shows the degraded markers.
- Add advanced classification (M26): a group can carry an `expression`, a bounded and pure boolean tree (`all`, `any`, `not`) over facts and 15 core functions (`lower`, `upper`, `len`, `exists`, `contains`, `starts_with`, `ends_with`, `semver_gte|gt|lte|lt`, `in_cidr`, `percentage` for stable canary rings, `hour_utc`, `weekday`) that can compare a fact with another fact; it is limited to depth 16 and 200 nodes, a missing fact never matches, and `now` comes from the host. When a group has both flat rules and an expression, both must match; invalid expressions are rejected with HTTP 400 and the location of the error, and one that is invalid in storage never matches. Group `priority` (higher wins on conflicting values) and `behavior` policies (`inheritance`: inherit, independent, block, select; `exclusive_set`; `match_mode` all, any or n_of; `merge`: deep, replace, union, fail_on_conflict, reported through `conflict_error`; `active_from` and `expires_at`) are additive with defaults equal to the previous behavior. `GET /api/v1/nodes/{certname}/classification?explain=true` (not available with a client certificate) adds, per group, the outcome and reason, the evaluated rules, the expression trace with the values it saw, and the provenance of every class, variable and the environment. `POST /api/v1/groups/{id}/preview` is a dry run of a proposed change that reports the nodes entering and leaving the group and the nodes whose classification changes. The catalogs are served at `/api/v1/classification/{functions,operators,behaviors,merge-strategies}`. The group editor has the expression and behavior sections and an impact preview that must be confirmed before saving a change to an existing group, and the node page has an explain panel.
- Add plugin facts (M25): a plugin declares `contributes.facts` with a unique namespace (facts are named `<namespace>.<name>`), typed items (`string`, `integer`, `float`, `bool`, `list`, `object`, optional `enum`, `ttl_s`, `sensitivity` `none` or `pii`; `secret` is refused) and `push` or `pull` mode, under the `facts:provide` capability. Push plugins write with the host API `facts.put`, only to their own declared facts; pull plugins are called on demand with a 2 s timeout (`plugins.facts.pull_timeout_ms`), a per-plugin bulkhead, a cache per `ttl_s` and a failure backoff, so a slow or failing provider only makes its facts missing or stale. Values are validated (16 KB per value, 200 facts per node and plugin, plain JSON without control characters) and stored in `plugin_facts`; `plugin.fact.updated` is published per node batch and `plugin.fact.stale` when values pass `max_stale_s`. `GET /api/v1/nodes/{certname}/facts`, `GET /api/v1/facts`, `/facts/names` and `/facts/paths` show the merged PuppetDB and plugin view, with `source: "plugin:<id>"` on plugin facts, a `?source=` filter and per-fact `requires` permissions; an agent fact always wins over a plugin fact. An administrator opts in per fact (`PUT /api/v1/plugins/{id}/facts/{name}/settings`): `usable_in_rules` feeds the fact to classification (stale data counts as missing, `classification.freeze_on_provider_failure` keeps the last classification while a provider is unavailable, and classification changes caused by plugin facts are audited with the facts and values), and `exportable` adds it to `/api/v1/facter/export/{certname}` after a per-node preview (`GET /api/v1/plugins/{id}/facts/{name}/preview`) and a typed confirmation, only with the `facts:export:external` capability approved, with a size limit and an audit of every change of the exported set. The Plugins page has a new Facts tab with the catalog, provider status, toggles, preview and confirmations, and the node facts, the Facts page and group rules show a plugin badge (T89)
- Add plugin report types, export formats, annotations and datasets (M25): a plugin declares `contributes.report_types` (id, label, a JSON Schema subset for its parameters rendered as a form, a `generate` handler, `requires`) under `reports:provide`; a plugin type is a new `ReportType` (`plugin:<plugin-id>:<type-id>`) that is saved, scheduled and kept in the execution history like the core types, with its parameters in `query_config.custom_params` validated against the schema. A saved plugin report runs as a background job (the execution is returned as `running`) under the plugin's fuel, memory and time limits and a row limit (`plugins.reports.max_rows`, default 100,000), with rows delivered in chunks through the host API `reports.emit_rows`; the result is structured sections (`kpi`, `table`, `chart`, `text`) rendered and exported (JSON, CSV, PDF) by the host, never HTML, and executions of plugin types are kept for `plugins.reports.retention_days` (default 90). `contributes.export_formats` (under `reports:export:format`) adds formats rendered by a plugin `render` handler, limited to an allowlist of content types and `plugins.reports.max_export_mb`, always served as an attachment with `X-Content-Type-Options: nosniff` (`GET /api/v1/analytics/executions/{id}/export?format=plugin:<id>:<format>`). `contributes.report_annotations` (under `reports:annotate`) lets a plugin write typed annotations on Puppet run reports with the host API `reports.annotate`, typically from its `report.received` handler; PuppetDB reports are not changed, and the annotations appear as list columns (sortable and filterable when declared) and detail panels (`GET /api/v1/reports/annotation-columns`, `GET /api/v1/reports/{hash}/annotations`, `POST /api/v1/reports/annotations/lookup`). `contributes.datasets` declares typed datasets a plugin fills with `datasets.put`; they are queried by the custom report builder (`query_config.custom_params.dataset`), by users (`GET /api/v1/analytics/datasets`, `POST /api/v1/analytics/datasets/query`) and by other plugins with `datasets:read` (`datasets.query`). `GET /api/v1/analytics/report-types` and `/analytics/export-formats` list the core and plugin entries. The core now publishes `report.received` for new PuppetDB reports while a plugin subscribes (`plugins.reports.watch_secs`) and `report.generated` for every report generation. The Analytics page offers plugin report types with a parameters form, renders plugin results and running executions, exports to plugin formats and picks a dataset as the source of a custom report; the Reports page shows annotation columns and an annotations panel (T90)

### Changed
- `GET /api/v1/facter/export/{certname}` no longer requires `template`: without one it exports only the plugin facts enabled for export; in the `shell` format plugin facts are single-quoted so their values are never evaluated by the shell

## [0.45.0] - 2026-10-29

### Added
- Add batch and scheduled plugin updates (M24): a newer package uploaded with `POST /api/v1/plugins?stage=true` (the "Store only" option of the install dialog) is kept as a stored version without being activated; `GET /api/v1/plugins/updates` lists the available version of every plugin with the capabilities it would add and a rollback warning, `POST /api/v1/plugins/updates/apply` updates the selected plugins in one batch (per-plugin outcome `updated`, `pending_approval`, `up_to_date` or `failed`) and `POST /api/v1/plugins/{id}/update` updates one plugin, optionally to a given version; `PUT /api/v1/plugins/{id}/update-policy` sets an automatic update policy (`off`, `patch`, `minor`, `any`) and a five-field UTC cron update window, applied by a new scheduler (`plugins.updates.scheduler_enabled`, `plugins.updates.tick_secs`) that skips a version after it failed or was rolled back; an update that adds a capability not yet approved waits in `pending_version` while the previous version keeps running. The Plugins page has a new Updates tab with batch selection and the policy dialog (T86)
- Add stored plugin versions and rollback (M24): `GET /api/v1/plugins/{id}/versions` lists every stored version with its relation to the active one, schema level, added capabilities, revocation, 7-day usage and whether it can be activated; `POST /api/v1/plugins/{id}/rollback` reactivates the previous (or a given older) version after reverting the plugin database with the `.down` migrations of the version it leaves, and is refused with `rollback_blocked` before anything changes when one is missing; preflight and the versions list warn before an update whose migrations could not be reverted. The plugin details dialog shows the versions with update, rollback and revocation actions (T87)
- Add local plugin revocation (M24): `POST /api/v1/plugins/{id}/versions/{version}/revoke` (reason required) and `.../unrevoke` mark a stored version revoked; a revoked running version is taken out of play at once (`disabled`, reason `version_revoked`, no hooks run) and can no longer be enabled, updated to or rolled back to. Package hashes listed in `plugins.blocked_hashes` in `config.yaml` are refused at preflight and install and disabled (`version_blocked`) at the next load, reload or integrity check (T88)

### Changed
- Installing a newer version now records `plugin.update_pending` (audit and event) instead of `plugin.upgraded` when it waits for capability approval, and `plugin.update_staged` when it is only stored; updates, rollbacks and revocations emit `plugin.upgraded`, `plugin.update_pending`, `plugin.update_failed`, `plugin.rolled_back`, `plugin.version_revoked` and `plugin.version_unrevoked`, and every one of them, plus `plugin.rollback_failed` and `plugin.update_policy_changed`, is audited
- A capability added by a newer version no longer asks for approval again when the same capability with the same scope is already approved for the plugin (for example after a rollback and a new update)

## [0.44.0] - 2026-10-29

### Added
- Add plugin UI and SDK (M23): plugin pages and panels declared with `render: iframe` load from the verified package in a sandboxed iframe (`allow-scripts allow-forms`, no same-origin, no cookies or token) from `/api/v1/plugins/ui-assets/<token>/...`, an unguessable expiring path token created by `POST /api/v1/plugins/ui/sessions`; every response carries a CSP with a `sandbox` directive and `connect-src` limited to the approved `http:egress` hosts, only web files of the enabled version are served, and a disabled, upgraded or revoked plugin stops being served at once (T83). The `@openvox/plugin-sdk` TypeScript package (`sdk/typescript`) gives the page `getContext`, `showNotification`, `navigate`, `resize`, `on('theme.changed')` and a read-only `api.fetch` proxy gated by the plugin's approved `nodes:read`, `facts:read`, `reports:read`, `groups:read` and `users:read` capabilities and the user's own RBAC, over a MessageChannel handshake that only accepts the frame's own opaque-origin window (T84). The host exposes `--ov-*` design tokens (colors, fonts, radius, light and dark) as CSS custom properties and posts allowlisted values to frames on load and on every theme change (T85). The slot catalog is versioned and served at `GET /api/v1/plugins/ui/catalog` with each slot's context contract, `max_items` (enforced when serving the registry) and whether the host mounts it; the host now mounts `toolbar.global`, `footer.global`, `dashboard.widgets`, `node.detail.tabs`, `node.detail.actions`, `group.detail.panels`, `report.detail.panels`, `settings.sections` and `page` for declarative and iframe contributions (T85)

### Changed
- The security headers middleware keeps a Content-Security-Policy and Referrer-Policy that a handler already set instead of overwriting them, so sandboxed plugin pages keep their stricter policy
- Add plugin telemetry and governance (M22): every handler call (events, jobs, webhooks, lifecycle hooks) is measured per plugin, version and kind (calls, errors, traps, timeouts, latency histogram) and rolled up hourly into `plugin_usage_hourly` (T80); a per-plugin call quota (`plugins.governance.max_invocations_per_minute`, lowered by `runtime.limits.invocations_per_minute` in the manifest) refuses calls over the limit; a circuit breaker isolates a failing plugin (`plugins.governance.breaker_*`): it goes to `error` with its extension points out of play, an audit entry and a `plugin.circuit.opened` event are written, and it is tried again half open after an exponential backoff and closed after successful calls, or reset by an administrator (`POST /api/v1/plugins/{id}/circuit/reset`) (T81); `GET /api/v1/plugins/governance` and `GET /api/v1/plugins/{id}/metrics` feed a new Governance tab on the Plugins page with health, usage, breaker state and top consumers (T81); `GET /api/v1/plugins/metrics` exposes Prometheus metrics (`openvox_plugin_*`) for a scraper using an API key with `plugins:read` (T82)

## [0.43.0] - 2026-10-29

### Added
- Add the WASM runtime and host API for plugins (M20): `wasm` plugins run in wasmtime with a fresh store per call, fuel, a memory ceiling, a wall-clock deadline (epoch interruption), a per-plugin concurrency bulkhead and no WASI, files, network or clock; a trap, timeout or exhausted limit is a handled error that never affects the core or other plugins (T73, T76). Guests use a small JSON-over-memory ABI (`alloc`, `handle`, one `openvox.host_call` import) instead of the Component Model; this also makes `wasm` handlers of M21 events, jobs and webhooks run.
- Add the capability gate and approval flow (M20): effective capabilities are `declared ∩ approved ∩ plugins.policy`; administrators approve per capability (`GET/PUT /api/v1/plugins/{id}/capabilities`, optional capabilities via `optional: true`), `enable` is refused with `capabilities_not_approved` until every required one is approved, `plugins.policy.denied_capabilities` is a ceiling no approval can exceed, and an upgrade that adds capabilities stays pending (`pending_version`) while the previous version keeps running until it is approved (T74).
- Add plugin storage (M20): `kv` (quotas of 10,000 keys and 10 MB by default) and `db:own`, a private SQLite file per plugin with no `ATTACH`/`load_extension`/other schemas, a size cap and a per-query deadline, plus declarative `migrations/NNNN_name.up.sql|.down.sql` applied at enable and upgrade in one transaction each with checksums; `DELETE /api/v1/plugins/{id}?purge=true` deletes the data, `GET /api/v1/plugins/{id}/storage` shows usage and `GET/PUT /api/v1/plugins/{id}/config` stores settings (T75).
- Add plugin lifecycle hooks (`install`, `upgrade`, `enable`, `disable`, `uninstall`) called under the plugin timeout and audited; a failing `install`, `enable` or `upgrade` hook aborts the change (T76).
- Add the host API for plugins: `kv.*`, `db.query/exec`, `nodes.list/get`, `facts.get`, `reports.query`, `events.publish`, `audit.write`, `log.write`, `config.get` and `http.fetch` (https only, host allowlist, public addresses only after DNS resolution and on every redirect, 1 MiB responses). `email.send`, `notify.send` and `secrets.resolve` answer `unavailable` for now.

## [0.42.0] - 2026-10-28

### Added
- Add events, jobs and webhooks for plugins (M21): a durable event bus (`event_outbox`) whose dispatcher fans events out to enabled plugin subscriptions and outbound webhook endpoints with at-least-once delivery, priority ordering, host-evaluated payload filters, exponential-backoff retries, dead-lettering after `plugins.events.max_attempts`, a per-plugin concurrency bulkhead and handler timeouts, with plugin lifecycle and trust events (`plugin.installed|upgraded|enabled|disabled`, `plugin.trust.key_added|key_revoked`) published on it (T77); cron-scheduled plugin jobs from `contributes.jobs` that never overlap, are not replayed after downtime, are recorded per run and can be run on demand (T78); HMAC-SHA256 signed inbound webhooks at `/api/v1/plugins/{id}/webhooks/{hook}` (host-generated rotatable secret shown once, timestamp window, replay cache, rate and body limits) and administrator-managed signed outbound webhooks, plus admin endpoints under `/api/v1/plugins/events`, `/jobs` and `/webhooks/outbound` (T79). Handlers of `wasm` and `remote` plugins run through the runtime provided by M20; until then only built-in plugins can be invoked
- Add the plugin manager (M19): signed `.ovxp` packages with a validated `plugin.yaml` manifest, mandatory ed25519 signature verification at install and at every load (a package that is unsigned, tampered with, or signed by an unknown, revoked, expired or out-of-scope key is never installed or loaded), trusted key management through `/api/v1/plugins/trust/keys` and the Plugins page (separate `plugin_trust` permission, password re-authentication, fingerprint confirmation when trusting a key during install), plugin admin API and Plugins page (preflight, install, enable, disable, verify, uninstall, audited), periodic integrity re-verification, and a built-in runtime plus a permission-filtered slot registry for menus, pages and dashboard widgets with declarative rendering (T68, T69, T70, T71, T72)
- Add the M18 plugin platform proofs of concept in `poc/plugin-poc` and record the decisions in `docs/architecture/PLUGIN_POC_RESULTS.md`: per-plugin SQLite storage with enforced size, query-time and statement limits (T65), wasmtime fuel and memory limits inside Axum (T66), and the build and binary size impact of wasmtime (+6.4 MB stripped, about +1.7 to +2.7 MB compressed in the RPM) (T67)
- Add the plugin platform design documents and the Phase 11 roadmap (M18, S21, S22, S23)
- Audit update jobs in the shared audit log (`resource_type` `update_jobs`, queryable through `/api/v1/audit-logs`): requested (manual, schedule manual run and scheduled run), approved, rejected, cancelled, dispatched to a node, per-target result, finished and timed out after the maximum runtime (T62)

### Changed
- Adopt the Project Tracking Format for `ROADMAP.md` and `CHANGELOG.md`, moving roadmap reference material to `docs/PROJECT_OVERVIEW.md`, `docs/architecture/INVENTORY_UPDATES.md` and `docs/architecture/PLUGIN_PLATFORM_ROADMAP.md` (S20, S23)

### Postponed
- Postpone multi-tenant plugin scoping to the backlog: it is deferred out of the first plugin platform release and the design keeps it reachable (T114)
- Postpone the plugin marketplace to the backlog: it is deferred out of the first plugin platform release and the design keeps it reachable (T115)

## [0.41.6] - 2026-10-26

### Added
- Add a memory monitor that samples cgroup `anon` memory against `MemoryHigh` (falling back to RSS) every 30 s, warns from 80% of the limit and exits non-zero after 4 consecutive samples at or above 95% so systemd restarts a healthy instance, configurable under `memory_monitor` (`enabled`, `interval_secs`, `warn_percent`, `restart_percent` (0 disables), `restart_after_samples`, `fallback_limit_mb`) and reported as a `memory` component by `/api/v1/health/detailed` (T37)

### Changed
- Double the packaged systemd memory limits to `MemoryHigh=6G` / `MemoryMax=12G` (was 3G/6G) after a production hang at the 3G ceiling (T37)

## [0.41.5] - 2026-10-16

### Fixed
- Fix RPM and DEB package builds failing with "patch location `vendor/samael` does not contain packages matching `samael`" by copying `vendor/` in `scripts/build-packages.sh`; this also affected 0.41.2 to 0.41.4, so 0.41.5 is the first release since 0.41.1 to ship RPM and DEB packages (T24)

## [0.41.4] - 2026-10-16

### Changed
- Update dependencies: `dirs` 7.0, `rstest` 0.27, the Rust minor-version group (5 crates) and the frontend npm minor-version group (11 packages)

## [0.41.3] - 2026-10-07

### Fixed
- Dispatch update jobs to, and accept results from, nodes whose agents report an upper-case certname (e.g. `SEGDC1VPR0009.FGV.BR`), which were previously compared case-sensitively so the job never arrived and failed after the 240-minute maximum runtime (T58)

## [0.41.2] - 2026-10-06

### Fixed
- Add the `puppet` user to the `openvox-webui` group in the RPM and DEB install scripts so puppetserver can still read `/etc/puppetlabs/code/environments` (owned `openvox-webui:openvox-webui`, mode `750`); restart puppetserver after installing so the new group membership takes effect (T24)

## [0.41.1] - 2026-08-28

### Added
- Add a variable value filter to the machine variable assignments report, matching case-insensitively across strings, numbers, booleans, arrays and objects before pagination so totals and page boundaries stay accurate (T35)

## [0.41.0] - 2026-08-28

### Added
- Add a machine variable assignments report to Analytics showing every effective external variable each machine receives after group inheritance and overrides, with independent machine and variable searches, environment and matched-group context, and pagination (T35)

### Fixed
- Fix repository validation after the August 2026 dependency rollup by aligning the declared Rust 1.88 and Node.js 22.22.2 toolchains with the updated dependencies, using the TypeScript 6 API supported by `typescript-eslint`, clearing formatter and lint warnings, retaining `samael` 0.0.19 until its no-`xmlsec` build is fixed upstream, and running the previously skipped alert-rule BDD scenarios

## [0.40.7] - 2026-07-29

### Fixed
- Fix node status alert rules so they detect stale nodes: the evaluator now exposes `node.last_report` (hours since the last Puppet run, recomputed on every evaluation), `node.last_report_minutes`, `node.last_report_at`, `node.never_reported`, `node.name`, `node.deactivated` and `node.expired`, and triggered alerts record each node's last report time and age (T19)
- Fix alert conditions on a field that does not exist for the evaluated subject matching with the `!=` operator and firing for every node, treating a JSON `null` value as absent (T19)
- Implement the `not_in`, `exists` and `not_exists` condition operators offered in the alert rule form, which previously evaluated to false and were logged as unknown operators (T19)

## [0.40.6] - 2026-07-28

### Added
- Add Windows package inventory via Chocolatey (`choco list`) and winget (`winget export`), replacing the hardcoded empty package list (T46)
- Add Chocolatey sources to the Windows repository inventory and read `winget source export` JSON instead of parsing the localised fixed-width table (T46)
- Add Windows runtime inventory for IIS application pools (runtime version, pipeline mode, identity, assigned sites and applications), .NET and .NET Core shared runtimes, .NET Framework, and registered JDK/JRE installations (T46)
- Add Windows OS inventory fields: product name as edition, Update Build Revision as patch level, `DisplayVersion` (e.g. `23H2`) as update channel, and the last successful update from the Windows Update agent history with a `Win32_QuickFixEngineering` fallback (T46)
- Execute Windows update jobs instead of rejecting them with "Unsupported OS family", driving the Windows Update agent over COM for system and security patching (no PSWindowsUpdate dependency) and Chocolatey or winget for package install, update and remove (T58)
- Collect per-user installed applications from every loaded `HKEY_USERS` profile hive instead of only the `LocalSystem` `HKCU`, and filter out system components and update or hotfix registry entries (T46)

### Changed
- Move the platform path resolution used by the custom facts into a single pluginsynced helper, `lib/puppet_x/openvox_webui/paths.rb`, shared by `openvox_inventory` and `openvox_classification` (T38)
- Route the four `openvox_classification.rb` facts through one `OpenVoxClassification` module covered by unit tests in `test/openvox_classification_test.rb` (T38)

### Fixed
- Fix node classification on Windows by reading `%PROGRAMDATA%\PuppetLabs\facter\openvox-client.yaml` (with a literal `C:\ProgramData` fallback), so `openvox_classification`, `openvox_groups`, `openvox_classes`, `openvox_variables`, `openvox_environment` and the per-variable facts are no longer empty there (T38)
- Fix inventory collection on Windows by reading the same `openvox-client.yaml` location in the `openvox_inventory_status` fact, whose `confine` block never matched so the collector never ran even with `inventory_enabled => true` (T38)
- Resolve the Windows Puppet confdir (`%PROGRAMDATA%\PuppetLabs\puppet\etc`) for certname discovery and the mTLS certificate and CA fallbacks in both classification and inventory, so Windows nodes authenticate without explicit `ssl_cert` and `ssl_key` (T38)
- Fix `auto_generate_classification_key` on Windows by storing the key at `%PROGRAMDATA%\PuppetLabs\facter\openvox-classification-key` (Unix keeps its path, so existing keys are reused) and by requiring `fileutils`, whose absence made generation fail with `uninitialized constant FileUtils` (T38)
- Offer the client certificate on every HTTPS classification request instead of only when `ssl_verify` is enabled, so nodes combining `ssl_verify => false` with certificate authentication no longer get `401` (T31)
- Invoke PowerShell with `-EncodedCommand` instead of replacing newlines with `; `, which produced invalid PowerShell for multi-line constructs and broke the Windows application and IIS site collectors (T46)
- Fix `command_available?` on Windows by using `where` instead of the POSIX `command -v`, so Docker/Podman discovery and package-manager detection work there (T49)
- Fix Windows local user records to carry group membership, profile paths and an ISO 8601 last-logon timestamp, and derive the account type from the well-known RID instead of treating every disabled account as a system account (T49)

## [0.40.5] - 2026-07-28

### Fixed
- Make the Windows bootstrap register and start the OpenVox agent as a service reliably: write `puppet.conf` to `%PROGRAMDATA%\PuppetLabs\puppet\etc` with `runinterval = 30m` and a backup of any existing config, re-assert the Automatic startup type with `sc.exe config`, wait for the service to reach `Running` and report its state, startup mode and exit code otherwise, run a repair install (`REINSTALL=ALL PUPPET_AGENT_STARTUP_MODE=Automatic`) when the service is missing, treat msiexec exit codes 3010 and 1641 as success, run the initial `puppet agent --test` with the service stopped and check its exit code, and exit non-zero with remediation steps when the service is not running (T28)
- Stop the Windows bootstrap from clobbering unrelated `*_server` settings such as `ca_server` in an existing `puppet.conf` (T28)

## [0.40.4] - 2026-07-28

### Fixed
- Fix RPM package builds failing with `nothing provides openssl-libs(x86-64) = ...` by pulling BaseOS, AppStream and Extras from `dl.rockylinux.org` instead of the mirrorlist, since independently syncing mirrors could make the dnf transaction unsolvable; this is the actual cause of the failure 0.40.3 attempted to fix (T24)

## [0.40.3] - 2026-07-28

### Fixed
- Fix RPM package builds failing with an `openssl-libs` dependency error by using the maintained `rockylinux/rockylinux:9` image instead of the deprecated docker-library `rockylinux:9` image (T24)
- Verify that the package builder images are `linux/amd64` and executable on the host, so builds on Apple Silicon or ARM hosts fail fast with an actionable message (T24)
- Drop `baseUrl` from `frontend/tsconfig.json` in favour of a `./src/*` path mapping, which TypeScript 7 requires

## [0.40.2] - 2026-07-28

### Changed
- Update dependencies with no functional changes: the Rust minor group (14 crates), the npm minor group (17 packages) and TypeScript from 6.0.3 to 7.0.2

## [0.40.1] - 2026-07-21

### Added
- Highlight group-sourced facts on the node detail Facts tab by sorting them to the top, styling them with an accent background, tagging them with a "Group fact" badge and showing their count in the footer stats (T13)

## [0.40.0] - 2026-07-21

### Changed
- List only the groups whose classification rules match the node's facts on the node detail Groups tab, evaluating rules server-side through `GET /nodes/{certname}/classification` instead of filtering client-side on rule count (T13)

### Fixed
- Fix the node autocomplete search box rendering its placeholder under the search icon because the `.input` padding shorthand overrode the icon-clearing left padding

## [0.39.1] - 2026-07-21

### Changed
- Replace the fixed node dropdowns with searchable autocompletes backed by server-side search, so nodes beyond the configured page size can be selected: Groups → Pin Node queries as you type, excludes already-pinned nodes and only accepts existing nodes, and Facter Templates → Generate searches existing nodes while still accepting any certname (T13)

## [0.39.0] - 2026-07-20

### Added
- Add an `Update Job` alert rule type that fires when update jobs fail or time out, matches on `job.status`, `job.operation_type`, `job.timed_out`, `job.failed_targets`, `job.total_targets` and `job.runtime_minutes`, is evaluated by the update scheduler, and lets a `job.runtime_minutes` condition reference the configured maximum runtime (T41)
- Add an "Update Jobs" Settings tab with a configurable maximum update-job runtime (default 240 minutes, previously a hard-coded 120-minute per-target timeout) after which running jobs are failed automatically (T41)

### Fixed
- Show triggered alerts in the notification bell of every user instead of only the rule's creator, including alerts from rules without a creator that were filed under a `"system"` user nobody could see (T19)

## [0.38.0] - 2026-07-17

### Added
- Add a clickable list icon next to the Node Groups matched-nodes summary that opens a modal listing every matched node, each linking to its node detail page (T13)

## [0.37.20] - 2026-07-14

### Fixed
- Restore a compiling build after dependency updates by pinning `samael` to `=0.0.19` (0.0.21+ gate `quick-xml` imports behind `xmlsec` and fail with `default-features = false`) and migrating `services::backup_encryption` to the `chacha20poly1305` 0.11 / `aead` 0.6 API, and verify the full backend and frontend test suites and the production build pass

## [0.37.19] - 2026-07-01

### Added
- Add Windows (Server 2019/2022) to the module's `operatingsystem_support` metadata (T38)
- Add unit tests for `openvox_webui::client` covering the Windows, Linux and macOS code paths for config dir, SSL dir and file ownership defaults (T38)

### Changed
- Migrate the module's development tooling from PDK to Regent, removing `pdk.yaml` and the `pdk-version`, `template-url` and `template-ref` keys from `metadata.json` (T25)
- Render the `openvox_webui::enc` fact file from a plain interpolated string instead of a heredoc, with identical output, because Regent's manifest parser cannot parse the heredoc (T32)

### Fixed
- Support Windows agents in `openvox_webui::client` by defaulting `config_dir` to `C:/ProgramData/PuppetLabs/facter` on Windows and `/etc/puppetlabs/facter` elsewhere, and by resolving the Puppet SSL directory and `File` owner, group and mode per platform, leaving POSIX ownership unmanaged on Windows (T38)

## [0.37.18] - 2026-07-01

### Changed
- Pass `-SkipCertificateCheck` to `Invoke-WebRequest` in the Windows bootstrap command when "Ignore SSL certificates" is enabled instead of setting a permissive `ServerCertificateValidationCallback`, and remind users to run it with PowerShell 7 (`pwsh`) because Windows PowerShell 5.1 lacks that parameter (T28)

## [0.37.17] - 2026-07-01

### Fixed
- Fix the Windows bootstrap script reporting "OpenVox Server URL is not configured" when it is, by splitting the `{{OPENVOX_SERVER}}` sentinel so placeholder substitution no longer turns the guard into an always-failing self-comparison, matching the Linux script (T28)

## [0.37.16] - 2026-06-30

### Added
- Add an "Ignore SSL certificates" checkbox (default unchecked) to the Add Node page that makes the Linux bootstrap command use `curl -k` and the Windows command skip certificate validation, so nodes can enroll against servers with self-signed certificates (T27, T28)

## [0.37.15] - 2026-06-26

### Fixed
- Dispatch group update jobs to all of the group's matched nodes instead of only its pinned nodes, using the same classification-aware resolver as the UI for manual dispatch, preview, manual schedule run and the schedule scheduler (T59)

## [0.37.14] - 2026-06-26

### Fixed
- Fix dispatching updates to "All outdated nodes" failing with a 400 error by sending a `target_all_outdated` flag that the backend resolves to every currently outdated node when creating or previewing an update job (T59, #151)

## [0.37.13] - 2026-06-26

### Fixed
- Repair the backend test suite by seeding an active auth session in the alert rule integration tests and updating the `require_permission_middleware` doctest to the current `AppState`/`AppConfig` shape
- Pin `samael` back to 0.0.19 because 0.0.21 fails to compile without the `xmlsec` feature, which broke the default build

## [0.37.12] - 2026-06-26

### Added
- Return a fleet-wide `by_health` breakdown (healthy, warning, critical, unknown) from `GET /api/v1/nodes/stats`, computed by PuppetDB and mirroring the dashboard's per-node health logic (T34)

### Fixed
- Compute the dashboard status overview cards and Node Status Distribution chart from fleet-wide server-side aggregates instead of the paginated list capped at 100 nodes (T34, #150)

## [0.37.11] - 2026-06-18

### Added
- Add `pagination_default_limit` and `pagination_max_limit` class parameters that render the `pagination` section of `config.yaml`, so page sizes for `/nodes` and `/facts` can be managed through Puppet and Hiera (T34, T25)

## [0.37.10] - 2026-06-18

### Added
- Add server-side pagination with Previous/Next controls to the Nodes page, showing the true fleet-wide count through a new `X-Total-Count` header and filtering by search and status in PuppetDB instead of over a list truncated at 100 (T34, #142)
- Add a `GET /api/v1/nodes/stats` endpoint returning aggregate node counts (total, by status, by environment) computed by PuppetDB, used by the Analytics overview so "Total Nodes" and "Environments" stay accurate regardless of fleet size (T34)
- Add a `pagination` configuration section (`default_limit`, `max_limit`) to override the default and maximum page size of the `/nodes` and `/facts` endpoints (T34)

### Changed
- Use the configurable `pagination.default_limit` (default 100) in the `/nodes` and `/facts` list endpoints and clamp client-requested `limit` values to `pagination.max_limit` (default 5000) (T34)

## [0.37.9] - 2026-06-16

### Fixed
- Complete the 0.37.8 fix for Code Deploy "Failed to fetch from remote" over HTTPS by enabling the `https` and `ssh` features of `git2` 0.21 (which defaults to none, producing `there is no TLS stream available; class=Ssl (16)`) alongside `vendored-libgit2` and `vendored-openssl`, and by installing `perl-core` in the RPM and DEB builder images to compile the vendored OpenSSL (T30)

## [0.37.8] - 2026-06-16

### Fixed
- Fix Code Deploy "Failed to fetch from remote" over HTTPS by building `git2` with `vendored-libgit2` and `vendored-openssl`, because the bundled libgit2 had no TLS backend; this was incomplete until 0.37.9 enabled the `https` and `ssh` transports (T30)

## [0.37.7] - 2026-06-15

### Fixed
- Fix alert rules with simple-format conditions (Node Status connection state, Compliance status, Report Failure status) never matching, by matching a literal flat key such as `node.status` before falling back to nested traversal in field lookups (T19)

## [0.37.6] - 2026-06-15

### Added
- Make the dashboard Patch Age chart interactive, opening a drill-down of the nodes in a clicked bucket with each node's age and last-patched time (T57)
- Remember which Node Groups tree groups are expanded or collapsed across visits in a cookie, and add collapse-all and expand-all controls to the "All Groups" header (T13)

### Fixed
- Show feedback for "Evaluate Rules" on the Alerting page: a result banner with the number of triggered alerts, a hint when there are no enabled rules, and an error message on failure (T19)
- Restore a compiling backend after the `sqlx` 0.8.6 → 0.9.0 and `git2` 0.20 → 0.21 bumps by wrapping dynamic SQL strings with `AssertSqlSafe` and handling the `Option` to `Result` accessor changes (`Remote::url`, `Signature::name`/`email`, `Commit::message`, `Reference::shorthand`) with `.ok()`

## [0.37.5] - 2026-06-15

### Changed
- Pre-populate the "Parent Group" field with the selected group when creating a new node group (T13)

## [0.37.4] - 2026-05-29

### Security
- Remove the deprecated `X-XSS-Protection` response header, since modern browsers ignore it and the legacy filter could itself be abused, leaving XSS protection to the Content-Security-Policy and React's default output escaping (T23)

## [0.37.3] - 2026-05-21

### Fixed
- Fix the Activity Heatmap rendering all white because Tailwind purged the dynamically interpolated `bg-success-*`, `bg-warning-*` and `bg-danger-*` classes, by using inline `backgroundColor` styles with an explicit color ramp and a `min-w-[12px]` cell floor (T15)

## [0.37.2] - 2026-05-21

### Added
- Add an hourly report summary table (`report_hourly_summary`) with `GET /api/v1/reports/hourly-summary?hours=N` and `GET /api/v1/reports/activity-heatmap?days=N`, so "Report Metrics Over Time" (24h/7d/30d) and the Activity Heatmap read pre-aggregated data instead of fetching up to 10,000 reports per page load (T33)

### Changed
- Refresh the daily and hourly report summary tables in a single PQL fetch per cycle (one `reports[end_time, status]` projection over the rolling 31-day window), cutting the per-cycle PuppetDB roundtrips by about 56× (T33)

## [0.37.1] - 2026-05-21

### Fixed
- Replace the deprecated `quick_xml::Attribute::unescape_value` with `normalized_value(XmlVersion::Implicit1_0)` in the repository checker to silence quick-xml 0.40 deprecation warnings (T52)

## [0.37.0] - 2026-05-21
<!-- Pre-split accumulation: the previous puppet/CHANGELOG.md filed every change made between 0.28.0 and 0.37.0 here; the individual 0.29.0 to 0.36.x releases were never recorded. Phase 10.x, ENC watchdog and inventory-database entries were moved to 0.28.0 and 0.36.1 on git-date evidence. -->

### Added
- Add a pre-aggregated daily report summary (`report_daily_summary` table) populated hourly from PuppetDB, read by `GET /api/v1/reports/daily-summary` for the Dashboard "Weekly Activity Trend" chart instead of fetching up to 5000 reports per page load (T33)
- Prune inventory rows (snapshots, packages, applications, web, runtime, container and user data, update status, repo configs) for certnames no longer active in PuppetDB from the inventory maintenance scheduler, fixing "Inventory Coverage / reporting nodes" exceeding "Total Nodes" (T44)
- Add a cancel button to the Update Jobs UI for jobs in `pending_approval`, `approved` or `in_progress`, backed by `POST /api/v1/inventory/updates/{job_id}/cancel` (T61)
- Add an inline compliance rule editor to create and edit compliance baselines, with add and remove rule controls and fact, operator and value configuration (T39)
- Add edit support for compliance baselines (PUT endpoint and edit modal), a help guide with tips on naming, severity levels and rules, and placeholder text in the form fields (T39)
- Add server-backed auth session tracking so idle timeout enforcement survives page refreshes and token reuse (T36)
- Add optional node group selection to drift detection baselines in the create and edit modals (T39)
- Add a `classification.disable_authentication` config flag (default `false`) that disables authentication only for the public node environment and classification endpoints (T31)
- Add repository-based package version checking, where nodes report their configured repository metadata (YUM, APT, Zypper, Winget) and the server periodically fetches the latest package versions from the repositories (T52)
- Add the `fleet_repository_configs` and `node_repository_configs` tables, a `RepoCheckerService` parsing YUM (`repodata/primary.xml`) and APT (`Packages.gz`) metadata, and a background repo checker scheduler with a configurable interval (default 24h) (T52)
- Add the `GET /inventory/repositories` and `POST /inventory/repositories/check` endpoints to list fleet repositories and trigger a manual check (T52)
- Add facter collector methods for YUM, APT, Zypper and Winget repository discovery, and make `winget` the default Windows package repository source (T52)
- Add a `source_kind` field to `OutdatedInventoryItem` to distinguish "repo-checked" from "fleet-observed" outdated determinations (T53)
- Add an "Update Schedules" tab to Node Groups for one-time and recurring (cron) update tasks with optional approval workflows, backed by the `group_update_schedules` table, CRUD endpoints (`GET/POST /groups/:id/update-schedules`, `PUT/DELETE /groups/:id/update-schedules/:scheduleId`, `POST .../run`) and a background scheduler that creates UpdateJobs when schedules are due (T60)
- Add an Updates analytics dashboard tab with fleet update metrics, compliance charts, patch age distribution, top outdated software and update job history (T55, T56)
- Add drill-downs for outdated software (affected nodes with versions), compliance categories (node lists) and update jobs (per-target results), with backend endpoints for outdated software and compliance category queries (T56)
- Add drill-down modals to the Dashboard Inventory Compliance cards and pie chart and to Top Outdated Software (T56)
- Add Windows bootstrap support through a PowerShell script served from `/api/v1/bootstrap/windows-script` that discovers and installs the latest OpenVox Agent MSI from downloads.voxpupuli.org, with a copy-to-clipboard, non-interactive and dry-run command section on the Add Node page (T28)
- Add container inventory collection for Docker CE, Docker Enterprise and Podman with status, image, ports, mounts and runtime type, and local user inventory with UID, groups, shell, home directory, lock status and last login on Linux, macOS and Windows, shown in new containers and users tabs with filtering and search (T49)
- Make the inventory client poll for and execute pending update jobs (system patch, security patch and package operations), and refresh the version catalog and update statuses after each inventory submission (T61)
- Add an Updates management page with Update Status, Update Jobs, Version Catalog and Vulnerabilities tabs, and an update dispatcher with All Updates, Selected Packages and Security Updates Only scopes (T58, T59)
- Add CVE vulnerability detection with NVD 2.0 and CISA KEV feeds, configurable feed sources in Settings with add, edit, delete and sync controls, and background feed sync and vulnerability match schedulers with configurable intervals (T40)
- Add a Dashboard vulnerability view with severity distribution and affected nodes, and node-level vulnerability warnings in the Inventory tab with an expandable CVE table (T40)
- Add a `SecurityPatch` update operation type that resolves vulnerable packages from CVE matches, and a dry-run preview endpoint showing per-node package changes for update jobs (T40, T58)
- Add a `Vulnerability` alert rule type with notifications for critical and KEV matches (T40, T19)
- Add the `openvox_inventory_status` fact and `openvox_webui::client` options to enable inventory collection, control submission and cap collected item counts (T43)
- Add an environment group feature that assigns environments instead of filtering by them, and a Match All Nodes option controlling groups without rules (T13)
- Add a shared key authentication option for the classification endpoint through `classification.shared_key` or `CLASSIFICATION_SHARED_KEY`, with `classification_key` and `auto_generate_classification_key` support in the facter client, ENC script, `openvox_webui` class and `openvox_webui::client` class (T31)
- Add an unauthenticated `/api/v1/nodes/:certname/environment` endpoint returning only the environment assignment, for early environment detection before certificates are available, and fall back to it in the ENC script when `/classify` authentication fails (T31)

### Changed
- Use the dedicated `/environment` endpoint, which needs no authentication, in the `openvox_environment` fact (T31)
- Use async database queries for group permission checks for better performance and consistency (T6)
- Move the frontend lint toolchain to ESLint 10 with updated TypeScript and React plugin dependencies
- Restyle the "New Baseline" button as outlined and show edit (pencil) and delete icons side by side on baseline cards (T39)
- Raise the `inventory_max_items` default from 500 to 10,000 and its upper bound from 5,000 to 50,000 (T45)

### Fixed
- Fix node deletion authorization so users with `nodes:delete` granted through RBAC roles can delete nodes, the Delete button is disabled without the permission and 403 errors show a clear message (T29)
- Fix the package post-install script to use the agent `certname` (or FQDN) instead of `localhost` for the PuppetDB URL when PuppetDB is on the same host so TLS matches the Jetty certificate, and make a failed connection check only warn instead of aborting `dpkg`/`apt` (T24)
- Fix login session persistence after a browser refresh by waiting for auth store hydration before protected-route redirects (T36)
- Retry authenticated API requests with the refresh token when the access token expires (T36)
- Fix intermittent WebUI freezes by hardening browser storage access, showing a hydration loader and adding API request timeout defaults
- Fix SQLite contention spikes during inventory ingestion by serializing version-catalog refreshes and debouncing post-ingest refresh triggers (T44)
- Fix frontend lint and hook-order issues across Node Detail, Alerting, Login, Notifications and the auth and session stores
- Fix the report metrics over time chart by fetching a 30-day window (`since`) with a 10,000-report limit and linear interpolation to avoid misleading smoothing (T15)
- Fail hung update jobs by marking dispatched targets with no agent response within 2 hours as failed and rolling up the parent job status (T61)
- Fix the compliance baseline modal action buttons to use the shared design-system button styles (T39)
- Log users out automatically after 30 minutes of inactivity in both the GUI and protected API session validation (T36)
- Show the selected group name instead of the raw group ID on drift baseline cards, and an explicit "All nodes" scope when no group is selected (T39)
- Fix the Oracle Linux and RedHat collector missing `Last Successful Update` when `dnf history` reports abbreviated actions like `E, I, U`, and detect the last successful system update time from dnf/yum history, apt logs and zypper history instead of always reporting "Never recorded" (T45)
- Fix false-positive outdated package detection on fleets mixing OS major versions (e.g. el8 and el9) by adding an `os_version_pattern` dimension to the version catalog (T53)
- Fix the Update Compliance donut chart legend showing "value" and always include the Compliant, Outdated and Stale categories even at zero (T56)
- Fix RPM and DEB package builds failing on the missing `react-is` peer dependency required by `recharts` v3 (T24)
- Fix inventory submission 422 errors by making `image` optional in `HostContainerInventoryItem`, so runtime-only entries such as Docker Engine are accepted (T49)
- Install the base64 gem for r10k compatibility with Ruby 3.2, since puppet_forge requires >= 0.2.0 but Ruby 3.2 ships 0.1.1 (T30)
- Fix the dashboard stats grid so the 5 status cards fit on one row (T15)
- Fix the Activity Heatmap showing "No activity data available" by parsing PuppetDB raw metrics format (`{data: [...], href: "..."}`) as well as the pre-parsed format (T15)
- Fix the outdated software "Affected Nodes" count being inflated by duplicate package entries such as gpg-pubkey by counting unique nodes per package (T56)
- Fix the dashboard stats cards not summing to Total Nodes by adding a Warning category for stale nodes and aligning all cards to health-based classification (T15)
- Add the openvox-webui user to the puppet group in the ENC manifest for r10k cache directory access (T30)
- Fix r10k deployments being marked failed when killed by SIGSYS or SIGPIPE after completing successfully (T30)
- Collect all packages instead of capping at 500 items per category, and remove the frontend 250-item display cap for packages and applications in favour of progressive loading (T45)
- Fix update jobs staying in "queued" by executing them on the client's next Puppet run (T61)
- Populate the version catalog without requiring `inventory.enabled: true` in the server config (T52)
- Default r10k deployments to `pool_size: 1` to work around a Ruby 3.2 segfault in `File.chown` under multithreading, through the new `r10k_pool_size` config option and `code_deploy_r10k_pool_size` Puppet parameter, which is written to the generated `r10k.yaml` (T30)
- Remove the invalid `--pool-size` CLI argument from r10k invocations (T30)
- Fix intermittent r10k deployment corruption leaving partial modules by sending SIGTERM before escalating to SIGKILL after 30 s on timeout, no longer marking signal-terminated r10k processes successful, setting `/tmp` as the working directory of the spawned process and adding a `purge_allowlist` to the generated `r10k.yaml` that protects deployment marker files (T30)
- Fix pinned nodes not matching their group when parent groups do not match via rules, and make child groups match only nodes that also match their parent for non-pinned nodes (T13)
- Fix the bootstrap script to use Vox Pupuli release packages from apt.voxpupuli.org with a manual configuration fallback, detect and work around broken release packages that create invalid APT sources, clean up broken openvox repository configurations before a fresh install, and disable automatic service restarts (needrestart) during package installation (T27)
- Keep the current rule values visible when opening the classification rule inline edit form (T13)

### Security
- Require client certificate authentication (mTLS) on the classification endpoint `/api/v1/nodes/:certname/classify` (T31)
- Add an optional shared key authentication alternative to mTLS for debugging (T31)

## [0.36.1] - 2026-04-27
<!-- Date and release attribution inferred from git history (commits aea33b9, f96fe04 dated 2026-04-27); the old root CHANGELOG.md accumulated these entries under Unreleased/0.41.0 and puppet/CHANGELOG.md under 0.37.0. -->

### Added
- Add a self-healing ENC watchdog to the Puppet module: `openvox_webui::enc` deploys a sibling `${enc_script_path}.template` (byte-identical to the live script), `/opt/openvox/enc-watchdog.sh` and a systemd timer (`openvox-enc-watchdog.timer`, every 5 minutes) that probes the ENC end-to-end, restores the script from the template when it is missing or broken and restarts puppetserver when the JVM exec wedge ("Cannot run program ... error=2") is detected in the journal, breaking the deadlock where a broken ENC stops puppetserver from compiling the catalogs that would repair it, configurable through `enable_watchdog`, `puppetserver_service_name`, `puppet_user`, `watchdog_allow_restart` and `watchdog_journal_lookback_min` (T32)
- Add an inventory maintenance scheduler that prunes snapshots past the retention policy, checkpoints the WAL and runs `PRAGMA optimize`, plus a longer-cadence job that runs `VACUUM` on the inventory database (T44)
- Add a `--reset-inventory-migration` CLI flag that clears the migration marker so the one-shot migrator runs again on the next startup (T44)
- Add an `AppState::inventory_repository()` helper that builds an `InventoryRepository` bound to the correct pool and config (T44)

### Changed
- Breaking: move inventory data (snapshots, packages, applications, containers, users, update jobs, repository configs, group update schedules) to a dedicated SQLite database at `/var/lib/openvox-webui/inventory.db`, with a one-shot migrator that moves existing rows out of the main database on first start, truncates the legacy tables and schedules a background `VACUUM`, while inventory endpoints return 503 until it completes, to stop SQLite write-lock contention from heavy inventory POSTs blocking all UI reads and pushing the service past its cgroup memory soft limit (T44)
- Add the `database_url`, `keep_raw_payload`, `snapshot_retention_per_node`, `maintenance_interval_secs` and `vacuum_interval_secs` knobs to `InventoryConfig`, all with defaults so existing deployments need no change (T44)
- Raise the packaged systemd unit to `MemoryHigh=3G` / `MemoryMax=6G` (was 1G/2G) for SQLite page cache and request buffers, and move `StartLimitIntervalSec` and `StartLimitBurst` from `[Service]` to `[Unit]` to silence systemd warnings (T24)
- Write `host_inventory_snapshots.raw_payload` as NULL by default, restorable with `inventory.keep_raw_payload: true`, because the normalized per-item tables carry everything the UI reads (T44)

### Fixed
- Show pinned nodes in every ancestor group by propagating pinned membership up the ancestor chain with `MatchType::Inherited`, so ancestors such as `Develop` and `Linux` no longer report "0 nodes matched" for a node pinned to a leaf group, and evaluate ancestor-level rules for pinned nodes instead of short-circuiting (T13)

## [0.28.0] - 2026-03-19
<!-- Phase 10 delivery entries moved here on git-date evidence (commit 96d1786 "Implement phase 10 inventory and update management", tag v0.28.0, 2026-03-19). -->

### Added
- Add the Phase 10.1 inventory foundation with an inventory snapshot schema, an authenticated node ingestion endpoint, a node inventory history API and an inventory UI on the node detail page (T42, T43)
- Add Phase 10.2 collector support to the Puppet client module for OS-specific inventory gathering and submission to the node inventory APIs, covering Linux, Windows and macOS package and application, website and runtime discovery (T45, T46, T47, T48)
- Add Phase 10.3 node inventory UX with searchable per-node inventory sections, filter controls and richer history views (T50, T51)
- Add Phase 10.4 inventory intelligence with a scheduled version catalog refresh, stale inventory detection, per-node outdated status and inventory summary and catalog APIs (T52, T53, T54)
- Add Phase 10.5 fleet inventory dashboard reporting with compliance, patch age, platform distribution and top outdated software analytics (T55, T56, T57)
- Add the Phase 10.6 update orchestration foundation with persisted update jobs, an approval workflow, node polling and result APIs, and frontend client types for update operations (T58, T59, T60, T61)

### Fixed
- Rebuild PuppetDB dotted fact paths into nested JSON and include `catalog_environment` in group matched-node lookups, so hierarchical classification rules return the expected nodes (T13)
- Keep dispatching queued targets while a multi-node update job is `in_progress` instead of stranding them after the first node claims it (T59)
- Use the full last 7 days of reports for the dashboard weekly activity trend, and fall back to observed install timestamps for patch age analytics when explicit update history is missing (T15, T57)
- Make the Puppet inventory collector work on older Ruby runtimes by replacing `filter_map` and add collector normalization tests (T45)

## [0.26.0] - 2026-01-22
<!-- Release attribution inferred: the old root CHANGELOG.md accumulated these entries under Unreleased/0.41.0; git shows them added on 2026-01-22, when tags v0.25.0 and v0.26.0 were both created. -->

### Added
- Add global SMTP configuration through a key-value settings table and repository, an "Email/SMTP" tab in Admin Settings (host, port, username, password, sender, TLS) and `GET/PUT /api/v1/settings/smtp` endpoints (T19)
- Simplify email notification channels to a recipient address only, with SMTP settings injected automatically from the global configuration (T19)
- Add a warning in the Alerting page when no notification channels are configured, and disable the "New Rule" button with a warning tooltip (T19)
- Send real emails with the lettre library for test notifications and alerts, using HTML templates with severity-based styling, and show recipient addresses on channel cards and loading, success and error feedback on the test button (T19)
- Create system notifications in the Notifications panel when alerts trigger, and log alert rule evaluation in detail (enabled rule count, PuppetDB status, empty rules lists, silenced rules, cooldown status and evaluation errors) to debug why rules do not trigger (T19)
- Support simple and advanced condition formats in alert rules on the backend, with a frontend toggle between them and automatic handling of both during deserialization (T19, S24)
- Add a comprehensive alert condition evaluation engine with 11 condition types (NodeStatus, NodeFact, ReportMetric, EnvironmentFilter, GroupFilter, NodeCountThreshold, TimeWindowFilter, LastReportTime, ConsecutiveFailures, ConsecutiveChanges, ClassChangeFrequency), operators `=`, `!=`, `~`, `!~`, `>`, `>=`, `<`, `<=`, `in`, `not_in`, `exists`, `not_exists`, `contains`, `not_contains`, AND/OR logic, String, Integer, Float and Boolean data types, a `RuleEvaluator` running every 5 minutes, a `/api/v1/alerting/rules/:id/test` endpoint and the alert rule, condition and trigger database schema (T19, S24)
- Add a frontend condition builder with add, remove, duplicate and per-condition enable toggles, context-sensitive inputs, AND/OR operators, real-time validation and summary, dark mode support, updated TypeScript types and integration into the alert rule create and edit modals (T19)
- Add advanced infrastructure health conditions (LastReportTime to detect stale nodes, ConsecutiveFailures, ConsecutiveChanges, ClassChangeFrequency) with consecutive-metric evaluation functions, report caching and query batching, documented real-world scenarios, integration tests with 4 cases for matches and non-matches and test data factory functions (T19, S24)
- Add the feature documentation set for all 9 phases (19 files) with an index in `docs/implemented-features/README.md`, organized by phase (S1, S19)

### Changed
- Separate the email recipient (per channel) from the SMTP configuration (system-wide in Admin Settings), so email channel configs hold only the recipient list and `CreateChannelRequest` accepts partial configs (T19)
- Accept a `NotificationService` in `AlertingService` so triggered alerts create system notifications (T19)
- Compact `ROADMAP.md` from a single 1100+ line document into a roughly 300-line quick reference linking to the 19 detailed feature documents, each listing completed tasks, implementation details, API endpoints and key files (S1, S19)
- Use `docker buildx --load` for the RPM and DEB builders to avoid container-driver EOF issues on Docker Desktop (T24)
- Enhance the alerting documentation with the complete condition structure and evaluation logic, 11 condition types, 7 examples from simple to multi-condition rules, rule testing and manual evaluation endpoints, the database schema, best practices and common scenarios (T19, S24)

### Removed
- Remove the non-functional pre-configured system-email and system-webhook notification channels through a new migration (T19)

### Fixed
- Fix Rust compilation errors in `evaluate_condition` by handling the optional `AlertCondition` field and value (T19)
- Fix alert rule channel associations not being saved by generating an ID in `add_channel` for `alert_rule_channels` inserts (T19)
- Make alert rule conditions easy to add and remove with dedicated buttons, allow notification channels to be selected independently (unique IDs and `stopPropagation`), require condition fields with per-condition error messages, and change `condition_operator` from 'AND'/'OR' to 'all'/'any' to match the backend and stop 422 errors (T19)
- Standardize condition inputs on select boxes for type, field and operator in simple and advanced modes, with descriptive labels (e.g. "Node Status - Node connection state", "= (equals) - Exact match", "Last Report Time - Detect stale nodes"), value placeholder examples (failed, 24, 2024-01-22), channel type dropdown descriptions and an advanced mode help section explaining the config JSON with examples (T19)
- Improve notification channel creation with dynamic labels and hints per channel type ("SMTP URL" for Email, "Slack Webhook URL" for Slack), type-specific placeholder examples and user-friendly errors, and make the Email channel accept a recipient address instead of an SMTP URL (T19)

## [0.22.0] - 2026-01-15
<!-- Date corrected from 2025-01-15 to the v0.22.0 tag date; the old year predates the first commit (2025-12-16). -->

### Added
- Add node deletion with the `nodes:delete` RBAC permission, a Delete button with a confirmation dialog on the node detail page, and removal of pinned associations, certificate revocation and PuppetDB deactivation on delete (T29)

### Fixed
- Fix the parent group dropdown in the create dialog so it shows all available groups (T13)
- Fix classification inheritance for child groups without rules (T13)

## [0.21.1] - 2026-01-15
<!-- Date corrected from 2025-01-14 to the puppet-v0.21.1 tag date. -->

### Added
- Add a node bootstrap feature for adding new Puppet agents through a curl command, with a bootstrap script that detects RHEL-based and Debian-based systems (T27)

### Changed
- Rename `puppet_server_url` to `openvox_server_url` in the bootstrap configuration (T27)

### Fixed
- Include the scripts directory in Docker package builds (T24)

## [0.21.0] - 2026-01-15
<!-- Date corrected from 2025-01-13 to the v0.21.0 tag date. -->

### Fixed
- Include the documentation, puppet and tests directories in Docker package builds (T24)
- Make the `run-scheduled-reports` binary required in packages (T24)
- Align the Facts Explorer search input style with the Nodes page

## [0.20.0] - 2026-01-14
<!-- Date corrected from 2025-01-12 to the v0.20.0 tag date. -->

### Added
- Add a deployment cancel feature with process kill support to Code Deploy (T30)
- Add incremental Docker builds for faster package creation (T24)

## [0.9.1] - 2025-12-18
<!-- Consolidated release: the old roadmap lists releases 0.2.x to 0.9.x as shipped between 2025-12-16 and 2025-12-18 (commit b09df32 "v0.9.1") but the changelog never recorded them separately. Entries for T3 to T26 are reconstructed from the old ROADMAP.md and docs/implemented-features/; entries from the old root CHANGELOG.md Unreleased section are dated by git (2025-12-17/18). -->

### Added
- Add the RBAC foundation (T3)
- Add user management and JWT authentication (T5)
- Add RBAC with five built-in roles, scoped permissions and permission caching, and RBAC management tools and API (T6, T7)
- Add PuppetDB integration with full query support, a data caching layer and PuppetDB API endpoints (T8, T9, T10)
- Add Puppet CA certificate management with backend services, API endpoints and a management UI (T11, T12, T17)
- Add rule-based node classification with group hierarchy and 10 comparison operators (T13)
- Add Facter integration with custom fact templates and multi-format export in JSON, YAML and Shell (T14)
- Add a real-time dashboard with visualizations and node status and health indicators (T15)
- Add YAML-based application configuration with a validated settings UI, versioning and history, import and export, per-user dashboard preferences and support for PuppetDB, PostgreSQL and SQLite (T16)
- Add report generation (compliance, drift detection, custom) with scheduled execution (T18)
- Add alert rules with multiple notification channels, acknowledgment and silencing (T19)
- Add multi-tenancy with tenant isolation and API key management for programmatic access (T20)
- Add comprehensive audit logging (T21)
- Add Tailwind dark mode (`darkMode: 'class'`) and a ThemeToggle component in the sidebar (T22)
- Add database batch loading methods to eliminate N+1 query patterns in GroupRepository and the RBAC services (T22)
- Add selective permission cache invalidation using a role-to-users reverse lookup mapping (T22)
- Add frontend lazy loading with `React.lazy()` and `Suspense` for all page components (T22)
- Add native package building infrastructure: version auto-detection, Docker builds and binary tarballs in `scripts/build-packages.sh`, an RPM spec file for RHEL, CentOS, Fedora and Rocky, DEB packaging with libssl3 and libssl1.1 alternatives, a hardened systemd unit (SystemCallFilter, MemoryDenyWriteExecute and more), `/etc/default/openvox-webui` and `/etc/sysconfig/openvox-webui` environment files, GPG package signing and packaging documentation in `packaging/README.md` (T24)
- Add the `openvox-webui` Puppet module with 50+ parameters, a `config.yaml.epp` template, a `puppetdb_connection` custom fact with automatic SSL certificate detection, support for 8 OS distributions (RHEL, CentOS, Rocky, Alma, Fedora, Debian, Ubuntu), Hiera data defaults, example manifests and a module README (T25)
- Add the production documentation suite: `docs/INSTALLATION.md` (RPM, DEB and Puppet), `docs/CONFIGURATION.md`, `docs/UPGRADE.md` with version-specific migration notes and rollback procedures, `docs/BACKUP.md` with automated scripts and disaster recovery, troubleshooting sections and security best practices (T26)

### Changed
- Fix clippy lints across config, middleware, models and services
- Split API routing into public and protected routes so the auth middleware applies only to protected routes (T23)
- Scope groups, fact templates and users to the tenant in repository queries (T20)
- Apply consistent dark theme styles across layout, navigation, cards, inputs and alerting UI (T22)
- Optimize `GroupRepository.get_all()` from 1+2N queries to 3 queries with batch loading, and RBAC `get_all_roles()` and `get_user_roles()` from N+1 to 2 queries each (T22)
- Split the frontend bundle into vendor chunks (react, query, charts, ui) for better caching (T22)

### Fixed
- Stop the global auth middleware blocking `/api/v1/auth/*` endpoints (T23)
- Clear ESLint warnings in the Settings page (`no-console`)

### Security
- Add IP-based rate limiting middleware with stricter configurable limits for auth endpoints than for API endpoints (T23)
- Add a security headers middleware setting HSTS, CSP, X-Frame-Options, X-Content-Type-Options, X-XSS-Protection, Referrer-Policy and Permissions-Policy (T23)
- Add Cache-Control headers to API responses to prevent caching of sensitive data (T23)
- Set TLS 1.3 as the default minimum version, configurable through `server.tls.min_version` (T23)
- Support ALPN for HTTP/2 and HTTP/1.1 over TLS (T23)

## [0.1.0] - 2025-12-16
<!-- Date corrected from 2024-12-16 (before the first commit, 2025-12-16). No v0.1.0 tag exists. The old root CHANGELOG.md listed this release as "TBD" with the core items below, and puppet/CHANGELOG.md with the Puppet module items. -->

### Added
- Set up the initial project release (T1)
- Add the core Axum server implementation with basic API routing and logging and tracing infrastructure (T2)
- Add a JWT authentication system (T5)
- Add YAML configuration management (T2)
- Add a unit and integration test framework (T4)
- Add a Docker development environment (T1)
- Add package installation for RPM and DEB systems to the Puppet module, with systemd service management and configuration file templating (T25)
- Add PuppetDB connection support with SSL and Hiera integration for all parameters to the Puppet module (T25)
- Add initial admin account setup to the Puppet module (T25)
- Support RHEL 8/9, CentOS 8/9, Rocky 8/9, AlmaLinux 8/9, Fedora 38/39/40, Debian 11/12 and Ubuntu 22.04/24.04 in the Puppet module (T25)

[Unreleased]: https://github.com/openvoxproject/openvox-webui/compare/v0.48.0...HEAD
[0.48.0]: https://github.com/openvoxproject/openvox-webui/compare/v0.47.0...v0.48.0
[0.47.0]: https://github.com/openvoxproject/openvox-webui/compare/v0.46.0...v0.47.0
[0.46.0]: https://github.com/openvoxproject/openvox-webui/compare/v0.45.0...v0.46.0
[0.45.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.45.0
[0.44.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.44.0
[0.43.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.43.0
[0.42.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.42.0
[0.41.6]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.41.6
[0.41.5]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.41.5
[0.41.3]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.41.3
[0.41.2]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.41.2
[0.41.1]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.41.1
[0.41.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.41.0
[0.37.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.37.0
[0.36.1]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.36.1
[0.28.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.28.0
[0.22.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.22.0
[0.21.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.21.0
[0.20.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.20.0
[0.1.0]: https://github.com/openvoxproject/openvox-webui/releases/tag/v0.1.0
