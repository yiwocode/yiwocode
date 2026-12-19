CREATE TABLE password_policy (
    user_id TEXT PRIMARY KEY NOT NULL REFERENCES users(user_id),
    temporary_until INTEGER CHECK (temporary_until >= 0),
    consumed_at INTEGER CHECK (consumed_at IS NULL OR (consumed_at >= 0 AND temporary_until IS NOT NULL AND consumed_at < temporary_until)),
    disabled INTEGER NOT NULL DEFAULT 0 CHECK (disabled IN (0, 1)),
    enroll_required INTEGER NOT NULL DEFAULT 0 CHECK (enroll_required IN (0, 1))
) STRICT;
INSERT INTO password_policy(user_id) SELECT user_id FROM users;

CREATE TABLE password_attempts (
    attempt_id BLOB PRIMARY KEY NOT NULL CHECK (length(attempt_id) = 16),
    source_key BLOB NOT NULL CHECK (length(source_key) = 32),
    account_key BLOB NOT NULL CHECK (length(account_key) = 32),
    reserved_at INTEGER NOT NULL CHECK (reserved_at >= 0)
) STRICT;
CREATE INDEX attempt_source ON password_attempts(source_key, reserved_at);
CREATE INDEX attempt_account ON password_attempts(account_key, reserved_at);
CREATE INDEX attempt_time ON password_attempts(reserved_at);

CREATE TABLE password_audit (
    event_id BLOB PRIMARY KEY NOT NULL CHECK (length(event_id) = 16),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= 0),
    server_id TEXT NOT NULL,
    user_id TEXT,
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web', 'cli')),
    action TEXT NOT NULL CHECK (action = 'password.login'),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    outcome TEXT NOT NULL CHECK (outcome IN ('authenticated', 'restricted', 'denied')),
    reason TEXT NOT NULL
) STRICT;
