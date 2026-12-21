CREATE TABLE history_holds (
    session_id TEXT NOT NULL REFERENCES sessions(session_id),
    turn_id TEXT NOT NULL CHECK(length(turn_id)=32),
    PRIMARY KEY(session_id,turn_id)
) STRICT;

CREATE VIEW ready_dispatch AS
SELECT d.* FROM available_dispatch d JOIN commands c USING(session_id,command_id)
WHERE NOT EXISTS(SELECT 1 FROM history_holds h WHERE h.session_id=c.session_id AND h.turn_id=c.turn_id);
