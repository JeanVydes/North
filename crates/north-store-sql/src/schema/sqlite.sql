CREATE TABLE sessions(
    principal BLOB NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope BLOB NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    session BLOB NOT NULL CHECK(octet_length(session) BETWEEN 1 AND 256),
    request BLOB NOT NULL CHECK(octet_length(request) BETWEEN 1 AND 256),
    fingerprint BLOB NOT NULL CHECK(octet_length(fingerprint) BETWEEN 1 AND 256),
    closed INTEGER NOT NULL CHECK(closed IN (0,1)),
    PRIMARY KEY(principal,scope,session),
    UNIQUE(principal,scope,request)
) STRICT, WITHOUT ROWID;
CREATE TABLE executions(
    principal BLOB NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope BLOB NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    execution BLOB NOT NULL CHECK(octet_length(execution) BETWEEN 1 AND 256),
    session BLOB CHECK(octet_length(session) BETWEEN 1 AND 256),
    receipt_scope BLOB NOT NULL CHECK(octet_length(receipt_scope) <= 256),
    request BLOB NOT NULL CHECK(octet_length(request) BETWEEN 1 AND 256),
    fingerprint BLOB NOT NULL CHECK(octet_length(fingerprint) BETWEEN 1 AND 256),
    revision INTEGER NOT NULL CHECK(revision >= 0),
    observation_cursor INTEGER NOT NULL CHECK(observation_cursor >= 0),
    state TEXT NOT NULL CHECK(state IN ('admitted','active','cancelling','completed','failed','cancelled','indeterminate')),
    usage_payload BLOB CHECK(octet_length(usage_payload) BETWEEN 1 AND 98304),
    result_contract BLOB CHECK(octet_length(result_contract) BETWEEN 1 AND 256),
    result_ttl INTEGER CHECK(result_ttl BETWEEN 1 AND 86400000),
    result_expiry BLOB CHECK(octet_length(result_expiry) = 8),
    CHECK((result_contract IS NULL) = (result_ttl IS NULL)),
    CHECK(result_expiry IS NULL OR result_contract IS NOT NULL),
    CHECK(result_expiry IS NULL OR state='completed'),
    CHECK((state = 'admitted') = (usage_payload IS NULL)),
    CHECK(receipt_scope = coalesce(session, x'')),
    PRIMARY KEY(principal,scope,execution),
    UNIQUE(principal,scope,receipt_scope,request),
    FOREIGN KEY(principal,scope,session) REFERENCES sessions(principal,scope,session)
) STRICT, WITHOUT ROWID;
CREATE TABLE retained_result_quota(
    singleton INTEGER NOT NULL PRIMARY KEY CHECK(singleton=1),
    observed_time BLOB CHECK(octet_length(observed_time) = 8)
) STRICT, WITHOUT ROWID;
INSERT INTO retained_result_quota(singleton) VALUES (1);
CREATE TABLE retained_results(
    slot INTEGER NOT NULL CHECK(slot BETWEEN 1 AND 128),
    principal BLOB NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope BLOB NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    execution BLOB NOT NULL CHECK(octet_length(execution) BETWEEN 1 AND 256),
    expires_at BLOB CHECK(octet_length(expires_at) = 8),
    body BLOB CHECK(octet_length(body) <= 16384),
    CHECK((expires_at IS NULL) = (body IS NULL)),
    PRIMARY KEY(slot),
    UNIQUE(principal,scope,execution),
    FOREIGN KEY(principal,scope,execution) REFERENCES executions(principal,scope,execution)
) STRICT, WITHOUT ROWID;
CREATE TABLE observations(
    principal BLOB NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope BLOB NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    execution BLOB NOT NULL CHECK(octet_length(execution) BETWEEN 1 AND 256),
    position INTEGER NOT NULL CHECK(position > 0),
    kind TEXT NOT NULL CHECK(kind IN ('started','inference','completed','failed','cancelled','indeterminate')),
    body BLOB CHECK(octet_length(body) BETWEEN 1 AND 98304),
    CHECK((kind = 'inference') = (body IS NOT NULL)),
    PRIMARY KEY(principal,scope,execution,position),
    FOREIGN KEY(principal,scope,execution) REFERENCES executions(principal,scope,execution)
) STRICT, WITHOUT ROWID;
CREATE INDEX session_pending ON executions(principal,scope,session,state);
CREATE INDEX owner_pending ON executions(principal,scope,state,execution);
