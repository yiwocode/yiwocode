CREATE TABLE device_families (
    login_id BLOB PRIMARY KEY NOT NULL CHECK (length(login_id) = 16),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    credential_version INTEGER NOT NULL CHECK (credential_version > 0),
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web', 'cli')),
    has_factor INTEGER NOT NULL CHECK (has_factor IN (0, 1)),
    admin INTEGER NOT NULL CHECK (admin IN (0, 1)),
    created_at INTEGER NOT NULL CHECK (created_at >= 0),
    expires_at INTEGER NOT NULL CHECK (expires_at > created_at AND expires_at <= created_at + 2592000),
    revoked_at INTEGER CHECK (revoked_at >= 0)
) STRICT;
CREATE INDEX family_expiry ON device_families(expires_at);
CREATE INDEX family_owner ON device_families(user_id, device_id);

CREATE TABLE device_tokens (
    refresh_digest BLOB PRIMARY KEY NOT NULL CHECK (length(refresh_digest) = 32),
    access_digest BLOB UNIQUE NOT NULL CHECK (length(access_digest) = 32),
    login_id BLOB NOT NULL REFERENCES device_families(login_id) ON DELETE CASCADE,
    issued_at INTEGER NOT NULL CHECK (issued_at >= 0),
    access_until INTEGER NOT NULL CHECK (access_until > issued_at AND access_until <= issued_at + 900),
    consumed_at INTEGER CHECK (consumed_at >= issued_at)
) STRICT;
CREATE INDEX token_family ON device_tokens(login_id);
CREATE UNIQUE INDEX one_current_pair ON device_tokens(login_id) WHERE consumed_at IS NULL;

CREATE TABLE device_audit (
    event_id BLOB PRIMARY KEY NOT NULL CHECK (length(event_id) = 16),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= 0),
    server_id TEXT NOT NULL,
    user_id TEXT,
    login_id BLOB CHECK (length(login_id) = 16),
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web','cli')),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    action TEXT NOT NULL CHECK (action IN ('device.issue','device.refresh')),
    outcome TEXT NOT NULL CHECK (outcome IN ('success','denied')),
    reason TEXT NOT NULL
) STRICT;
