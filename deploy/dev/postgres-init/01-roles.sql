-- Development only (compose.dev.yml and the dev container); runs once, when
-- the PostgreSQL volume is created. Never use these passwords elsewhere.
--
-- POSTGRES_USER (`tempro`) owns the schema and runs the migrations
-- (TEMPRO_MIGRATION_DATABASE_URL). The server connects as `tempro_dev`
-- (TEMPRO_DATABASE_URL), a login member of the non-owner `tempro_app` role,
-- so row-level security applies exactly as in production.
--
-- `tempro_app` itself stays NOLOGIN: the storage tests (`just test`) run
-- against the same server and set their own password on it, which must not
-- break the running dev server.

CREATE ROLE tempro_app NOLOGIN NOSUPERUSER NOBYPASSRLS;
CREATE ROLE tempro_dev LOGIN PASSWORD 'tempro_dev' NOSUPERUSER NOBYPASSRLS IN ROLE tempro_app;
