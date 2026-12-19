DROP TRIGGER session_initial_binding;

CREATE TRIGGER session_initial_binding AFTER INSERT ON sessions
BEGIN
    INSERT INTO bindings(binding_id,session_id,profile_id,profile_revision,model,namespace,native_id)
    VALUES(lower(hex(randomblob(16))),NEW.session_id,NEW.profile_id,NEW.profile_revision,NEW.model,
        CASE NEW.profile_id WHEN 'mock' THEN 'mock-local' WHEN 'rpi-probe' THEN 'rpi-isolated' WHEN 'rpi-test' THEN 'rpi-offline' END,NEW.session_id);
END;
