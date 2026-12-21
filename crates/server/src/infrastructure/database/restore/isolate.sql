-- Every restored session is closed. Preserve the original decision records
-- and audit only operation IDs and outcomes, never a login or message body.
CREATE TABLE restore_sessions(
    session_id TEXT PRIMARY KEY REFERENCES sessions(session_id),
    acl_revision INTEGER NOT NULL CHECK(acl_revision BETWEEN 1 AND 9007199254740991),
    control_revision INTEGER NOT NULL CHECK(control_revision BETWEEN 1 AND 9007199254740991),
    isolated INTEGER NOT NULL CHECK(isolated=1)
) STRICT;
INSERT INTO restore_sessions
SELECT s.session_id,max(coalesce(v.revision,1),coalesce(l.acl,0))+1,max(s.revision,coalesce(l.revision,0))+1,1
FROM sessions s LEFT JOIN session_access_versions v USING(session_id)
LEFT JOIN latest l USING(session_id);
UPDATE sessions SET revision=(SELECT control_revision FROM restore_sessions r WHERE r.session_id=sessions.session_id);
UPDATE users SET credential_version=credential_version+1;
UPDATE device_families SET revoked_at=unixepoch() WHERE revoked_at IS NULL;
DELETE FROM handoff_holds;
DELETE FROM mfa_factors;
UPDATE interaction_requests SET state='cancelled' WHERE state IN ('pending','accepted');
UPDATE interaction_requests SET state='unknown' WHERE state='attempting';
UPDATE outbox SET state=CASE
    WHEN (SELECT decision FROM restore_decisions d WHERE d.command_id=outbox.command_id)
        ='revoked' THEN 'cancelled'
    WHEN (SELECT decision FROM restore_decisions d WHERE d.command_id=outbox.command_id)
        ='history' THEN (SELECT CASE final_state WHEN 'closed' THEN 'unknown' ELSE final_state END
            FROM restore_decisions d WHERE d.command_id=outbox.command_id)
    WHEN (SELECT decision FROM restore_decisions d WHERE d.command_id=outbox.command_id)
        ='blocked' THEN 'blocked'
    ELSE 'unknown' END
WHERE state IN ('queued','claimed','attempting','dispatched','blocked');
UPDATE turns SET state='unknown'
WHERE state IN ('accepted','running','cancelling','waiting_approval','waiting_input');

CREATE TRIGGER restore_no_edit BEFORE UPDATE ON queue_entries
BEGIN SELECT RAISE(ABORT,'restored entry unavailable'); END;
CREATE TRIGGER restore_no_retry BEFORE UPDATE ON outbox
BEGIN SELECT RAISE(ABORT,'restore requires authority review'); END;
CREATE TRIGGER restore_no_add BEFORE INSERT ON outbox
BEGIN SELECT RAISE(ABORT,'restore requires authority review'); END;
CREATE TRIGGER restore_no_decision BEFORE UPDATE ON interaction_requests
BEGIN SELECT RAISE(ABORT,'restored interaction unavailable'); END;
