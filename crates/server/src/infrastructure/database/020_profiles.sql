CREATE TABLE profile_versions (
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    profile_id TEXT NOT NULL CHECK(length(profile_id) BETWEEN 6 AND 29 AND substr(profile_id,1,5)='mock-' AND substr(profile_id,6) NOT GLOB '*[^a-z0-9]*'),
    revision INTEGER NOT NULL CHECK(revision BETWEEN 1 AND 9007199254740991),
    executable TEXT NOT NULL CHECK(executable='mock'),
    model TEXT NOT NULL CHECK(model IN ('deterministic','compact')),
    environment TEXT NOT NULL CHECK(environment IN ('standard','alternate')),
    PRIMARY KEY(project_id,profile_id,revision)
) STRICT;

CREATE TABLE profile_edits (
    project_id TEXT NOT NULL,
    profile_id TEXT NOT NULL,
    edit_revision INTEGER NOT NULL CHECK(edit_revision BETWEEN 1 AND 9007199254740991),
    revision INTEGER NOT NULL,
    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 128),
    event_id BLOB NOT NULL UNIQUE CHECK(length(event_id)=16),
    request_id BLOB NOT NULL UNIQUE CHECK(length(request_id)=16),
    action TEXT NOT NULL CHECK(action='profile.save'),
    outcome TEXT NOT NULL CHECK(outcome='success'),
    reason TEXT NOT NULL CHECK(reason IN ('create','launch','metadata')),
    request_key BLOB NOT NULL CHECK(length(request_key)=32),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    recorded_at INTEGER NOT NULL,
    PRIMARY KEY(project_id,profile_id,edit_revision),
    UNIQUE(project_id,user_id,request_key),
    FOREIGN KEY(project_id,profile_id,revision) REFERENCES profile_versions(project_id,profile_id,revision)
) STRICT;

CREATE TRIGGER profile_versions_no_replace BEFORE INSERT ON profile_versions
WHEN EXISTS (SELECT 1 FROM profile_versions WHERE rowid=NEW.rowid OR
    (project_id=NEW.project_id AND profile_id=NEW.profile_id AND revision=NEW.revision))
BEGIN SELECT RAISE(ABORT, 'immutable launch settings'); END;

CREATE TRIGGER profile_versions_no_update BEFORE UPDATE ON profile_versions
BEGIN SELECT RAISE(ABORT, 'immutable launch settings'); END;

CREATE TRIGGER profile_versions_no_delete BEFORE DELETE ON profile_versions
BEGIN SELECT RAISE(ABORT, 'immutable launch settings'); END;

CREATE TRIGGER profile_edits_no_replace BEFORE INSERT ON profile_edits
WHEN EXISTS (SELECT 1 FROM profile_edits WHERE rowid=NEW.rowid OR event_id=NEW.event_id OR request_id=NEW.request_id OR
    (project_id=NEW.project_id AND user_id=NEW.user_id AND request_key=NEW.request_key) OR
    (project_id=NEW.project_id AND profile_id=NEW.profile_id AND edit_revision=NEW.edit_revision))
BEGIN SELECT RAISE(ABORT, 'immutable profile audit'); END;

CREATE TRIGGER profile_edits_no_update BEFORE UPDATE ON profile_edits
BEGIN SELECT RAISE(ABORT, 'immutable profile audit'); END;

CREATE TRIGGER profile_edits_no_delete BEFORE DELETE ON profile_edits
BEGIN SELECT RAISE(ABORT, 'immutable profile audit'); END;

CREATE VIEW current_profiles AS
SELECT v.project_id,v.profile_id,v.revision,v.executable,v.model,v.environment,e.edit_revision,e.name
FROM profile_versions v JOIN profile_edits e USING(project_id,profile_id,revision)
WHERE e.edit_revision=(SELECT max(x.edit_revision) FROM profile_edits x
    WHERE x.project_id=v.project_id AND x.profile_id=v.profile_id);

DROP TRIGGER session_initial_binding;

CREATE TRIGGER session_initial_binding AFTER INSERT ON sessions
BEGIN
    INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
    VALUES(lower(hex(randomblob(16))),NEW.session_id,NEW.profile_id,NEW.profile_revision,NEW.model,
        CASE NEW.profile_id WHEN 'mock' THEN 'mock-local' WHEN 'rpi-probe' THEN 'rpi-isolated' WHEN 'rpi-test' THEN 'rpi-offline'
        ELSE (SELECT 'mock-local' FROM current_profiles p JOIN workspaces w USING(project_id)
              WHERE w.workspace_id=NEW.workspace_id AND p.profile_id=NEW.profile_id
              AND p.revision=NEW.profile_revision AND p.model=NEW.model AND p.executable='mock') END,NEW.session_id);
END;
