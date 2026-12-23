CREATE TABLE native_profile_edits (
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    slot INTEGER NOT NULL CHECK(slot IN (1,2)),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    adapter TEXT NOT NULL CHECK(adapter='codex'),
    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 128),
    model TEXT NOT NULL CHECK(length(model) BETWEEN 1 AND 128),
    effort TEXT NOT NULL CHECK(length(effort) BETWEEN 1 AND 32),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    server_id TEXT NOT NULL,
    request_key BLOB NOT NULL CHECK(length(request_key)=32),
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY(project_id,slot,revision),
    UNIQUE(project_id,user_id,request_key)
) STRICT;

CREATE TRIGGER native_profile_no_replace BEFORE INSERT ON native_profile_edits
WHEN EXISTS (SELECT 1 FROM native_profile_edits WHERE rowid=NEW.rowid OR
    (project_id=NEW.project_id AND slot=NEW.slot AND revision=NEW.revision) OR
    (project_id=NEW.project_id AND user_id=NEW.user_id AND request_key=NEW.request_key))
BEGIN SELECT RAISE(ABORT, 'immutable native profile'); END;

CREATE TRIGGER native_profile_no_update BEFORE UPDATE ON native_profile_edits
BEGIN SELECT RAISE(ABORT, 'immutable native profile'); END;

CREATE TRIGGER native_profile_no_delete BEFORE DELETE ON native_profile_edits
BEGIN SELECT RAISE(ABORT, 'immutable native profile'); END;
