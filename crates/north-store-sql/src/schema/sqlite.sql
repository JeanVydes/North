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
    CHECK((state = 'admitted') = (usage_payload IS NULL)),
    CHECK(receipt_scope = coalesce(session, x'')),
    PRIMARY KEY(principal,scope,execution),
    UNIQUE(principal,scope,receipt_scope,request),
    FOREIGN KEY(principal,scope,session) REFERENCES sessions(principal,scope,session)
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
CREATE TABLE raep_sessions(
    resource BLOB NOT NULL CHECK(octet_length(resource) = 32),
    revision INTEGER NOT NULL CHECK(revision >= 0),
    chunks INTEGER NOT NULL CHECK(chunks BETWEEN 1 AND 1024),
    retire_after INTEGER CHECK(retire_after >= 0),
    PRIMARY KEY(resource)
) STRICT, WITHOUT ROWID;
CREATE TABLE raep_segments(
    resource BLOB NOT NULL CHECK(octet_length(resource) = 32),
    record_id BLOB NOT NULL CHECK(octet_length(record_id) = 32),
    segment INTEGER NOT NULL CHECK(segment BETWEEN 0 AND 127),
    payload BLOB NOT NULL CHECK(octet_length(payload) BETWEEN 1 AND 65536),
    PRIMARY KEY(resource,record_id,segment),
    FOREIGN KEY(resource) REFERENCES raep_sessions(resource)
) STRICT, WITHOUT ROWID;
CREATE TABLE raep_keys(
    operation_key BLOB NOT NULL CHECK(octet_length(operation_key) = 32),
    resource BLOB NOT NULL CHECK(octet_length(resource) = 32),
    PRIMARY KEY(operation_key),
    FOREIGN KEY(resource) REFERENCES raep_sessions(resource)
) STRICT, WITHOUT ROWID;
CREATE TABLE raep_capacity(
    singleton INTEGER NOT NULL PRIMARY KEY CHECK(singleton = 1),
    generation INTEGER NOT NULL CHECK(generation >= 0),
    occupied INTEGER NOT NULL CHECK(occupied BETWEEN 0 AND 64),
    retained INTEGER NOT NULL CHECK(retained BETWEEN 0 AND occupied),
    durable INTEGER NOT NULL CHECK(durable IN (0,1))
) STRICT, WITHOUT ROWID;
INSERT INTO raep_capacity (singleton,generation,occupied,retained,durable) VALUES (1,0,0,0,0);
