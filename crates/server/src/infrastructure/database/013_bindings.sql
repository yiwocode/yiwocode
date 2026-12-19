CREATE TABLE bindings (
    binding_id TEXT PRIMARY KEY NOT NULL CHECK(length(binding_id)=32 AND binding_id NOT GLOB '*[^0-9a-f]*'),
    session_id TEXT NOT NULL UNIQUE REFERENCES sessions(session_id),
    profile_id TEXT NOT NULL,
    profile_revision INTEGER NOT NULL CHECK(profile_revision>0),
    model TEXT NOT NULL,
    namespace TEXT NOT NULL CHECK(length(namespace) BETWEEN 1 AND 128),
    native_id TEXT NOT NULL CHECK(length(native_id) BETWEEN 1 AND 128),
    UNIQUE(namespace,native_id,binding_id)
) STRICT;

CREATE TRIGGER binding_matches_session BEFORE INSERT ON bindings
WHEN NOT EXISTS (SELECT 1 FROM sessions WHERE session_id=NEW.session_id
    AND profile_id=NEW.profile_id AND profile_revision=NEW.profile_revision AND model=NEW.model)
BEGIN SELECT RAISE(ABORT, 'invalid binding'); END;

CREATE TRIGGER binding_no_replace BEFORE INSERT ON bindings
WHEN EXISTS (SELECT 1 FROM bindings WHERE rowid=NEW.rowid OR binding_id=NEW.binding_id OR session_id=NEW.session_id)
BEGIN SELECT RAISE(ABORT, 'immutable binding'); END;

CREATE TRIGGER binding_no_update BEFORE UPDATE ON bindings
BEGIN SELECT RAISE(ABORT, 'immutable binding'); END;

CREATE TRIGGER binding_no_delete BEFORE DELETE ON bindings
BEGIN SELECT RAISE(ABORT, 'immutable binding'); END;

CREATE TRIGGER session_fixed_binding BEFORE UPDATE OF session_id,profile_id,profile_revision,model ON sessions
BEGIN SELECT RAISE(ABORT, 'immutable binding'); END;

CREATE TRIGGER session_initial_binding AFTER INSERT ON sessions
BEGIN
    INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
    VALUES(lower(hex(randomblob(16))),NEW.session_id,NEW.profile_id,NEW.profile_revision,NEW.model,
        CASE NEW.profile_id WHEN 'mock' THEN 'mock-local' WHEN 'rpi-test' THEN 'rpi-offline' END,NEW.session_id);
END;

INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
SELECT lower(hex(randomblob(16))),session_id,profile_id,profile_revision,model,
    CASE profile_id WHEN 'mock' THEN 'mock-local' WHEN 'rpi-test' THEN 'rpi-offline' END,session_id FROM sessions;

CREATE TABLE native_leases (
    namespace TEXT NOT NULL,
    native_id TEXT NOT NULL,
    binding_id TEXT,
    generation INTEGER NOT NULL CHECK(generation>0),
    holder BLOB CHECK(length(holder)=16),
    position INTEGER NOT NULL DEFAULT 0 CHECK(position>=0),
    CHECK((holder IS NULL)=(binding_id IS NULL)),
    PRIMARY KEY(namespace,native_id),
    FOREIGN KEY(namespace,native_id,binding_id) REFERENCES bindings(namespace,native_id,binding_id)
) STRICT;
