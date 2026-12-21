CREATE TABLE retention_batches (
    digest TEXT PRIMARY KEY NOT NULL CHECK(length(digest)=64),
    cutoff INTEGER NOT NULL,
    days INTEGER NOT NULL CHECK(days BETWEEN 1 AND 36500),
    deltas INTEGER NOT NULL,
    objects INTEGER NOT NULL,
    bytes INTEGER NOT NULL,
    recorded_at INTEGER NOT NULL,
    CHECK(deltas+objects BETWEEN 1 AND 32)
) STRICT;

CREATE TABLE attachment_links (
    attachment_id TEXT NOT NULL REFERENCES attachments(attachment_id),
    command_id TEXT NOT NULL REFERENCES commands(command_id),
    PRIMARY KEY(attachment_id,command_id)
) STRICT;

CREATE TRIGGER link_same_session BEFORE INSERT ON attachment_links
WHEN NOT EXISTS(SELECT 1 FROM attachments a JOIN commands c USING(session_id,server_id)
    WHERE a.attachment_id=NEW.attachment_id AND c.command_id=NEW.command_id)
BEGIN SELECT RAISE(ABORT,'invalid attachment link'); END;

CREATE TABLE attachment_tombstones (
    attachment_id TEXT PRIMARY KEY NOT NULL,
    session_id TEXT NOT NULL,
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    upload_key BLOB NOT NULL CHECK(length(upload_key)=32),
    UNIQUE(session_id,server_id,user_id,upload_key)
) STRICT;

CREATE TRIGGER remember_attachment AFTER DELETE ON attachments
BEGIN
    INSERT INTO attachment_tombstones VALUES(OLD.attachment_id,OLD.session_id,OLD.server_id,OLD.user_id,OLD.upload_key);
END;

CREATE TRIGGER prevent_revival BEFORE INSERT ON attachments
WHEN EXISTS(SELECT 1 FROM attachment_tombstones WHERE attachment_id=NEW.attachment_id
    OR (session_id=NEW.session_id AND server_id=NEW.server_id AND user_id=NEW.user_id AND upload_key=NEW.upload_key))
BEGIN SELECT RAISE(ABORT,'attachment removed'); END;

CREATE TRIGGER tombstone_no_delete BEFORE DELETE ON attachment_tombstones
BEGIN SELECT RAISE(ABORT,'immutable tombstone'); END;

CREATE TRIGGER tombstone_no_update BEFORE UPDATE ON attachment_tombstones
BEGIN SELECT RAISE(ABORT,'immutable tombstone'); END;

CREATE TABLE compact_items (
    session_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    item_id TEXT NOT NULL,
    digest BLOB NOT NULL CHECK(length(digest)=32),
    PRIMARY KEY(session_id,seq),
    FOREIGN KEY(session_id,seq) REFERENCES events(session_id,seq),
    FOREIGN KEY(session_id,item_id) REFERENCES items(session_id,item_id)
) STRICT;

CREATE INDEX compact_by_item ON compact_items(session_id,item_id);

CREATE VIEW compact_candidates AS
SELECT e.session_id,e.seq,i.item_id,i.body,e.command_id,
       max(e.recorded_at,start.recorded_at,finish.recorded_at) AS recorded_at,
       length(CAST(e.payload AS BLOB))-2 AS bytes
FROM events e JOIN items i USING(session_id,item_id,turn_id,command_id)
JOIN turns t USING(session_id,turn_id,command_id)
JOIN events start ON start.session_id=e.session_id AND start.seq=i.position
JOIN events finish ON finish.session_id=e.session_id AND finish.seq=i.position+2
WHERE e.kind='message.delta' AND e.seq=i.position+1 AND i.complete=1
    AND t.state IN ('completed','interrupted','failed','closed')
    AND start.kind='message.started' AND json_extract(start.payload,'$.role')=i.role
    AND finish.kind='message.completed' AND finish.item_id=i.item_id AND start.item_id=i.item_id
    AND start.command_id=i.command_id AND finish.command_id=i.command_id
    AND start.turn_id=i.turn_id AND finish.turn_id=i.turn_id
    AND e.payload=json_object('revision',e.revision,'text',i.body) AND length(CAST(e.payload AS BLOB))>=256
    AND NOT EXISTS(SELECT 1 FROM events x WHERE x.session_id=i.session_id AND x.item_id=i.item_id
        AND x.kind='message.delta' AND x.seq<>e.seq);

