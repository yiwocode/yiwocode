CREATE TABLE attachments (
    attachment_id TEXT PRIMARY KEY NOT NULL CHECK(length(attachment_id)=32 AND attachment_id NOT GLOB '*[^0-9a-f]*'),
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    upload_key BLOB NOT NULL CHECK(length(upload_key)=32),
    recorded_at INTEGER NOT NULL,
    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 200),
    media_type TEXT NOT NULL CHECK(media_type IN ('text/plain','application/octet-stream','image/png')),
    size INTEGER NOT NULL CHECK(size BETWEEN 0 AND 262144),
    sha256 BLOB NOT NULL CHECK(length(sha256)=32),
    content BLOB NOT NULL CHECK(length(content)=size),
    UNIQUE(session_id,server_id,user_id,upload_key)
) STRICT;

CREATE TRIGGER attachment_immutable BEFORE UPDATE ON attachments
BEGIN SELECT RAISE(ABORT, 'immutable attachment'); END;
