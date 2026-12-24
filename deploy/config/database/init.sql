-- Once, as the user postgres, for a new installation: the versions of the road. `caudalis config
-- migrate` does the rest.

DO $$ BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'caudalis_node') THEN
        -- What nodes connect as. The two migrate commands say what it may do.
        CREATE ROLE caudalis_node LOGIN;
        -- What the administrator's program connects as.
        CREATE ROLE caudalis_admin LOGIN;
    END IF;
END $$;
CREATE DATABASE caudalis OWNER caudalis_admin;
