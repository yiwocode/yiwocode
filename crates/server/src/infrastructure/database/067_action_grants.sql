CREATE TABLE optional_actions (
    request_id TEXT PRIMARY KEY NOT NULL REFERENCES coding_approvals(request_id),
    fingerprint BLOB NOT NULL CHECK(length(fingerprint)=32)
) STRICT;

CREATE TABLE action_grants (
    session_id TEXT NOT NULL,
    login_id BLOB NOT NULL,
    version INTEGER NOT NULL,
    prompt TEXT REFERENCES optional_actions(request_id),
    PRIMARY KEY(session_id,login_id,version),
    FOREIGN KEY(session_id,login_id,version) REFERENCES read_grants(session_id,login_id,version)
) STRICT;

CREATE TABLE action_attempts (
    command_id TEXT NOT NULL REFERENCES commands(command_id),
    ordinal INTEGER NOT NULL CHECK(ordinal>0),
    session_id TEXT NOT NULL,
    login_id BLOB NOT NULL,
    version INTEGER NOT NULL,
    fingerprint BLOB NOT NULL CHECK(length(fingerprint)=32),
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY(command_id,ordinal),
    FOREIGN KEY(session_id,login_id,version) REFERENCES action_grants(session_id,login_id,version)
) STRICT;

CREATE TRIGGER optional_actions_insert BEFORE INSERT ON optional_actions
WHEN EXISTS (SELECT 1 FROM optional_actions WHERE rowid=NEW.rowid OR (request_id=NEW.request_id))
BEGIN SELECT RAISE(ABORT,'immutable action consent'); END;

CREATE TRIGGER optional_actions_update BEFORE UPDATE ON optional_actions
BEGIN SELECT RAISE(ABORT,'immutable action consent'); END;

CREATE TRIGGER optional_actions_delete BEFORE DELETE ON optional_actions
BEGIN SELECT RAISE(ABORT,'immutable action consent'); END;

CREATE TRIGGER action_grants_insert BEFORE INSERT ON action_grants
WHEN EXISTS (SELECT 1 FROM action_grants WHERE rowid=NEW.rowid OR (session_id=NEW.session_id AND login_id=NEW.login_id AND version=NEW.version))
BEGIN SELECT RAISE(ABORT,'immutable action consent'); END;

CREATE TRIGGER action_grants_update BEFORE UPDATE ON action_grants
BEGIN SELECT RAISE(ABORT,'immutable action consent'); END;

CREATE TRIGGER action_grants_delete BEFORE DELETE ON action_grants
BEGIN SELECT RAISE(ABORT,'immutable action consent'); END;

CREATE TRIGGER action_attempts_insert BEFORE INSERT ON action_attempts
WHEN EXISTS (SELECT 1 FROM action_attempts WHERE rowid=NEW.rowid OR (command_id=NEW.command_id AND ordinal=NEW.ordinal))
BEGIN SELECT RAISE(ABORT,'immutable action consent'); END;

CREATE TRIGGER action_attempts_update BEFORE UPDATE ON action_attempts
BEGIN SELECT RAISE(ABORT,'immutable action consent'); END;

CREATE TRIGGER action_attempts_delete BEFORE DELETE ON action_attempts
BEGIN SELECT RAISE(ABORT,'immutable action consent'); END;
