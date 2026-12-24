-- Once, as the user postgres, with psql, on the server with the history of each site. It may be the
-- one with the versions of the road. It needs TimescaleDB, so shared_preload_libraries in
-- postgresql.conf must have timescaledb. With timescaledb.telemetry_level = off it tells nobody
-- about itself. `caudalis history migrate` does the rest.

DO $$ BEGIN
    IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'caudalis_node') THEN
        CREATE ROLE caudalis_node LOGIN;
        CREATE ROLE caudalis_admin LOGIN;
    END IF;
END $$;
CREATE DATABASE caudalis_history OWNER caudalis_admin;
\connect caudalis_history
CREATE EXTENSION IF NOT EXISTS timescaledb;
