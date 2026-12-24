-- Spec 012: the history of one site. Rows are only ever added.

-- Operator events, copied from the event log of the nodes.
CREATE TABLE operator_event (
    epoch bigint NOT NULL,
    index bigint NOT NULL,
    at timestamptz NOT NULL,
    node text NOT NULL,
    -- Empty if no operator caused it.
    operator text NOT NULL,
    corridor text NOT NULL,
    entity text NOT NULL,
    -- incident, plan, override, deletion, or empty if this release did not know it.
    kind text NOT NULL,
    -- The event exactly as it was logged, a caudalis.log.v1.Event. The rest is made from it.
    event bytea NOT NULL,
    PRIMARY KEY (epoch, index)
);
CREATE INDEX ON operator_event (at);

-- What nodes and operators did that is no operator event.
CREATE TABLE audit_entry (
    node text NOT NULL,
    -- A random number for each start of the node, and a count from it.
    start bigint NOT NULL,
    index bigint NOT NULL,
    at timestamptz NOT NULL,
    kind text NOT NULL,
    -- A caudalis.log.v1.AuditEntry.
    entry bytea NOT NULL,
    PRIMARY KEY (node, start, index)
);
CREATE INDEX ON audit_entry (at);

-- What a sign showed from this moment on.
CREATE TABLE sign_display (
    field_processor text NOT NULL,
    -- A random number for each start of the field processor, and a count from it.
    boot bigint NOT NULL,
    index bigint NOT NULL,
    at timestamptz NOT NULL,
    -- False if the clock of the field processor was wrong. Then `at` is when the node heard of it.
    clock_right boolean NOT NULL,
    device text NOT NULL,
    -- Null if nobody knew.
    value text,
    faulty boolean NOT NULL,
    -- What decided it, or empty.
    slot text NOT NULL,
    plan text NOT NULL,
    -- The last command that the sign had accepted. Zero if none.
    epoch bigint NOT NULL,
    sequence bigint NOT NULL,
    PRIMARY KEY (field_processor, boot, index, at)
);
SELECT create_hypertable('sign_display', by_range('at', INTERVAL '7 days'));
CREATE INDEX ON sign_display (device, at);

-- One round of ten seconds at one detector station.
CREATE TABLE measurement (
    station text NOT NULL,
    -- When the round began.
    at timestamptz NOT NULL,
    vehicles bigint NOT NULL,
    -- Zero if no vehicle passed.
    speed_kmh bigint NOT NULL,
    occupancy_permille bigint NOT NULL,
    PRIMARY KEY (station, at)
);
SELECT create_hypertable('measurement', by_range('at', INTERVAL '1 day'));
ALTER TABLE measurement SET (
    timescaledb.compress,
    timescaledb.compress_segmentby = 'station',
    timescaledb.compress_orderby = 'at'
);
SELECT add_compression_policy('measurement', INTERVAL '7 days');
-- PROVISIONAL. No document gives a time. `caudalis history keep` changes it.
SELECT add_retention_policy('measurement', INTERVAL '90 days');

CREATE FUNCTION refuse_change() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION '% is never changed, only added to', TG_TABLE_NAME;
END
$$;

CREATE TRIGGER only_added BEFORE UPDATE OR DELETE OR TRUNCATE ON operator_event
    FOR EACH STATEMENT EXECUTE FUNCTION refuse_change();
CREATE TRIGGER only_added BEFORE UPDATE OR DELETE OR TRUNCATE ON audit_entry
    FOR EACH STATEMENT EXECUTE FUNCTION refuse_change();
CREATE TRIGGER only_added BEFORE UPDATE OR DELETE OR TRUNCATE ON sign_display
    FOR EACH STATEMENT EXECUTE FUNCTION refuse_change();
-- TimescaleDB copies this one to the tables that a hypertable is made of. Nothing but their owner's
-- good sense keeps those from being dropped whole.
CREATE TRIGGER only_added_each BEFORE UPDATE OR DELETE ON sign_display
    FOR EACH ROW EXECUTE FUNCTION refuse_change();

-- What a node connects as. deploy/config/database/history.sql makes it.
GRANT SELECT, INSERT ON operator_event, audit_entry, sign_display, measurement TO caudalis_node;
