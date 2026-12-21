CREATE TABLE notifications (
    position INTEGER PRIMARY KEY,
    id TEXT NOT NULL UNIQUE CHECK(length(id)=32 AND id NOT GLOB '*[^0-9a-f]*'),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    kind TEXT NOT NULL CHECK(kind IN ('success','failure','input','approval','auth','service')),
    recorded_at INTEGER NOT NULL,
    seen INTEGER NOT NULL DEFAULT 0 CHECK(seen IN (0,1)),
    session_id TEXT,
    seq INTEGER,
    grant_revision INTEGER,
    CHECK((kind='auth' AND session_id IS NULL AND seq IS NULL AND grant_revision IS NULL)
       OR (kind<>'auth' AND session_id IS NOT NULL AND seq IS NOT NULL AND grant_revision IS NOT NULL)),
    FOREIGN KEY(session_id,seq) REFERENCES events(session_id,seq),
    UNIQUE(user_id,session_id,seq)
) STRICT;

CREATE INDEX notification_page ON notifications(user_id,position);

CREATE VIEW notification_access AS
SELECT v.session_id,v.target_id,v.acl_revision,'result' AS scope FROM current_session_views v
JOIN sessions s USING(session_id) WHERE s.profile_id='mock' OR s.profile_id GLOB 'mock-*'
UNION ALL
SELECT session_id,target_id,acl_revision,'result' FROM current_responders WHERE acl_revision=1
UNION ALL
SELECT session_id,target_id,acl_revision,'service' FROM current_responders WHERE acl_revision=1
UNION ALL
SELECT session_id,target_id,acl_revision,'input' FROM current_responders r
WHERE NOT EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=r.session_id)
UNION ALL
SELECT session_id,target_id,acl_revision,'approval' FROM current_responders r
WHERE approve=1 AND NOT EXISTS(SELECT 1 FROM archived_sessions a WHERE a.session_id=r.session_id);

CREATE VIEW visible_notifications AS
SELECT n.*,e.revision FROM notifications n LEFT JOIN events e USING(session_id,seq)
WHERE n.kind='auth' OR EXISTS(
    SELECT 1 FROM notification_access a WHERE a.session_id=n.session_id AND a.target_id=n.user_id
    AND a.acl_revision=n.grant_revision AND a.scope=CASE WHEN n.kind IN ('success','failure') THEN 'result' ELSE n.kind END
);

CREATE TRIGGER notify_event AFTER INSERT ON events
WHEN NEW.kind IN ('turn.completed','turn.interrupted','turn.failed','input.requested','approval.requested','dispatch.unknown')
BEGIN
    INSERT INTO notifications(id,user_id,kind,recorded_at,session_id,seq,grant_revision)
    SELECT lower(hex(randomblob(16))),target_id,
        CASE NEW.kind WHEN 'turn.completed' THEN 'success' WHEN 'input.requested' THEN 'input'
             WHEN 'approval.requested' THEN 'approval' WHEN 'dispatch.unknown' THEN 'service' ELSE 'failure' END,
        NEW.recorded_at,NEW.session_id,NEW.seq,acl_revision
    FROM notification_access WHERE session_id=NEW.session_id
    AND scope=CASE NEW.kind WHEN 'input.requested' THEN 'input' WHEN 'approval.requested' THEN 'approval'
             WHEN 'dispatch.unknown' THEN 'service' ELSE 'result' END;
END;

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
