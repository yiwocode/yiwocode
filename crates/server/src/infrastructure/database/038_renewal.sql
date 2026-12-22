CREATE TEMP TABLE saved_devices AS SELECT * FROM device_families;
CREATE TEMP TABLE saved_pairs AS SELECT * FROM device_tokens;
DROP TRIGGER notify_expired;
DROP TRIGGER notify_revoked;
DELETE FROM device_tokens;
DROP TABLE device_families;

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
    expires_at INTEGER NOT NULL CHECK (expires_at > created_at AND (expires_at <= created_at + 2592000 OR expires_at = 253402300799)),
    revoked_at INTEGER CHECK (revoked_at >= 0)
) STRICT;

CREATE INDEX family_expiry ON device_families(expires_at);
CREATE INDEX family_owner ON device_families(user_id, device_id);
CREATE INDEX family_listing ON device_families(user_id, login_id) WHERE revoked_at IS NULL;
INSERT INTO device_families SELECT * FROM saved_devices;
INSERT INTO device_tokens SELECT * FROM saved_pairs;
DROP TABLE saved_pairs;
DROP TABLE saved_devices;

CREATE TRIGGER notify_revoked AFTER UPDATE OF revoked_at ON device_families
WHEN OLD.revoked_at IS NULL AND NEW.revoked_at IS NOT NULL
BEGIN
    INSERT INTO notifications(id,user_id,kind,recorded_at)
    VALUES(lower(hex(randomblob(16))),NEW.user_id,'auth',NEW.revoked_at);
END;

CREATE TRIGGER notify_expired AFTER DELETE ON device_families
WHEN OLD.revoked_at IS NULL
BEGIN
    INSERT INTO notifications(id,user_id,kind,recorded_at)
    VALUES(lower(hex(randomblob(16))),OLD.user_id,'auth',OLD.expires_at);
END;
