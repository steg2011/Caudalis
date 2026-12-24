-- Once, as the user postgres, for a new installation. `caudalis config migrate` does the rest.

-- What nodes connect as. `caudalis config migrate` lets it read.
CREATE ROLE caudalis_node LOGIN;
-- What the administrator's program connects as.
CREATE ROLE caudalis_admin LOGIN;
CREATE DATABASE caudalis OWNER caudalis_admin;
