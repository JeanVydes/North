CREATE TABLE north_write_owner(
    singleton SMALLINT PRIMARY KEY CHECK(singleton = 1),
    epoch BIGINT NOT NULL CHECK(epoch >= 0),
    held BOOLEAN NOT NULL CHECK(held IN (FALSE, TRUE))
) ENGINE=InnoDB ROW_FORMAT=DYNAMIC;
INSERT INTO north_write_owner (singleton,epoch,held) VALUES (1,0,FALSE);
CREATE TABLE sessions(
    principal VARBINARY(256) NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope VARBINARY(256) NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    session VARBINARY(256) NOT NULL CHECK(octet_length(session) BETWEEN 1 AND 256),
    request VARBINARY(256) NOT NULL CHECK(octet_length(request) BETWEEN 1 AND 256),
    fingerprint VARBINARY(256) NOT NULL CHECK(octet_length(fingerprint) BETWEEN 1 AND 256),
    closed BOOLEAN NOT NULL CHECK(closed IN (0,1)),
    PRIMARY KEY(principal,scope,session),
    UNIQUE(principal,scope,request)
) ENGINE=InnoDB ROW_FORMAT=DYNAMIC;
CREATE TABLE executions(
    principal VARBINARY(256) NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope VARBINARY(256) NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    execution VARBINARY(256) NOT NULL CHECK(octet_length(execution) BETWEEN 1 AND 256),
    session VARBINARY(256) CHECK(octet_length(session) BETWEEN 1 AND 256),
    receipt_scope VARBINARY(256) NOT NULL CHECK(octet_length(receipt_scope) <= 256),
    request VARBINARY(256) NOT NULL CHECK(octet_length(request) BETWEEN 1 AND 256),
    fingerprint VARBINARY(256) NOT NULL CHECK(octet_length(fingerprint) BETWEEN 1 AND 256),
    revision BIGINT NOT NULL CHECK(revision >= 0),
    observation_cursor BIGINT NOT NULL CHECK(observation_cursor >= 0),
    state VARCHAR(16) CHARACTER SET ascii COLLATE ascii_bin NOT NULL CHECK(state IN ('admitted','active','cancelling','completed','failed','cancelled','indeterminate')),
    usage_payload MEDIUMBLOB CHECK(octet_length(usage_payload) BETWEEN 1 AND 98304),
    CHECK((state = 'admitted') = (usage_payload IS NULL)),
    CHECK(receipt_scope = coalesce(session, x'')),
    PRIMARY KEY(principal,scope,execution),
    UNIQUE(principal,scope,receipt_scope,request),
    FOREIGN KEY(principal,scope,session) REFERENCES sessions(principal,scope,session)
) ENGINE=InnoDB ROW_FORMAT=DYNAMIC;
CREATE TABLE observations(
    principal VARBINARY(256) NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope VARBINARY(256) NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    execution VARBINARY(256) NOT NULL CHECK(octet_length(execution) BETWEEN 1 AND 256),
    position BIGINT NOT NULL CHECK(position > 0),
    kind VARCHAR(16) CHARACTER SET ascii COLLATE ascii_bin NOT NULL CHECK(kind IN ('started','inference','completed','failed','cancelled','indeterminate')),
    body MEDIUMBLOB CHECK(octet_length(body) BETWEEN 1 AND 98304),
    CHECK((kind = 'inference') = (body IS NOT NULL)),
    PRIMARY KEY(principal,scope,execution,position),
    FOREIGN KEY(principal,scope,execution) REFERENCES executions(principal,scope,execution)
) ENGINE=InnoDB ROW_FORMAT=DYNAMIC;
CREATE INDEX session_pending ON executions(principal,scope,session,state);
CREATE INDEX owner_pending ON executions(principal,scope,state,execution);
CREATE TABLE raep_sessions(
    resource VARBINARY(32) NOT NULL CHECK(octet_length(resource) = 32),
    revision BIGINT NOT NULL CHECK(revision >= 0),
    chunks BIGINT NOT NULL CHECK(chunks BETWEEN 1 AND 1024),
    retire_after BIGINT CHECK(retire_after >= 0),
    PRIMARY KEY(resource)
) ENGINE=InnoDB ROW_FORMAT=DYNAMIC;
CREATE TABLE raep_segments(
    resource VARBINARY(32) NOT NULL CHECK(octet_length(resource) = 32),
    record_id VARBINARY(32) NOT NULL CHECK(octet_length(record_id) = 32),
    segment BIGINT NOT NULL CHECK(segment BETWEEN 0 AND 127),
    payload MEDIUMBLOB NOT NULL CHECK(octet_length(payload) BETWEEN 1 AND 65536),
    PRIMARY KEY(resource,record_id,segment),
    FOREIGN KEY(resource) REFERENCES raep_sessions(resource)
) ENGINE=InnoDB ROW_FORMAT=DYNAMIC;
CREATE TABLE raep_keys(
    operation_key VARBINARY(32) NOT NULL CHECK(octet_length(operation_key) = 32),
    resource VARBINARY(32) NOT NULL CHECK(octet_length(resource) = 32),
    PRIMARY KEY(operation_key),
    FOREIGN KEY(resource) REFERENCES raep_sessions(resource)
) ENGINE=InnoDB ROW_FORMAT=DYNAMIC;
CREATE TABLE raep_capacity(
    singleton INTEGER NOT NULL PRIMARY KEY CHECK(singleton = 1),
    generation BIGINT NOT NULL CHECK(generation >= 0),
    occupied BIGINT NOT NULL CHECK(occupied BETWEEN 0 AND 64),
    retained BIGINT NOT NULL,
    durable BIGINT NOT NULL CHECK(durable IN (0,1)),
    CHECK(retained BETWEEN 0 AND occupied)
) ENGINE=InnoDB ROW_FORMAT=DYNAMIC;
INSERT INTO raep_capacity (singleton,generation,occupied,retained,durable) VALUES (1,0,0,0,0);
