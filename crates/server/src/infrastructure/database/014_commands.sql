CREATE TABLE commands (
    command_id TEXT PRIMARY KEY NOT NULL CHECK(length(command_id)=32 AND command_id NOT GLOB '*[^0-9a-f]*'),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    request_id TEXT NOT NULL CHECK(length(request_id) BETWEEN 1 AND 128),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    device_bound INTEGER NOT NULL CHECK(device_bound IN (0,1)),
    client TEXT NOT NULL CHECK(client IN ('web','cli')),
    login_id BLOB NOT NULL CHECK(length(login_id)=16),
    binding_id TEXT NOT NULL REFERENCES bindings(binding_id),
    operation TEXT NOT NULL,
    digest BLOB NOT NULL CHECK(length(digest)=32),
    canonical BLOB NOT NULL,
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    turn_id TEXT NOT NULL CHECK(length(turn_id)=32 AND turn_id NOT GLOB '*[^0-9a-f]*'),
    recorded_at INTEGER NOT NULL,
    UNIQUE(server_id,user_id,session_id,request_id),
    UNIQUE(session_id,revision)
) STRICT;

CREATE TRIGGER command_no_update BEFORE UPDATE ON commands
BEGIN SELECT RAISE(ABORT, 'immutable command'); END;

CREATE TRIGGER command_no_delete BEFORE DELETE ON commands
BEGIN SELECT RAISE(ABORT, 'immutable command'); END;

CREATE TRIGGER command_no_replace BEFORE INSERT ON commands
WHEN EXISTS (SELECT 1 FROM commands WHERE rowid=NEW.rowid OR command_id=NEW.command_id
    OR (session_id=NEW.session_id AND (revision=NEW.revision OR
        (server_id=NEW.server_id AND user_id=NEW.user_id AND request_id=NEW.request_id))))
BEGIN SELECT RAISE(ABORT, 'immutable command'); END;
