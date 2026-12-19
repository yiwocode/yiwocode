CREATE TABLE mfa_factors (
    user_id TEXT PRIMARY KEY NOT NULL REFERENCES users(user_id),
    sealed BLOB NOT NULL CHECK (length(sealed) = 60),
    last_step INTEGER NOT NULL CHECK (last_step >= 0)
) STRICT;

CREATE TABLE mfa_recovery (
    user_id TEXT NOT NULL REFERENCES mfa_factors(user_id),
    digest BLOB NOT NULL CHECK (length(digest) = 32),
    PRIMARY KEY (user_id, digest)
) STRICT;

CREATE TABLE mfa_challenges (
    challenge_id BLOB PRIMARY KEY NOT NULL CHECK (length(challenge_id) = 16),
    login_id BLOB NOT NULL CHECK (length(login_id) = 16),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    credential_version INTEGER NOT NULL CHECK (credential_version > 0),
    kind TEXT NOT NULL CHECK (kind IN ('login', 'enroll')),
    pending BLOB,
    attempts INTEGER NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 5),
    issued_at INTEGER NOT NULL CHECK (issued_at >= 0),
    expires_at INTEGER NOT NULL CHECK (expires_at > issued_at AND expires_at <= issued_at + 300),
    CHECK ((kind = 'login' AND pending IS NULL AND challenge_id = login_id)
        OR (kind = 'enroll' AND pending IS NOT NULL AND length(pending) = 60)),
    UNIQUE (user_id, kind, login_id)
) STRICT;
CREATE INDEX mfa_deadline ON mfa_challenges(expires_at);

CREATE TABLE mfa_audit (
    event_id BLOB PRIMARY KEY NOT NULL CHECK (length(event_id) = 16),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= 0),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web', 'cli')),
    action TEXT NOT NULL CHECK (action IN ('mfa.enroll','mfa.confirm','mfa.login','mfa.recovery')),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    outcome TEXT NOT NULL CHECK (outcome IN ('success','denied')),
    reason TEXT NOT NULL
) STRICT;
