CREATE TABLE recent_auth (
    digest BLOB PRIMARY KEY NOT NULL CHECK (length(digest) = 32),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    credential_version INTEGER NOT NULL CHECK (credential_version > 0),
    login_id BLOB NOT NULL CHECK (length(login_id) = 16),
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web', 'cli')),
    purpose TEXT NOT NULL CHECK (purpose IN ('password', 'mfaEnroll')),
    issued_at INTEGER NOT NULL CHECK (issued_at >= 0),
    expires_at INTEGER NOT NULL CHECK (expires_at > issued_at AND expires_at <= issued_at + 300)
) STRICT;
CREATE INDEX proof_user ON recent_auth(user_id);
CREATE INDEX proof_expiry ON recent_auth(expires_at);

CREATE TABLE step_up_audit (
    event_id BLOB PRIMARY KEY NOT NULL CHECK (length(event_id) = 16),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= 0),
    server_id TEXT NOT NULL,
    user_id TEXT,
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web', 'cli')),
    action TEXT NOT NULL CHECK (action IN ('password.reauth', 'mfaEnroll.reauth', 'password.change')),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    outcome TEXT NOT NULL CHECK (outcome IN ('success', 'denied')),
    reason TEXT NOT NULL
) STRICT;
