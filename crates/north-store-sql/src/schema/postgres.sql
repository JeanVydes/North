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
    agent_policy BYTEA CHECK(octet_length(agent_policy) BETWEEN 1 AND 8192),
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
