CREATE TABLE coding_inputs (
    request_id TEXT PRIMARY KEY NOT NULL REFERENCES interaction_requests(request_id),
    detail TEXT NOT NULL CHECK(length(detail) BETWEEN 1 AND 16384),
    question_count INTEGER NOT NULL CHECK(question_count BETWEEN 1 AND 8),
    expires_at INTEGER NOT NULL
) STRICT;

CREATE TRIGGER coding_inputs_no_replace BEFORE INSERT ON coding_inputs
WHEN EXISTS(SELECT 1 FROM coding_inputs WHERE rowid=NEW.rowid OR request_id=NEW.request_id)
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_inputs_no_update BEFORE UPDATE ON coding_inputs
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

CREATE TRIGGER coding_inputs_no_delete BEFORE DELETE ON coding_inputs
BEGIN SELECT RAISE(ABORT, 'immutable coding record'); END;

DROP VIEW live_requests;

CREATE VIEW live_requests AS
SELECT r.*,t.turn_id,t.session_id,b.binding_id FROM interaction_requests r
JOIN turns t USING(command_id) JOIN outbox o USING(command_id)
JOIN commands c USING(command_id) JOIN active_bindings b ON b.binding_id=c.binding_id AND b.session_id=t.session_id
JOIN dispatch_attempts a USING(command_id,generation) JOIN dispatch_claims d USING(command_id,generation)
JOIN native_leases n ON n.binding_id=b.binding_id AND n.namespace=b.namespace AND n.native_id=b.native_id
    AND n.generation=r.generation AND n.holder=d.holder
WHERE o.state='attempting' AND t.state IN ('waiting_approval','waiting_input')
    AND ((b.namespace='mock-local' AND b.native_id=CASE b.since_revision WHEN 1 THEN t.session_id ELSE b.binding_id END)
    OR (b.namespace='codex-native' AND r.kind='approval' AND EXISTS(SELECT 1 FROM coding_approvals a WHERE a.request_id=r.request_id))
    OR (b.namespace='codex-native' AND r.kind='input' AND t.state='waiting_input'
        AND EXISTS(SELECT 1 FROM coding_inputs i WHERE i.request_id=r.request_id))) AND r.state='pending';
