CREATE TABLE dispatch_grants (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES outbox(command_id),
    acl_revision INTEGER NOT NULL CHECK(acl_revision>=1)
) STRICT;

CREATE TABLE dispatch_claims (
    command_id TEXT NOT NULL REFERENCES dispatch_grants(command_id),
    generation INTEGER NOT NULL CHECK(generation>0),
    holder BLOB NOT NULL UNIQUE CHECK(length(holder)=16),
    claimed_at INTEGER NOT NULL,
    PRIMARY KEY(command_id,generation)
) STRICT;

CREATE TABLE dispatch_attempts (
    command_id TEXT PRIMARY KEY NOT NULL,
    generation INTEGER NOT NULL,
    attempt_id TEXT NOT NULL UNIQUE CHECK(length(attempt_id)=32),
    attempted_at INTEGER NOT NULL,
    FOREIGN KEY(command_id,generation) REFERENCES dispatch_claims(command_id,generation)
) STRICT;

CREATE TABLE dispatch_audit (
    command_id TEXT NOT NULL REFERENCES dispatch_grants(command_id),
    seq INTEGER NOT NULL,
    state TEXT NOT NULL,
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY(command_id,seq)
) STRICT;

CREATE TRIGGER dispatch_grant_on_accept AFTER INSERT ON outbox
BEGIN
    INSERT INTO dispatch_grants(command_id,acl_revision)
    SELECT NEW.command_id,coalesce((SELECT max(a.acl_revision) FROM membership_audit a
        WHERE a.project_id=w.project_id AND a.target_id=c.user_id),1)
    FROM commands c JOIN sessions s USING(session_id) JOIN workspaces w USING(workspace_id)
    WHERE c.command_id=NEW.command_id;
END;

CREATE TRIGGER dispatch_grants_no_update BEFORE UPDATE ON dispatch_grants
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_grants_no_delete BEFORE DELETE ON dispatch_grants
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_grants_no_replace BEFORE INSERT ON dispatch_grants
WHEN EXISTS (SELECT 1 FROM dispatch_grants WHERE rowid=NEW.rowid OR command_id=NEW.command_id)
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_claims_no_update BEFORE UPDATE ON dispatch_claims
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_claims_no_delete BEFORE DELETE ON dispatch_claims
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_claims_no_replace BEFORE INSERT ON dispatch_claims
WHEN EXISTS (SELECT 1 FROM dispatch_claims WHERE rowid=NEW.rowid OR command_id=NEW.command_id AND generation=NEW.generation OR holder=NEW.holder)
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_attempts_no_update BEFORE UPDATE ON dispatch_attempts
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_attempts_no_delete BEFORE DELETE ON dispatch_attempts
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_attempts_no_replace BEFORE INSERT ON dispatch_attempts
WHEN EXISTS (SELECT 1 FROM dispatch_attempts WHERE rowid=NEW.rowid OR command_id=NEW.command_id OR attempt_id=NEW.attempt_id)
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_audit_no_update BEFORE UPDATE ON dispatch_audit
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_audit_no_delete BEFORE DELETE ON dispatch_audit
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;

CREATE TRIGGER dispatch_audit_no_replace BEFORE INSERT ON dispatch_audit
WHEN EXISTS (SELECT 1 FROM dispatch_audit WHERE rowid=NEW.rowid OR command_id=NEW.command_id AND seq=NEW.seq)
BEGIN SELECT RAISE(ABORT, 'immutable dispatch record'); END;
