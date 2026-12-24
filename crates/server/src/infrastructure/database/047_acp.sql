ALTER TABLE coding_opens RENAME TO prior_opens;

CREATE TABLE coding_opens (
    session_id TEXT PRIMARY KEY NOT NULL CHECK(length(session_id)=32),
    owner_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    create_key BLOB NOT NULL CHECK(length(create_key)=32),
    workspace_id TEXT NOT NULL REFERENCES workspaces(workspace_id),
    profile_id TEXT NOT NULL CHECK(profile_id IN ('codex','codex-1','codex-2','rpi','claude','agy','acp')),
    profile_revision INTEGER NOT NULL CHECK(profile_revision>=1),
    model TEXT NOT NULL CHECK(length(model) BETWEEN 1 AND 128),
    effort TEXT NOT NULL CHECK(length(effort) BETWEEN 1 AND 32),
    acl_revision INTEGER NOT NULL CHECK(acl_revision>=1),
    attempted_at INTEGER NOT NULL,
    UNIQUE(owner_id,create_key)
) STRICT;

INSERT INTO coding_opens SELECT * FROM prior_opens;

DROP TABLE prior_opens;

CREATE TRIGGER coding_opens_no_replace BEFORE INSERT ON coding_opens
WHEN EXISTS(SELECT 1 FROM coding_opens WHERE rowid=NEW.rowid OR session_id=NEW.session_id OR (owner_id=NEW.owner_id AND create_key=NEW.create_key))
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_opens_no_update BEFORE UPDATE ON coding_opens
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_opens_no_delete BEFORE DELETE ON coding_opens
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE UNIQUE INDEX acp_threads ON bindings(native_id) WHERE namespace='acp-native';

DROP TRIGGER session_initial_binding;

CREATE TRIGGER session_initial_binding AFTER INSERT ON sessions
WHEN NEW.profile_id NOT IN ('rpi-history','codex','codex-1','codex-2','rpi','claude','agy','acp')
BEGIN
    INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
    VALUES(lower(hex(randomblob(16))),NEW.session_id,NEW.profile_id,NEW.profile_revision,NEW.model,
        CASE NEW.profile_id WHEN 'mock' THEN 'mock-local' WHEN 'rpi-probe' THEN 'rpi-isolated' WHEN 'rpi-test' THEN 'rpi-offline'
        ELSE (SELECT 'mock-local' FROM current_profiles p JOIN workspaces w USING(project_id)
              WHERE w.workspace_id=NEW.workspace_id AND p.profile_id=NEW.profile_id
              AND p.revision=NEW.profile_revision AND p.model=NEW.model AND p.executable='mock') END,NEW.session_id);
END;
