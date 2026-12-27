DROP TRIGGER native_transfers_no_replace;

CREATE TRIGGER native_transfers_no_replace BEFORE INSERT ON native_transfers
WHEN EXISTS(SELECT 1 FROM native_transfers WHERE rowid=NEW.rowid OR attempt_id=NEW.attempt_id OR directory=NEW.directory)
    OR NOT EXISTS(SELECT 1 FROM handoff_outcomes o JOIN handoff_attempts a USING(attempt_id)
        JOIN active_bindings b ON b.binding_id=a.source_binding AND b.session_id=a.session_id
        WHERE o.attempt_id=NEW.attempt_id AND o.state='completed'
          AND ((b.namespace='rpi-native' AND a.target_profile='claude' AND a.target_revision=1 AND NEW.effort='default')
            OR (b.namespace='claude-native' AND a.target_profile='rpi' AND a.target_revision BETWEEN 1 AND 9007199254740991)))
BEGIN SELECT RAISE(ABORT, 'invalid native transfer'); END;
