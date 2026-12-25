# Run a single Onto instance

Use Linux x86-64 with Docker Engine, Compose v2 with `--wait`, OpenSSL and a trusted operator account. Run from the repository root at the desired tag. The default Dockerfile builds source with `cargo build --locked --release`. Allow space for the Rust build. Use a clean checkout since the demo embeds repository data.

## Provision

```sh
mkdir -p deploy/project/releases/initial
mkdir -m 700 deploy/private
cp deploy/ontology.yaml deploy/project/releases/initial/ontology.yaml
ln -s releases/initial deploy/project/current
openssl rand -hex 32 > deploy/private/bootstrap
```

Keep the private directory accessible only to the operator. Provision these files from your secret manager before starting.

| File under deploy/private | Contents |
|---|---|
| server.crt, server.key | TLS certificate chain for localhost and its private key |
| client_id, client_secret | Single-line HTTP Basic credentials for OAuth introspection |
| bootstrap | Random PostgreSQL bootstrap password generated above |

Compose binds individual files. On Linux the bootstrap file and client files must be readable by their container users. Use mode 0444 inside the private 0700 directory for those three files and mode 0600 for the TLS key. The project directory and YAML must be readable by UID 65534. Keep secrets outside the project. Never commit credentials, copy private files into build inputs or grant agents access to Docker.

Edit the project YAML with the real issuer, HTTPS introspection endpoint and subject/client assignments. For a private identity CA add `deploy/project/oauth-ca.pem`. Register the exact audience `https://localhost:8443/mcp`. Issue support tokens with `onto:use` and finance tokens with both `onto:use` and `onto:review`. Follow the [identity contract](../docs/specs/security.md). The test issuer is confined to the CI fixture.

## Start and check

```sh
export COMPOSE_FILE=deploy/compose.yaml
export COMPOSE_PROJECT_NAME=onto
export ONTO_PROJECT_DIR=/project/current
docker compose config --quiet
docker compose up --build --wait
docker compose ps
docker compose exec onto curl -i http://127.0.0.1:8080/livez
docker compose exec onto curl -i http://127.0.0.1:8080/readyz
curl --cacert "$TLS_CA" https://localhost:8443/.well-known/oauth-protected-resource/mcp
```

Set `TLS_CA` to the path of the proxy's issuing CA. Only host loopback port 8443 is published. Nginx shares the Onto network namespace and forwards discovery, MCP and approvals. The probes return empty, uncached responses and are private. Liveness means the process can answer. Readiness needs an active policy and a successful two-second edit database check. A 503 indicates draining, failed activation or database trouble. Startup may refuse connections. Check `docker compose logs --tail 50 onto db`, the project file permissions and database health. Readiness does not exercise OAuth, sources or Stripe.

