-- Version history for node groups: one immutable snapshot per change.
-- No foreign key on group_id on purpose: the history of a deleted group is kept.
CREATE TABLE IF NOT EXISTS group_versions (
    id TEXT PRIMARY KEY NOT NULL,
    organization_id TEXT NOT NULL,
    group_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    action TEXT NOT NULL,
    snapshot TEXT NOT NULL,
    changes TEXT NOT NULL DEFAULT '[]',
    user_id TEXT,
    username TEXT,
    restored_from INTEGER,
    created_at TEXT NOT NULL,
    UNIQUE (group_id, version)
);

CREATE INDEX IF NOT EXISTS idx_group_versions_group ON group_versions (group_id, version DESC);
