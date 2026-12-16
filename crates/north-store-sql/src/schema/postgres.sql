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
    result_contract BYTEA CHECK(octet_length(result_contract) BETWEEN 1 AND 256),
    result_ttl BIGINT CHECK(result_ttl BETWEEN 1 AND 86400000),
    result_expiry BYTEA CHECK(octet_length(result_expiry) = 8),
    CHECK((result_contract IS NULL) = (result_ttl IS NULL)),
    CHECK(result_expiry IS NULL OR result_contract IS NOT NULL),
    CHECK(result_expiry IS NULL OR state='completed'),
    CHECK((state = 'admitted') = (usage_payload IS NULL)),
    CHECK(receipt_scope = coalesce(session, decode('', 'hex'))),
    PRIMARY KEY(principal,scope,execution),
    UNIQUE(principal,scope,receipt_scope,request),
    FOREIGN KEY(principal,scope,session) REFERENCES sessions(principal,scope,session)
);
CREATE TABLE retained_result_quota(
    singleton SMALLINT NOT NULL PRIMARY KEY CHECK(singleton=1),
    observed_time BYTEA CHECK(octet_length(observed_time) = 8)
);
INSERT INTO retained_result_quota(singleton) VALUES (1);
CREATE TABLE retained_results(
    slot BIGINT NOT NULL CHECK(slot BETWEEN 1 AND 128),
    principal BYTEA NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope BYTEA NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    execution BYTEA NOT NULL CHECK(octet_length(execution) BETWEEN 1 AND 256),
    expires_at BYTEA CHECK(octet_length(expires_at) = 8),
    body BYTEA CHECK(octet_length(body) <= 16384),
    CHECK((expires_at IS NULL) = (body IS NULL)),
    PRIMARY KEY(slot),
    UNIQUE(principal,scope,execution),
    FOREIGN KEY(principal,scope,execution) REFERENCES executions(principal,scope,execution)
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
