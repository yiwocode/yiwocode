CREATE INDEX family_listing ON device_families(user_id, login_id) WHERE revoked_at IS NULL;

CREATE TABLE device_management_audit (
    event_id BLOB PRIMARY KEY NOT NULL CHECK (length(event_id) = 16),
    recorded_at INTEGER NOT NULL CHECK (recorded_at >= 0),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    device_id BLOB NOT NULL CHECK (length(device_id) = 16),
    client TEXT NOT NULL CHECK (client IN ('web','cli')),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    action TEXT NOT NULL CHECK (action IN ('device.list','device.revoke')),
    owner_id TEXT,
    login_id BLOB CHECK (length(login_id) = 16),
    outcome TEXT NOT NULL CHECK (outcome IN ('success','denied')),
    reason TEXT NOT NULL CHECK (reason IN ('listed','revoked','denied'))
) STRICT;
