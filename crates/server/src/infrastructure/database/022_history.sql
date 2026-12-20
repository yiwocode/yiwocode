CREATE TABLE history_imports (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES bindings(session_id),
    project_id TEXT NOT NULL REFERENCES projects(project_id),
    selector TEXT NOT NULL CHECK(length(selector)=64 AND selector NOT GLOB '*[^0-9a-f]*'),
    source_digest BLOB NOT NULL CHECK(length(source_digest)=32),
    item_count INTEGER NOT NULL CHECK(item_count BETWEEN 1 AND 20),
    event_id BLOB NOT NULL UNIQUE CHECK(length(event_id)=16),
    request_id BLOB NOT NULL UNIQUE CHECK(length(request_id)=16),
    request_key BLOB NOT NULL CHECK(length(request_key)=32),
    server_id TEXT NOT NULL,
    user_id TEXT NOT NULL REFERENCES users(user_id),
    device_id BLOB NOT NULL CHECK(length(device_id)=16),
    recorded_at INTEGER NOT NULL,
    action TEXT NOT NULL CHECK(action='history.import'),
    outcome TEXT NOT NULL CHECK(outcome='success'),
    UNIQUE(project_id,selector)
) STRICT;

CREATE TRIGGER history_import_no_replace BEFORE INSERT ON history_imports
WHEN EXISTS (SELECT 1 FROM history_imports WHERE rowid=NEW.rowid OR session_id=NEW.session_id
    OR event_id=NEW.event_id OR request_id=NEW.request_id
    OR (project_id=NEW.project_id AND selector=NEW.selector))
    OR NOT EXISTS (SELECT 1 FROM sessions s JOIN workspaces w USING(workspace_id)
        WHERE s.session_id=NEW.session_id AND s.owner_id=NEW.user_id AND w.project_id=NEW.project_id
        AND s.profile_id='rpi-history')
BEGIN SELECT RAISE(ABORT, 'invalid history association'); END;

CREATE TRIGGER history_import_no_update BEFORE UPDATE ON history_imports
BEGIN SELECT RAISE(ABORT, 'immutable history association'); END;

CREATE TRIGGER history_import_no_delete BEFORE DELETE ON history_imports
BEGIN SELECT RAISE(ABORT, 'immutable history association'); END;

CREATE TABLE history_items (
    session_id TEXT NOT NULL REFERENCES history_imports(session_id),
    position INTEGER NOT NULL CHECK(position BETWEEN 0 AND 19),
    item_id TEXT NOT NULL UNIQUE CHECK(length(item_id)=32 AND item_id NOT GLOB '*[^0-9a-f]*'),
    turn_id TEXT NOT NULL CHECK(length(turn_id)=32 AND turn_id NOT GLOB '*[^0-9a-f]*'),
    native_key BLOB NOT NULL CHECK(length(native_key)=32),
    role TEXT NOT NULL CHECK(role IN ('user','assistant')),
    body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) BETWEEN 1 AND 65536),
    PRIMARY KEY(session_id,position),
    UNIQUE(session_id,native_key)
) STRICT;

CREATE TRIGGER history_item_no_replace BEFORE INSERT ON history_items
WHEN EXISTS (SELECT 1 FROM history_items WHERE rowid=NEW.rowid OR item_id=NEW.item_id
    OR (session_id=NEW.session_id AND (position=NEW.position OR native_key=NEW.native_key)))
    OR NEW.position >= (SELECT item_count FROM history_imports WHERE session_id=NEW.session_id)
BEGIN SELECT RAISE(ABORT, 'invalid history item'); END;

CREATE TRIGGER history_item_no_update BEFORE UPDATE ON history_items
BEGIN SELECT RAISE(ABORT, 'immutable history item'); END;

CREATE TRIGGER history_item_no_delete BEFORE DELETE ON history_items
BEGIN SELECT RAISE(ABORT, 'immutable history item'); END;

DROP TRIGGER session_initial_binding;

CREATE TRIGGER session_initial_binding AFTER INSERT ON sessions
WHEN NEW.profile_id<>'rpi-history'
BEGIN
    INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
    VALUES(lower(hex(randomblob(16))),NEW.session_id,NEW.profile_id,NEW.profile_revision,NEW.model,
        CASE NEW.profile_id WHEN 'mock' THEN 'mock-local' WHEN 'rpi-probe' THEN 'rpi-isolated' WHEN 'rpi-test' THEN 'rpi-offline'
        ELSE (SELECT 'mock-local' FROM current_profiles p JOIN workspaces w USING(project_id)
              WHERE w.workspace_id=NEW.workspace_id AND p.profile_id=NEW.profile_id
              AND p.revision=NEW.profile_revision AND p.model=NEW.model AND p.executable='mock') END,NEW.session_id);
END;
