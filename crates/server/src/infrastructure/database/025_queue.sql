CREATE TABLE queue_entries (
    position INTEGER PRIMARY KEY,
    entry_id TEXT NOT NULL UNIQUE,
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    command_id TEXT NOT NULL UNIQUE REFERENCES outbox(command_id),
    FOREIGN KEY(session_id,command_id) REFERENCES commands(session_id,command_id)
) STRICT;

CREATE INDEX queue_by_session ON queue_entries(session_id,position);

CREATE TABLE queue_events (
    session_id TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq BETWEEN 1 AND 9007199254740991),
    command_id TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('queue.added','queue.updated','queue.cancelled','queue.claimed','queue.blocked','queue.dispatched')),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    PRIMARY KEY(session_id,seq),
    FOREIGN KEY(session_id,command_id) REFERENCES commands(session_id,command_id)
) STRICT;

CREATE TRIGGER queue_event_no_update BEFORE UPDATE ON queue_events
BEGIN SELECT RAISE(ABORT, 'immutable queue event'); END;

CREATE TRIGGER queue_event_no_delete BEFORE DELETE ON queue_events
BEGIN SELECT RAISE(ABORT, 'immutable queue event'); END;

CREATE TRIGGER queue_event_no_replace BEFORE INSERT ON queue_events
WHEN EXISTS (SELECT 1 FROM queue_events WHERE rowid=NEW.rowid OR (session_id=NEW.session_id AND seq=NEW.seq))
BEGIN SELECT RAISE(ABORT, 'immutable queue event'); END;

CREATE VIEW dispatch_candidates AS
SELECT c.session_id,c.command_id,c.login_id,b.namespace,b.profile_id,o.rowid AS arrival,q.position
FROM outbox o JOIN dispatch_grants g USING(command_id) JOIN commands c USING(command_id)
JOIN bindings b ON b.binding_id=c.binding_id AND b.session_id=c.session_id
LEFT JOIN native_leases n ON n.namespace=b.namespace AND n.native_id=b.native_id
LEFT JOIN queue_entries q ON q.command_id=c.command_id AND q.entry_id=c.turn_id AND q.session_id=c.session_id
WHERE o.state='queued' AND n.holder IS NULL
AND NOT EXISTS(SELECT 1 FROM dispatch_attempts a WHERE a.command_id=c.command_id)
AND ((c.operation='turn.start' AND EXISTS(SELECT 1 FROM turns t WHERE t.command_id=c.command_id
    AND t.session_id=c.session_id AND t.turn_id=c.turn_id AND t.state='accepted'))
OR (q.position IS NOT NULL AND c.operation IN ('queue.add','queue.update')
    AND NOT EXISTS(SELECT 1 FROM turns t WHERE t.session_id=c.session_id
        AND t.state NOT IN ('completed','interrupted','failed','closed'))
    AND NOT EXISTS(SELECT 1 FROM queue_entries prior JOIN outbox p USING(command_id)
        WHERE prior.session_id=c.session_id AND prior.position<q.position AND p.state IN ('queued','claimed'))));
