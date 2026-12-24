-- Spec 011: numbered versions of the road, and which site runs which.

CREATE TABLE config_version (
    number bigint PRIMARY KEY,
    made_at timestamptz NOT NULL DEFAULT now(),
    author text NOT NULL,
    note text NOT NULL,
    -- A road.conf, as somebody wrote it.
    road text NOT NULL
);

-- The last row of a site counts. The others tell what was before.
CREATE TABLE assignment (
    serial bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    site text NOT NULL,
    version bigint NOT NULL REFERENCES config_version,
    -- What `caudalis config revert` brings back.
    previous bigint REFERENCES config_version,
    made_at timestamptz NOT NULL DEFAULT now(),
    author text NOT NULL
);

CREATE FUNCTION refuse_change() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION '% is never changed, only added to', TG_TABLE_NAME;
END
$$;

CREATE TRIGGER only_added BEFORE UPDATE OR DELETE OR TRUNCATE ON config_version
    FOR EACH STATEMENT EXECUTE FUNCTION refuse_change();
CREATE TRIGGER only_added BEFORE UPDATE OR DELETE OR TRUNCATE ON assignment
    FOR EACH STATEMENT EXECUTE FUNCTION refuse_change();

-- What a node connects as. It can only read. deploy/config/database/init.sql makes it.
GRANT SELECT ON config_version, assignment TO caudalis_node;
