CREATE TABLE sessions (
    principal TEXT NOT NULL, scope TEXT NOT NULL,
    session TEXT NOT NULL CHECK(session <> ''),
    request TEXT NOT NULL, fingerprint TEXT NOT NULL,
    closed INTEGER NOT NULL CHECK(closed IN (0, 1)),
    PRIMARY KEY(principal, scope, session),
    UNIQUE(principal, scope, request)
) STRICT, WITHOUT ROWID;

CREATE TABLE executions (
    principal TEXT NOT NULL, scope TEXT NOT NULL, execution TEXT NOT NULL,
    session TEXT, request TEXT NOT NULL, fingerprint TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK(revision >= 0),
    cursor INTEGER NOT NULL CHECK(cursor >= 0),
    state TEXT NOT NULL CHECK(state IN ('admitted','active','cancelling',
        'completed','failed','cancelled','indeterminate')),
    input_tokens BLOB CHECK(length(input_tokens)=8), output_tokens BLOB CHECK(length(output_tokens)=8),
    PRIMARY KEY(principal, scope, execution),
    FOREIGN KEY(principal, scope, session) REFERENCES sessions(principal, scope, session)
) STRICT, WITHOUT ROWID;

CREATE UNIQUE INDEX admission ON executions(principal, scope, ifnull(session,''), request);

CREATE INDEX pending ON executions(principal, scope, execution)
    WHERE state IN ('admitted','active','cancelling');

CREATE TABLE observations (
    principal TEXT NOT NULL, scope TEXT NOT NULL, execution TEXT NOT NULL,
    position INTEGER NOT NULL CHECK(position > 0),
    kind TEXT NOT NULL CHECK(kind IN ('started','text','completed','failed','cancelled','indeterminate')),
    body TEXT, CHECK((kind = 'text') = (body IS NOT NULL)),
    PRIMARY KEY(principal, scope, execution, position),
    FOREIGN KEY(principal, scope, execution) REFERENCES executions(principal, scope, execution)
) STRICT, WITHOUT ROWID;
