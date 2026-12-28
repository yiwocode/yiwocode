CREATE TABLE optional_reads (
    request_id TEXT PRIMARY KEY NOT NULL REFERENCES coding_approvals(request_id),
    path TEXT NOT NULL CHECK(length(path) BETWEEN 1 AND 512)
) STRICT;

CREATE TABLE read_grants (
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    login_id BLOB NOT NULL CHECK(length(login_id)=16),
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    acl_revision INTEGER NOT NULL,
    version INTEGER NOT NULL CHECK(version BETWEEN 1 AND 9007199254740991),
    binding_id TEXT NOT NULL,
    project_revision INTEGER NOT NULL,
    policy_revision INTEGER NOT NULL,
    session_revision INTEGER NOT NULL,
    mode TEXT NOT NULL CHECK(mode IN ('ask','file','workspace')),
    prompt TEXT REFERENCES optional_reads(request_id),
    recorded_at INTEGER NOT NULL,
    CHECK((mode='file')=(prompt IS NOT NULL)),
    PRIMARY KEY(session_id,login_id,version)
) STRICT;

CREATE TABLE read_attempts (
    command_id TEXT NOT NULL REFERENCES commands(command_id),
    ordinal INTEGER NOT NULL CHECK(ordinal BETWEEN 1 AND 64),
    session_id TEXT NOT NULL,
    login_id BLOB NOT NULL,
    version INTEGER NOT NULL,
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY(command_id,ordinal),
    FOREIGN KEY(session_id,login_id,version) REFERENCES read_grants(session_id,login_id,version)
) STRICT;

CREATE TRIGGER read_grants_insert BEFORE INSERT ON read_grants
WHEN EXISTS (SELECT 1 FROM read_grants WHERE rowid=NEW.rowid)
 OR NEW.version != (SELECT coalesce(max(version),0)+1 FROM read_grants WHERE session_id=NEW.session_id AND login_id=NEW.login_id)
BEGIN SELECT RAISE(ABORT,'invalid grant version'); END;

CREATE TRIGGER read_grants_update BEFORE UPDATE ON read_grants
BEGIN SELECT RAISE(ABORT,'immutable read grant'); END;

CREATE TRIGGER read_grants_delete BEFORE DELETE ON read_grants
BEGIN SELECT RAISE(ABORT,'immutable read grant'); END;

CREATE TRIGGER read_attempts_insert BEFORE INSERT ON read_attempts
WHEN EXISTS (SELECT 1 FROM read_attempts WHERE rowid=NEW.rowid OR (command_id=NEW.command_id AND ordinal=NEW.ordinal))
BEGIN SELECT RAISE(ABORT,'immutable read attempt'); END;

CREATE TRIGGER read_attempts_update BEFORE UPDATE ON read_attempts
BEGIN SELECT RAISE(ABORT,'immutable read attempt'); END;

CREATE TRIGGER read_attempts_delete BEFORE DELETE ON read_attempts
BEGIN SELECT RAISE(ABORT,'immutable read attempt'); END;

CREATE TRIGGER optional_reads_insert BEFORE INSERT ON optional_reads
WHEN EXISTS (SELECT 1 FROM optional_reads WHERE rowid=NEW.rowid OR request_id=NEW.request_id)
BEGIN SELECT RAISE(ABORT,'immutable read request'); END;

CREATE TRIGGER optional_reads_update BEFORE UPDATE ON optional_reads
BEGIN SELECT RAISE(ABORT,'immutable read request'); END;

CREATE TRIGGER optional_reads_delete BEFORE DELETE ON optional_reads
BEGIN SELECT RAISE(ABORT,'immutable read request'); END;
