CREATE TABLE items (
    session_id TEXT NOT NULL,
    item_id TEXT NOT NULL CHECK(length(item_id) BETWEEN 1 AND 128),
    turn_id TEXT NOT NULL,
    command_id TEXT NOT NULL,
    position INTEGER NOT NULL CHECK(position BETWEEN 1 AND 9007199254740991),
    role TEXT NOT NULL CHECK(role IN ('user','assistant')),
    body TEXT NOT NULL CHECK(length(CAST(body AS BLOB))<=65536),
    complete INTEGER NOT NULL CHECK(complete IN (0,1)),
    PRIMARY KEY(session_id,item_id),
    UNIQUE(session_id,position),
    FOREIGN KEY(session_id,turn_id) REFERENCES turns(session_id,turn_id),
    FOREIGN KEY(session_id,command_id) REFERENCES commands(session_id,command_id)
) STRICT;

CREATE INDEX items_projection ON items(session_id,complete,position);