CREATE INDEX event_item_deltas ON events(session_id,item_id,seq) WHERE kind='message.delta';

DROP TRIGGER event_no_update;

CREATE TRIGGER event_no_update BEFORE UPDATE ON events
WHEN NOT (NEW.payload='{}' AND OLD.kind='message.delta' AND NEW.kind=OLD.kind
    AND NEW.session_id=OLD.session_id AND NEW.seq=OLD.seq AND NEW.item_id IS OLD.item_id
    AND NEW.command_id=OLD.command_id AND NEW.turn_id=OLD.turn_id
    AND NEW.recorded_at=OLD.recorded_at AND NEW.revision=OLD.revision
    AND EXISTS(SELECT 1 FROM compact_items c JOIN compact_candidates d USING(session_id,seq,item_id)
        WHERE c.session_id=OLD.session_id AND c.seq=OLD.seq))
BEGIN SELECT RAISE(ABORT,'immutable event'); END;

CREATE TRIGGER freeze_snapshot BEFORE UPDATE ON items
WHEN EXISTS(SELECT 1 FROM compact_items c WHERE c.session_id=OLD.session_id AND c.item_id=OLD.item_id)
BEGIN SELECT RAISE(ABORT,'frozen projection'); END;

CREATE VIEW retained_events AS
SELECT e.session_id,e.seq,e.command_id,e.turn_id,e.item_id,e.recorded_at,e.kind,e.revision,
    CASE WHEN c.seq IS NULL THEN e.payload ELSE json_object('revision',e.revision,'text',i.body) END AS payload
FROM events e LEFT JOIN compact_items c USING(session_id,seq,item_id)
LEFT JOIN items i ON c.session_id=i.session_id AND c.item_id=i.item_id;

CREATE TRIGGER compact_no_delete BEFORE DELETE ON compact_items
BEGIN SELECT RAISE(ABORT,'immutable snapshot'); END;

CREATE TRIGGER compact_no_update BEFORE UPDATE ON compact_items
BEGIN SELECT RAISE(ABORT,'immutable snapshot'); END;

CREATE TRIGGER compact_verified BEFORE INSERT ON compact_items
WHEN NOT EXISTS(SELECT 1 FROM compact_candidates c
    WHERE c.session_id=NEW.session_id AND c.seq=NEW.seq AND c.item_id=NEW.item_id)
BEGIN SELECT RAISE(ABORT,'unverified snapshot'); END;

CREATE TRIGGER tombstone_no_replace BEFORE INSERT ON attachment_tombstones
WHEN EXISTS(SELECT 1 FROM attachment_tombstones WHERE rowid=NEW.rowid OR attachment_id=NEW.attachment_id
    OR (session_id=NEW.session_id AND server_id=NEW.server_id AND user_id=NEW.user_id AND upload_key=NEW.upload_key))
BEGIN SELECT RAISE(ABORT,'immutable tombstone'); END;

CREATE TRIGGER snapshot_no_replace BEFORE INSERT ON items
WHEN EXISTS(SELECT 1 FROM items i JOIN compact_items c USING(session_id,item_id)
    WHERE i.rowid=NEW.rowid OR (i.session_id=NEW.session_id AND (i.item_id=NEW.item_id OR i.position=NEW.position)))
BEGIN SELECT RAISE(ABORT,'frozen projection'); END;
