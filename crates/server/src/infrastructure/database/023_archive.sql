CREATE TABLE session_transitions (
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 2 AND 9007199254740991),
    action TEXT NOT NULL CHECK(action IN ('archive','reopen','resume')),
    generation INTEGER CHECK(generation>0),
    request_key BLOB NOT NULL CHECK(length(request_key)=32),
    request_id BLOB NOT NULL UNIQUE CHECK(length(request_id)=16),
    event_id BLOB NOT NULL UNIQUE CHECK(length(event_id)=16),
    outcome TEXT NOT NULL CHECK(outcome='success'),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    recorded_at INTEGER NOT NULL,
    CHECK((action='resume')=(generation IS NOT NULL)),
    PRIMARY KEY(session_id,revision),
    UNIQUE(session_id,user_id,request_key)
) STRICT;

CREATE TRIGGER transition_no_replace BEFORE INSERT ON session_transitions
WHEN EXISTS (SELECT 1 FROM session_transitions WHERE rowid=NEW.rowid OR request_id=NEW.request_id
    OR event_id=NEW.event_id OR (session_id=NEW.session_id AND (revision=NEW.revision
    OR (user_id=NEW.user_id AND request_key=NEW.request_key))))
BEGIN SELECT RAISE(ABORT, 'immutable session transition'); END;

CREATE TRIGGER transition_no_update BEFORE UPDATE ON session_transitions
BEGIN SELECT RAISE(ABORT, 'immutable session transition'); END;

CREATE TRIGGER transition_no_delete BEFORE DELETE ON session_transitions
BEGIN SELECT RAISE(ABORT, 'immutable session transition'); END;

CREATE VIEW archived_sessions AS
SELECT t.session_id FROM session_transitions t
WHERE t.action='archive' AND t.revision=(SELECT max(x.revision) FROM session_transitions x WHERE x.session_id=t.session_id);
