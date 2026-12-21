# Sourced by the Postgres entrypoint on a new volume only.
psql -v ON_ERROR_STOP=1 -U postgres <<'SQL'
CREATE ROLE reader LOGIN;
CREATE ROLE writer LOGIN;
CREATE DATABASE crm;
CREATE DATABASE edits OWNER writer;
\connect crm
CREATE TABLE orders (id text PRIMARY KEY, tenant_id text NOT NULL, amount bigint NOT NULL);
INSERT INTO orders VALUES ('42','north',12500), ('43','south',9000);
GRANT SELECT ON orders TO reader;
SQL
printf 'onto nobody reader\nonto nobody writer\n' >> "$PGDATA/pg_ident.conf"
printf 'local crm reader peer map=onto\nlocal edits writer peer map=onto\nlocal all postgres peer\n' > "$PGDATA/pg_hba.conf"
