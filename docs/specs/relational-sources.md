# Onto v0.17.0 — Relational sources

**Draft for review · 22 December 2026**

An operator with an existing SQLite, MySQL or MariaDB database should be able to give an agent access to orders and their buyers without disclosing email addresses or granting write access to the database. Corrections remain visible through Onto and leave the upstream application unchanged.

## 1. Walkthrough

Start in an empty project with the SQLite CLI installed. The database below stands in for an existing application file. Only the fixture setup writes to it.

```sh
unset ONTO_DIR DATABASE_URL
sqlite3 business.db <<'SQL'
CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT);
CREATE TABLE orders (id INTEGER PRIMARY KEY, buyer_id INTEGER REFERENCES customers(id), amount INTEGER NOT NULL);
INSERT INTO customers VALUES (7, 'Ana', 'ana@example.test');
INSERT INTO orders VALUES (10, 7, 120), (11, 7, 150);
SQL
onto init sqlite://./business.db
onto test
onto author
```

1. Discovery reports both primary keys, the `orders.buyer` link and a possible identifier on `customers.email`. No values appear. The generated denial tests pass.
2. In [Author](visual-ontology-authoring.md), follow **orders → buyer → customers** and inspect the incoming relationship. Confirm the email tag. Grant `local` only `orders.id`, `orders.buyer_id`, `orders.amount`, `customers.id` and `customers.name`.
3. Review the access changes and download the YAML. Stop Author. Review and replace the project configuration, then update the corresponding policy cases to expect allowed reads. Retain an explicit denial for email.

```sh
onto test
onto doctor --connect
onto get local orders 10
onto serve --local
```

Order 10 shows Ana as its buyer. The explorer can follow the link to customer 7 and return both orders under **Incoming**. Neither the email field nor its value appears. No correction action exists until the operator declares one.

## 2. Select a database and tables

