-- Database roles for the `postgres` profile of docker-compose.yml.
--
-- Run by the one-shot `postgres-roles` service on every `docker compose up`,
-- as the schema owner (POSTGRES_USER `tempro`), before tempro starts. It is
-- idempotent, so it also works on volumes created before it existed and it
-- applies a changed TEMPRO_APP_DB_PASSWORD on the next start.
--
-- Roles:
--   tempro         owner of the schema; runs the migrations
--                  (TEMPRO_MIGRATION_DATABASE_URL). A superuser in the
--                  official image, so it must never serve requests.
--   tempro_app     NOLOGIN group that receives the table privileges
--                  (migration 0002); owns nothing.
--   tempro_server  the login the server uses for requests
--                  (TEMPRO_DATABASE_URL): member of tempro_app, not a
--                  superuser, no BYPASSRLS, owns nothing, so row-level
--                  security applies.
--
-- The password is read from the environment with \getenv, so it is never
-- stored in this file. Run with ON_ERROR_STOP=1.

\getenv app_password TEMPRO_APP_DB_PASSWORD

-- Re-runs are expected; hide the "already a member" notice.
SET client_min_messages = warning;

SELECT 'CREATE ROLE tempro_app NOLOGIN'
WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'tempro_app') \gexec

SELECT 'CREATE ROLE tempro_server LOGIN'
WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'tempro_server') \gexec

-- Re-asserted on every run, so a hand-edited role cannot silently bypass RLS.
ALTER ROLE tempro_app WITH NOLOGIN NOSUPERUSER NOBYPASSRLS NOCREATEDB NOCREATEROLE NOREPLICATION;

SELECT format(
    'ALTER ROLE tempro_server WITH LOGIN INHERIT NOSUPERUSER NOBYPASSRLS '
    'NOCREATEDB NOCREATEROLE NOREPLICATION PASSWORD %L',
    :'app_password'
) \gexec

GRANT tempro_app TO tempro_server;