The private PostgreSQL volume seeds two synthetic orders once. Peer authentication maps container UID 65534 to reader on crm and writer on edits. Mount the socket only in trusted containers. Connect a local MCP client as Alice, read Order 42, then preview and submit CorrectAmount for 60000 with the returned version, a fresh retry key and reason. Follow the [reviewer workflow](../docs/shared-service.md#review-shared-corrections) with `ONTO_SERVER=https://localhost:8443` and `ONTO_SERVER_CA=$TLS_CA`. Priya should see the pending review. No payment credential is needed.

## Observe a request

Read JSON events from service stderr. Match the response header `Onto-Request-Id` to `request_id` and run `onto audit <dataset> <tenant> <request-id>` with authorized operator credentials. Requests that failed authentication may have no tenant record. Delivery describes the local HTTP write. Inspect the ledger before drawing conclusions about a lost reply. An HTTP 200 can carry an MCP error.

Scrape `docker compose exec -T onto curl -fsS http://127.0.0.1:8080/metrics` from the trusted network namespace. Keep this endpoint private. Counters reset at startup. The readiness gauge reports policy availability. Use `/readyz` for the database check. Probes, scrapes and OAuth metadata requests are excluded from request counts.

| Question | PromQL |
|---|---|
| What fraction of requests failed over five minutes? | `sum(rate(onto_requests_total{outcome=~"error\|unavailable"}[5m])) / sum(rate(onto_requests_total[5m]))` |
| What is p95 latency by operation in seconds? | `histogram_quantile(0.95, sum by (le, operation) (rate(onto_request_duration_seconds_bucket[5m])))` |
| How many operations were active at peak? | `max_over_time(onto_requests_in_flight[5m])` |

## Monitor readiness and current edits

For one deployment, use [monitor.sh](monitor.sh) with the node_exporter
textfile collector. Run it on the Docker host as a trusted operator.
Use an existing collector directory writable only by trusted operators.
Each check writes one file atomically and returns the command's exit code.
It records success, the last completed run and the last successful run in
Unix seconds (zero until the first success). Only the check alias appears
in the metrics. Keep the collector private and use a unique, non-sensitive
alias for each dataset. Never put credentials in command arguments.

Example Linux crontab for a checkout at /srv/onto, with GNU timeout and flock.
Adjust the paths, Compose project and scope. Check readiness every minute
and scan all stored tenants in the configured dataset every 15 minutes.

```cron
PATH=/usr/local/bin:/usr/bin:/bin
COMPOSE_FILE=/srv/onto/deploy/compose.yaml
COMPOSE_PROJECT_NAME=onto
OUT=/var/lib/node_exporter/textfile_collector
* * * * * cd /srv/onto && deploy/monitor.sh "$OUT" ready timeout 15 docker compose exec -T onto curl -fsS --max-time 5 http://127.0.0.1:8080/readyz
*/15 * * * * cd /srv/onto && flock -n "$OUT/orders_projection.lock" deploy/monitor.sh "$OUT" orders_projection timeout 600 docker compose exec -T onto sh /start.sh projection check --all-tenants
```

Load [alerts.yml](alerts.yml) in Prometheus and duplicate the projection
rule for each scheduled alias. Scope selectors to the expected node instance
when monitoring multiple hosts. The rules flag failures, missing series and
stale checks. Test by stopping the disposable database and restoring it.
A failed readiness probe with `onto_ready 1` points to a database or connectivity
problem. With `onto_ready 0`, inspect drain and reload events.

Shared projection checks and `doctor --connect` require the exact policy bytes
last activated in the edit store. On a mismatch check the project mount,
database and reload logs before attempting repair. Use `doctor --preflight`
to validate a candidate before activation.

For local stores, wrap `onto projection check` without dataset or tenant.
Integrity checks scan history, so stagger them and adjust timeouts and stale
thresholds for the store size. A failure may mean the database is unreachable.
Confirm the cause and follow the [repair procedure](../docs/usage.md#check-and-rebuild-current-edits).
Never schedule automatic rebuilds.

## Service limits

Set decimal environment variables before starting Compose. Run `onto doctor` with the same environment and project. Recreate the service after changes. HUP reopens the project directory, policy and configured credential files.

| Setting | Default | Accepted range |
|---|---:|---:|
| ONTO_MAX_IN_FLIGHT | 8 | 1–120 requests |
| ONTO_QUERY_TIMEOUT_MS | 15000 | 100–120000 ms |
| ONTO_QUERY_MEMORY_MIB | 256 | 16–4096 MiB |
| ONTO_MAX_RESULT_ROWS | 1000 | 1–100000 rows |
| ONTO_MAX_RESULT_BYTES | 1048576 | 1024–16777216 bytes |
| ONTO_SHUTDOWN_TIMEOUT_MS | 30000 | 1000–300000 ms |

Before upgrading, check large reads and tool discovery against these limits. The byte cap includes the complete encoded read or preview envelope and metadata. A query over either cap returns an error without partial results. Narrow projections or add an explicit SQL limit. Check `_meta["onto/limit"]` for tool failures and JSON-RPC error data for discovery. Mutation receipts are exempt. An HTTP 429 includes `Retry-After: 1`. Preserve the original intent and retry key. Monitor `rate(onto_limit_rejections_total[5m])` by reason.

The shared DataFusion pool also reserves space for materialized batches and estimates for PostgreSQL projections and edits. Temporary expression results, formatting, TLS, database buffers and the runtime can use additional memory. Compose sets a separate 1 GiB ceiling. Leave headroom when changing either budget. Check peak RSS on representative workloads.

## Reload, backup and upgrade

On TERM or INT, readiness drops and new work receives 503. Allow in-flight responses to finish. Set Compose `stop_grace_period` at least five seconds above the shutdown timeout. A forced shutdown exits nonzero. Reconnect with fresh sessions. Replay lost edit replies with identical parameters and retry keys. Inspect unsettled refunds by their original IDs before explicit reconciliation. Never clear a reservation based on a timeout.

Follow the [v0.29.0 to v1.0.0 migration guide](../docs/migration.md#shared-service) with writers stopped. Save exact policy bytes and verified dumps of both databases. Restore into isolated databases with provider egress disabled. Compare counts per dataset and tenant, versions, pending and unsettled IDs, receipts and their audit records before and after startup. Confirm no dispatch occurred. The service limits require no storage migration. Verify an older binary against a separate restored copy before authorizing rollback. Never overwrite unresolved external actions with stale backups.

### Promote or roll back a complete project

Keep the Compose variables above set, including `ONTO_PROJECT_DIR=/project/current`.
For an existing flat deployment the default remains `/project`. To migrate, copy
the active YAML and all relative inputs into `deploy/project/releases/initial`,
create the relative link as in Provision, export the variable and recreate
Onto and its proxy using the upgrade steps below. Keep the CA at the project
root. Verify readiness and a representative read before resuming traffic.

Stage a complete, reviewed project in a new final directory, for example
`deploy/project/releases/r2`. Use letters, digits, underscores and hyphens for
release names. Keep relative sources inside the release. Protect every version
against changes during preflight and throughout its service and rollback life.
Only trusted operators may write the project tree. External databases, absolute
paths, S3 and secrets are outside this switch.

Pause scheduled project jobs and other deployments. Record the current release.
Run on the Linux host with GNU coreutils and `flock`.

```sh
readlink deploy/project/current
deploy/promote.sh r2
```

The script locks the project, checks the container mount and runs
`doctor --preflight` against the final directory with the service identity.
A failed preflight leaves the link and sessions alone. A successful check
allows one atomic link replacement. The service continues using the previous
directory until HUP drains active requests. Other processes see the new link
immediately. The script checks for a completed reload, the service process's
working directory and readiness. Reconnect clients and verify a representative
query. Keep earlier releases until rollback is no longer needed.

If activation is unconfirmed, inspect `docker compose logs --tail 20 onto` and
`readlink deploy/project/current`. The link may already point at the new
release. A failed reload blocks reads. To roll back, first check the old grants
are still authorized, then run the same preflight and switch with the retained
name, for example `deploy/promote.sh initial`. If the container cannot start,
preflight the retained directory with `docker compose run --rm --no-deps -T -e ONTO_DIR=/project/releases/initial onto doctor --preflight`
while the database is running. After it passes, replace the link offline with
`ln -sT releases/initial deploy/project/restore-link && mv -Tf deploy/project/restore-link deploy/project/current`
and run `docker compose up --wait`.

Changing policy bytes invalidates pending approvals. Rollback does not restore
them, undo writes or reverse external actions. Recreate containers for changed
secrets. Resume jobs only after checking the active version.

### Back up and upgrade

Record pending and unsettled IDs privately first. Stop new requests, let outstanding requests finish and stop all writers. Back up the unchanged policy, role definitions and both databases in a new protected directory outside the checkout.

```sh
docker compose stop proxy onto
umask 077
backup=$(mktemp -d)
cp -a deploy/project/current/. "$backup/"  # flat deployments should copy their active project instead
docker compose exec -T -u postgres db pg_dumpall --globals-only > "$backup/roles.sql"
for name in crm edits; do
  docker compose exec -T -u postgres db pg_dump -Fc "$name" > "$backup/$name.dump" || exit 1
  docker compose exec -T -u postgres db pg_restore -l < "$backup/$name.dump" > /dev/null || exit 1
done
```

Retain encrypted copies independently. For an existing external deployment perform these backups at the original database host. Keep using the original stores and credentials when upgrading. The sample volumes are for a fresh installation.

Practice restore only in an isolated project with the same roles, no writers and no provider access. The following creates fresh database names on a separately provisioned recovery stack. Set `RECOVERY_PROJECT` to that stack's name.

```sh
for name in crm edits; do
  docker compose -p "${RECOVERY_PROJECT:?}" exec -T -u postgres db createdb -O "$(test "$name" = edits && echo writer || echo postgres)" "check_$name" || exit 1
  docker compose -p "$RECOVERY_PROJECT" exec -T -u postgres db pg_restore --exit-on-error -d "check_$name" < "$backup/$name.dump" || exit 1
done
```

Verify row counts and approval IDs against the original ledger. Never replace a ledger with a stale backup over unresolved operations. For the kit, build from the upgraded checkout, preserving the project name, volumes, credentials and exact policy bytes.

```sh
docker compose build onto
docker compose up --wait --force-recreate --no-deps onto
docker compose up --wait --force-recreate --no-deps proxy
docker compose ps
```

Verify the original IDs with `onto approvals list` and `onto approvals unsettled` before admitting traffic. Stop on discrepancies. Never run old writers concurrently or remove production volumes. Use `docker compose down` to stop while retaining data.

## Optional sandbox

Use an independent project directory, Compose project name and fresh volumes. Stop the sample first to free port 8443. Replace the sample ontology with the [refund configuration](../docs/specs/execution.md#configure-a-sandbox), preserving the correct local audience and identity settings. Provision the [charge mirror](../examples/refunds/README.md#refund-a-stripe-test-charge) in crm as postgres and grant SELECT on charges to reader. Mount a test key using an operator-only override outside the repository.

```yaml
services:
  onto:
    secrets: [stripe]
secrets:
  stripe: {file: ./private/stripe}
```

Use `docker compose -f deploy/compose.yaml -f "$OVERRIDE" up --build --wait` with the same private file permissions. Keep this project bound to its original sandbox through recovery. Follow the [release checklist](../docs/validation.md).
