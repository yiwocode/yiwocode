CREATE UNIQUE INDEX command_session_identity ON commands(session_id,command_id);

CREATE TABLE turns (
    turn_id TEXT PRIMARY KEY NOT NULL CHECK(length(turn_id)=32 AND turn_id NOT GLOB '*[^0-9a-f]*'),
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    command_id TEXT NOT NULL UNIQUE,
    state TEXT NOT NULL CHECK(state IN ('accepted','running','cancelling','waiting_approval','waiting_input',
        'completed','interrupted','failed','unknown','closed')),
    UNIQUE(session_id,turn_id),
    FOREIGN KEY(session_id,command_id) REFERENCES commands(session_id,command_id)
) STRICT;

CREATE UNIQUE INDEX one_active_turn ON turns(session_id)
WHERE state NOT IN ('completed','interrupted','failed','closed');

CREATE TABLE events (
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    seq INTEGER NOT NULL CHECK(seq BETWEEN 1 AND 9007199254740991),
    command_id TEXT NOT NULL,
    turn_id TEXT NOT NULL,
    item_id TEXT,
    recorded_at INTEGER NOT NULL,
    kind TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    payload TEXT NOT NULL CHECK(json_valid(payload) AND json_type(payload)='object'),
    PRIMARY KEY(session_id,seq),
    FOREIGN KEY(session_id,turn_id) REFERENCES turns(session_id,turn_id),
    FOREIGN KEY(session_id,command_id) REFERENCES commands(session_id,command_id)
) STRICT;

CREATE TRIGGER event_no_update BEFORE UPDATE ON events
BEGIN SELECT RAISE(ABORT, 'immutable event'); END;

CREATE TRIGGER event_no_delete BEFORE DELETE ON events
BEGIN SELECT RAISE(ABORT, 'immutable event'); END;

CREATE TRIGGER event_no_replace BEFORE INSERT ON events
WHEN EXISTS (SELECT 1 FROM events WHERE rowid=NEW.rowid OR (session_id=NEW.session_id AND seq=NEW.seq))
BEGIN SELECT RAISE(ABORT, 'immutable event'); END;

CREATE TABLE outbox (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES commands(command_id),
    state TEXT NOT NULL CHECK(state IN ('queued','claimed','attempting','dispatched','blocked','completed',
        'failed','cancelled','unknown','closed'))
) STRICT;

CREATE INDEX outbox_by_state ON outbox(state,command_id);
