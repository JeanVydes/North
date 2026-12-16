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
    result_contract VARBINARY(256) CHECK(octet_length(result_contract) BETWEEN 1 AND 256),
    result_ttl BIGINT CHECK(result_ttl BETWEEN 1 AND 86400000),
    result_expiry VARBINARY(8) CHECK(octet_length(result_expiry) = 8),
    CHECK((result_contract IS NULL) = (result_ttl IS NULL)),
    CHECK(result_expiry IS NULL OR result_contract IS NOT NULL),
    CHECK(result_expiry IS NULL OR state='completed'),
    CHECK((state = 'admitted') = (usage_payload IS NULL)),
    CHECK(receipt_scope = coalesce(session, x'')),
    PRIMARY KEY(principal,scope,execution),
    UNIQUE(principal,scope,receipt_scope,request),
    FOREIGN KEY(principal,scope,session) REFERENCES sessions(principal,scope,session)
) ENGINE=InnoDB ROW_FORMAT=DYNAMIC;
CREATE TABLE retained_result_quota(
    singleton SMALLINT NOT NULL PRIMARY KEY CHECK(singleton=1),
    observed_time VARBINARY(8) CHECK(octet_length(observed_time) = 8)
) ENGINE=InnoDB ROW_FORMAT=DYNAMIC;
INSERT INTO retained_result_quota(singleton) VALUES (1);
CREATE TABLE retained_results(
    slot BIGINT NOT NULL CHECK(slot BETWEEN 1 AND 128),
    principal VARBINARY(256) NOT NULL CHECK(octet_length(principal) BETWEEN 1 AND 256),
    scope VARBINARY(256) NOT NULL CHECK(octet_length(scope) BETWEEN 1 AND 256),
    execution VARBINARY(256) NOT NULL CHECK(octet_length(execution) BETWEEN 1 AND 256),
    expires_at VARBINARY(8) CHECK(octet_length(expires_at) = 8),
    body BLOB CHECK(octet_length(body) <= 16384),
    CHECK((expires_at IS NULL) = (body IS NULL)),
    PRIMARY KEY(slot),
    UNIQUE(principal,scope,execution),
    FOREIGN KEY(principal,scope,execution) REFERENCES executions(principal,scope,execution)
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
