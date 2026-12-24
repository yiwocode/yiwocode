CREATE INDEX completed_turns_by_session ON events(session_id,seq) WHERE kind='turn.completed';
