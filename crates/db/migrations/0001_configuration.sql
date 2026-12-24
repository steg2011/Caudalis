-- Spec 011: numbered versions of the road, and which site runs which.

CREATE TABLE config_version (
    number bigint PRIMARY KEY,
    made_at timestamptz NOT NULL DEFAULT now(),
    author text NOT NULL,
    note text NOT NULL,
    -- A road.conf, as somebody wrote it.
    road text NOT NULL
);

-- What nobody added: the road.conf of the installation, which each node has.
INSERT INTO config_version (number, author, note, road) VALUES (0, '', 'the file of each node', '');

-- The last row of a site counts. A site without one runs version 0. The others tell what was before.
CREATE TABLE assignment (
    serial bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    site text NOT NULL,
    version bigint NOT NULL REFERENCES config_version,
    -- What `caudalis config revert` brings back. Null if it has done so already.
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
