CREATE TABLE session_parameters (
    session_id TEXT PRIMARY KEY NOT NULL REFERENCES sessions(session_id),
    model TEXT CHECK(model IN ('deterministic','compact')),
    reasoning TEXT CHECK(reasoning IN ('low','high')),
    CHECK(model IS NOT NULL OR reasoning IS NOT NULL)
) STRICT;

CREATE TRIGGER session_parameters_no_replace BEFORE INSERT ON session_parameters
WHEN EXISTS (SELECT 1 FROM session_creation_audit WHERE session_id=NEW.session_id)
    OR EXISTS (SELECT 1 FROM session_parameters WHERE rowid=NEW.rowid OR session_id=NEW.session_id)
BEGIN SELECT RAISE(ABORT, 'immutable session parameters'); END;

CREATE TRIGGER session_parameters_no_update BEFORE UPDATE ON session_parameters
BEGIN SELECT RAISE(ABORT, 'immutable session parameters'); END;

CREATE TRIGGER session_parameters_no_delete BEFORE DELETE ON session_parameters
BEGIN SELECT RAISE(ABORT, 'immutable session parameters'); END;

CREATE TABLE turn_parameters (
    command_id TEXT PRIMARY KEY NOT NULL REFERENCES commands(command_id),
    model TEXT NOT NULL CHECK(model IN ('deterministic','compact')),
    reasoning TEXT NOT NULL CHECK(reasoning IN ('low','high'))
) STRICT;

INSERT INTO turn_parameters(command_id,model,reasoning)
SELECT c.command_id,b.model,'low' FROM commands c JOIN bindings b
ON b.binding_id=c.binding_id AND b.session_id=c.session_id
WHERE c.operation='turn.start' AND b.namespace='mock-local';

CREATE TRIGGER turn_parameters_no_replace BEFORE INSERT ON turn_parameters
WHEN EXISTS (SELECT 1 FROM turn_parameters WHERE rowid=NEW.rowid OR command_id=NEW.command_id)
BEGIN SELECT RAISE(ABORT, 'immutable turn parameters'); END;

CREATE TRIGGER turn_parameters_no_update BEFORE UPDATE ON turn_parameters
BEGIN SELECT RAISE(ABORT, 'immutable turn parameters'); END;

CREATE TRIGGER turn_parameters_no_delete BEFORE DELETE ON turn_parameters
BEGIN SELECT RAISE(ABORT, 'immutable turn parameters'); END;
