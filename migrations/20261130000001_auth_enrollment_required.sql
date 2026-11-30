-- An administrator's "require enrollment" request. While a row exists, every
-- sign-in of the user (local, SAML, OIDC) yields an enrollment-only session
-- until a factor of `kind` is enrolled. Additive: one new table, no change to
-- existing ones. Rollback: DROP TABLE auth_enrollment_required.
CREATE TABLE IF NOT EXISTS auth_enrollment_required (
    user_id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,               -- 'totp' | 'webauthn'
    requested_by TEXT,                -- administrator user id
    created_at TEXT NOT NULL,
    FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
);
