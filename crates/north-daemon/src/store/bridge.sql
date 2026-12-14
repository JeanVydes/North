CREATE TABLE bridge_sessions (
    principal TEXT NOT NULL, scope TEXT NOT NULL, session TEXT NOT NULL,
    stream TEXT NOT NULL UNIQUE CHECK(length(stream) BETWEEN 1 AND 512),
    generation INTEGER NOT NULL CHECK(generation>=0),
    claimed INTEGER NOT NULL CHECK(claimed IN (0,1)),
    PRIMARY KEY(principal,scope,session),
    FOREIGN KEY(principal,scope,session) REFERENCES sessions
) STRICT, WITHOUT ROWID;
CREATE TABLE bridge_markers (
    principal TEXT NOT NULL, scope TEXT NOT NULL, session TEXT NOT NULL,
    invocation TEXT NOT NULL CHECK(length(invocation) BETWEEN 1 AND 512),
    raep_fingerprint BLOB NOT NULL CHECK(length(raep_fingerprint)=32),
    request TEXT NOT NULL CHECK(length(request)=64),
    fingerprint TEXT NOT NULL CHECK(length(fingerprint)=64),
    binding BLOB NOT NULL CHECK(length(binding)=32),
    generation INTEGER NOT NULL CHECK(generation>=0),
    holder TEXT NOT NULL CHECK(length(holder) BETWEEN 1 AND 512),
    token INTEGER NOT NULL CHECK(token>0),
    phase TEXT NOT NULL CHECK(phase IN ('fresh','sealed','consumed')),
    execution TEXT,
    CHECK((phase='consumed')=(execution IS NOT NULL)),
    PRIMARY KEY(principal,scope,session,invocation),
    FOREIGN KEY(principal,scope,session) REFERENCES bridge_sessions,
    FOREIGN KEY(principal,scope,execution) REFERENCES executions
) STRICT, WITHOUT ROWID;
