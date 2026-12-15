CREATE TABLE north_write_owner(
    singleton SMALLINT PRIMARY KEY CHECK(singleton = 1),
    epoch BIGINT NOT NULL CHECK(epoch >= 0),
    held BOOLEAN NOT NULL CHECK(held IN (FALSE, TRUE))
);
INSERT INTO north_write_owner (singleton,epoch,held) VALUES (1,0,FALSE);
CREATE TABLE sessions(
    principal BYTEA NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope BYTEA NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    session BYTEA NOT NULL CHECK(octet_length(session) BETWEEN 1 AND 256),
    request BYTEA NOT NULL CHECK(octet_length(request) BETWEEN 1 AND 256),
    fingerprint BYTEA NOT NULL CHECK(octet_length(fingerprint) BETWEEN 1 AND 256),
    closed BOOLEAN NOT NULL,
    PRIMARY KEY(principal,scope,session),
    UNIQUE(principal,scope,request)
);
CREATE TABLE executions(
    principal BYTEA NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope BYTEA NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    execution BYTEA NOT NULL CHECK(octet_length(execution) BETWEEN 1 AND 256),
    session BYTEA CHECK(octet_length(session) BETWEEN 1 AND 256),
    receipt_scope BYTEA NOT NULL CHECK(octet_length(receipt_scope) <= 256),
    request BYTEA NOT NULL CHECK(octet_length(request) BETWEEN 1 AND 256),
    fingerprint BYTEA NOT NULL CHECK(octet_length(fingerprint) BETWEEN 1 AND 256),
    revision BIGINT NOT NULL CHECK(revision >= 0),
    observation_cursor BIGINT NOT NULL CHECK(observation_cursor >= 0),
    state TEXT NOT NULL CHECK(state IN ('admitted','active','cancelling','completed','failed','cancelled','indeterminate')),
    usage_payload BYTEA CHECK(octet_length(usage_payload) BETWEEN 1 AND 98304),
    CHECK((state = 'admitted') = (usage_payload IS NULL)),
    CHECK(receipt_scope = coalesce(session, decode('', 'hex'))),
    PRIMARY KEY(principal,scope,execution),
    UNIQUE(principal,scope,receipt_scope,request),
    FOREIGN KEY(principal,scope,session) REFERENCES sessions(principal,scope,session)
);
CREATE TABLE observations(
    principal BYTEA NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope BYTEA NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    execution BYTEA NOT NULL CHECK(octet_length(execution) BETWEEN 1 AND 256),
    position BIGINT NOT NULL CHECK(position > 0),
    kind TEXT NOT NULL CHECK(kind IN ('started','inference','completed','failed','cancelled','indeterminate')),
    body BYTEA CHECK(octet_length(body) BETWEEN 1 AND 98304),
    CHECK((kind = 'inference') = (body IS NOT NULL)),
    PRIMARY KEY(principal,scope,execution,position),
    FOREIGN KEY(principal,scope,execution) REFERENCES executions(principal,scope,execution)
);
CREATE INDEX session_pending ON executions(principal,scope,session,state);
CREATE INDEX owner_pending ON executions(principal,scope,state,execution);
CREATE TABLE raep_sessions(
    resource BYTEA NOT NULL CHECK(octet_length(resource) = 32),
    revision BIGINT NOT NULL CHECK(revision >= 0),
    chunks BIGINT NOT NULL CHECK(chunks BETWEEN 1 AND 1024),
    retire_after BIGINT CHECK(retire_after >= 0),
    PRIMARY KEY(resource)
);
CREATE TABLE raep_segments(
    resource BYTEA NOT NULL CHECK(octet_length(resource) = 32),
    record_id BYTEA NOT NULL CHECK(octet_length(record_id) = 32),
    segment BIGINT NOT NULL CHECK(segment BETWEEN 0 AND 127),
    payload BYTEA NOT NULL CHECK(octet_length(payload) BETWEEN 1 AND 65536),
    PRIMARY KEY(resource,record_id,segment),
    FOREIGN KEY(resource) REFERENCES raep_sessions(resource)
);
CREATE TABLE raep_keys(
    operation_key BYTEA NOT NULL CHECK(octet_length(operation_key) = 32),
    resource BYTEA NOT NULL CHECK(octet_length(resource) = 32),
    PRIMARY KEY(operation_key),
    FOREIGN KEY(resource) REFERENCES raep_sessions(resource)
);
CREATE TABLE raep_capacity(
    singleton INTEGER NOT NULL PRIMARY KEY CHECK(singleton = 1),
    generation BIGINT NOT NULL CHECK(generation >= 0),
    occupied BIGINT NOT NULL CHECK(occupied BETWEEN 0 AND 64),
    retained BIGINT NOT NULL CHECK(retained BETWEEN 0 AND occupied),
    durable BIGINT NOT NULL CHECK(durable IN (0,1))
);
INSERT INTO raep_capacity (singleton,generation,occupied,retained,durable) VALUES (1,0,0,0,0);
