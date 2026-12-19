CREATE TABLE users (
    user_id TEXT PRIMARY KEY NOT NULL,
    normalized_name TEXT NOT NULL UNIQUE,
    role TEXT NOT NULL CHECK (role IN ('Admin', 'Member', 'Viewer')),
    password_hash TEXT NOT NULL CHECK (password_hash GLOB '$argon2id$*'),
    credential_version INTEGER NOT NULL CHECK (credential_version > 0)
) STRICT;
CREATE TABLE bootstrap_audit (
    event_id TEXT PRIMARY KEY NOT NULL,
    recorded_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
    server_id TEXT NOT NULL,
    action TEXT NOT NULL CHECK (action = 'admin.init'),
    resource_type TEXT NOT NULL CHECK (resource_type = 'server'),
    request_id TEXT NOT NULL,
    result TEXT NOT NULL,
    reason TEXT NOT NULL,
    created_user_id TEXT REFERENCES users(user_id),
    CHECK ((result = 'created' AND reason = 'first_admin' AND created_user_id IS NOT NULL)
        OR (result = 'denied' AND reason = 'already_initialized' AND created_user_id IS NULL))
) STRICT;
CREATE UNIQUE INDEX one_bootstrap ON bootstrap_audit(result) WHERE result = 'created';
