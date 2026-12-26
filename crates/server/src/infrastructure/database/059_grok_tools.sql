CREATE TABLE grok_tool_scopes (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES commands(command_id),
    scope TEXT NOT NULL CHECK(scope='workspace-v1')
) STRICT;

CREATE TRIGGER grok_tool_scopes_no_replace BEFORE INSERT ON grok_tool_scopes
WHEN EXISTS(SELECT 1 FROM grok_tool_scopes WHERE rowid=NEW.rowid OR command_id=NEW.command_id)
BEGIN SELECT RAISE(ABORT, 'immutable Grok tool scope'); END;

CREATE TRIGGER grok_tool_scopes_no_update BEFORE UPDATE ON grok_tool_scopes
BEGIN SELECT RAISE(ABORT, 'immutable Grok tool scope'); END;

CREATE TRIGGER grok_tool_scopes_no_delete BEFORE DELETE ON grok_tool_scopes
BEGIN SELECT RAISE(ABORT, 'immutable Grok tool scope'); END;