Extend [PostgreSQL discovery](../usage.md#read-postgresql-and-join-files) with these proposed inputs. Repeat `--table` to select several tables. Omit it to discover all eligible tables in the selected database.

| Discovery command | Generated `source` for orders | Connection |
|---|---|---|
| `onto init sqlite://./business.db` | `sqlite://./business.db#orders` | Existing file relative to the project |
| `onto init mysql://shop --schema sales` | `mysql://shop/sales/orders` | `SHOP_DATABASE_URL` |
| `onto init mariadb://shop --schema sales` | `mariadb://shop/sales/orders` | `SHOP_DATABASE_URL` |

For SQLite, accept `sqlite://./` followed by a project-relative path. Reserve one literal `#` for the table in YAML. Reject absolute paths, parent traversal, symlinks, query options, in-memory databases, missing files and the project's private `.onto` directory. Reject the edit database even through a hard link. Check the file actually opened. Never create a missing file or initialize an edit schema on a source.

For MySQL and MariaDB, use the existing alias grammar and uppercase environment lookup. Both accept a MySQL connection URL in the environment. The source scheme selects the engine. Require the database in the URL to match the requested schema. Reject credentials, hosts with ports, query options and fragments in source references. Never fall back to `DATABASE_URL`, which selects the edit store. Reject `format` on database objects.

Use the existing plain-name rules for tables and columns. An explicit missing, unreadable or unsupported table fails the selection with no generated files. During unrestricted discovery, explain skips and fail if no eligible tables remain. Refuse ambiguous names ignoring case. Preserve existing projects and test files on failure or rerun.

## 3. Discover once and review offline

Read catalog metadata only. Include ordinary base tables with a readable, supported single-column primary key. Exclude system, temporary and virtual tables, views, hidden or generated columns and composite keys. Never substitute an implicit row ID or infer identity from samples. Report omitted columns and skip a table if its key cannot be represented.

Generate one object per table. A declared single-column foreign key becomes a named link only when its readable column references another selected key or the same table's key. Reuse PostgreSQL naming and collision handling, including `buyer_id` becoming `buyer`. Support cycles and parallel links. Report unresolved references without revealing inaccessible target metadata. Never infer cross-database links from matching names.

Reuse the existing generator for deterministic `ontology.yaml`, identifier suggestions, `local` with empty reads, no actions and denial cases in `onto.tests.yaml`. Explain that identifier detection is incomplete. Never include sample values, credentials or connection URLs in generated files, diagnostics, logs or browser responses.

`onto author` opens the generated model directly. Recognize and validate the new references in the source form, show declared properties and keys, and support manually linking objects from different sources. For an existing project, discover in a scratch project and review the selected definitions before adding them. No browser database connection or automatic merge. Author, `onto doctor` without `--connect`, `test`, `explain`, `compare` and `diff` must work with the databases offline and source credentials unset.

## 4. Read safely and preserve values

- Open SQLite read-only with query-only enforcement. Disable extension loading and attachments. Never create journal or WAL side files. If a consistent read requires writes or recovery, fail with a safe diagnostic. Never ignore uncheckpointed data.
- Use a dedicated reader for MySQL and MariaDB. Require verified TLS for TCP, reject effective write or DDL privileges on the selected tables, and fail closed when privileges cannot be established. Use read-only transactions. Disable local file loading and multi-statement execution. Never run setup, migrations or caller-supplied SQL on a source.
- Use fixed catalog queries and generate reads only from validated, engine-quoted identifiers. Bind values. Check grants and declared columns again on connected reads. Materialize declared fields into the existing query engine, which applies corrections, purpose projections, identifier checks and joins. Never forward agent SQL to the database.
- Support signed integers, finite floating-point numbers, text and null. Preserve SQLite integer, real and text values according to declared types. Reject incompatible runtime storage classes. Support MySQL and MariaDB unsigned integers losslessly and exact decimals up to 38 digits with valid scale. Keep unsupported types out of discovery and reject explicit declarations of them. Never silently round, truncate or turn invalid data into null.
- Preserve exact text keys, leading zeroes and integers beyond JavaScript's safe range through lookup and navigation. Reject null or ambiguous record keys. Respect existing service budgets, including memory and deadlines during source reads. Cancel incomplete reads and discard partial results. Separate databases can change independently. Promise no globally consistent snapshot.

`onto doctor --connect` checks file access or alias resolution, connection safety, permissions, table shape, declared columns and key compatibility. Identify the affected object and corrective step without echoing driver errors, SQL, credentials or row values. A dropped column must fail the affected read. A newly added upstream column remains unpublished until explicitly declared.

## 5. Corrections and boundaries

Use the existing CLI, local HTTP explorer, stdio MCP and local HTTP MCP paths. Apply the same purpose checks to queries, record reads, derived objects, both link directions, previews and actions. An approved correction writes only to the configured SQLite or PostgreSQL edit store. Reopening the project must retain the correction. Direct upstream reads still return the original value.

Keep the existing [snapshot boundary](temporal-ontology.md). A project containing any database source, including a local SQLite file, cannot capture a complete source snapshot in this release. Reject capture before copying inputs or publishing a version. Never substitute live database rows for historical evidence. Keep ordinary edit history available.

Limit the new connectors to local projects. Reject their use in shared mode before connecting. Preserve existing PostgreSQL and file behavior. Defer upstream writes, change streams, schema synchronization, composite identities, arbitrary source queries and database-backed snapshot replay.

## Release gates

1. Run the walkthrough on a real SQLite file and equivalent fixtures on MySQL 8.4 and MariaDB 11.4. Exercise table selection and full discovery. Check stable output, empty grants, identifier suggestions and no partial or overwritten files. Repeat offline checks with credentials removed and SQLite unavailable.
2. Test reserved names, collisions, self-links, two foreign keys to the same target, missing targets, composite keys, unsupported columns and schema drift. Exercise nulls, empty tables, quoted text, `001`, large integers, exact decimals and mixed SQLite storage classes. Confirm failures return no partial data.
3. Verify that opening a missing SQLite file leaves it absent. Cover traversal, edit-store aliases, locked files and a live WAL. Test untrusted certificates, wrong hosts, writable roles and redacted failures on both server engines. Inspect source statements and filesystem changes during discovery, connected checks, reads and corrections.
4. Export from Author and reopen in the explorer. Traverse both directions by keyboard at desktop width and 390 CSS pixels. Repeat via MCP. Deny email, then grant it with identifier protection and verify justification and audit behavior. Check forged requests and masked joins.
5. Join orders to a CSV and an existing PostgreSQL object. Correct order 10 from `120` to `125` with a declared action. Expect a total of `275` in Onto and `270` upstream. Repeat with each edit store, restart, inspect history and verify the upstream rows are unchanged.
6. Exercise timeouts, memory pressure, disconnects and unavailable sources. Reject shared startup and mixed-project snapshot capture without side effects. Run existing PostgreSQL, file, policy, explorer and release suites. Smoke-test packaged Linux and macOS binaries against the SQLite fixture.
