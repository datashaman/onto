# Shared MCP service

For a Linux x86-64 example with private health probes, PostgreSQL and an HTTPS proxy, see the [Compose runbook](../deploy/README.md).

Use one Onto instance behind an HTTPS reverse proxy on a trusted host. Give
agents access only to the HTTPS endpoint. Keep the shell, databases, files
and process environment private. Shared edits use record versions to prevent
silent overwrites and retry keys to prevent duplicate corrections.

1. Copy the [sales example](specs/security.md#configuration-contract) into
   `ontology.yaml`. Set the public resource URL ending in `/mcp`, issuer,
   introspection endpoint and assignments. Each assignment selects one tenant and purpose. Use [named workspaces](#named-workspaces) for multiple assignments per subject and client. Keep the dataset ID stable across restarts.
2. Give every source a private text `tenant_key`. Keys must be unique within
   a tenant. Map composite PostgreSQL keys manually. To restrict orders to
   their owner, add `filters: { Order: { owner_id: subject } }` under the purpose.
   For multiple readers per row, see [source permissions](#inherit-source-permissions).
   Keep all scope columns out of `properties`. Filters apply independently
   to each source before links, SQL and edits. Review derived output grants
   and tag sensitive columns on each derived object.
3. Supply read-only source credentials and a separate PostgreSQL edit database
   with a distinct database name. For TCP, append
   `?sslmode=verify-full&sslrootcert=/path/to/ca.pem` to each database URL.
   Local Unix sockets are also supported. The edit role needs a private schema
   where it can create tables, indexes, a function and triggers at startup.
4. Set the [OAuth environment variables](reference.md#configuration) and run `onto serve` from the project
   directory. Forward `/mcp` and `/.well-known/oauth-protected-resource/mcp`
   to the loopback listener. Preserve Authorization, Origin and Mcp-Session-Id
   headers in transit. Disable caching and logging of tokens and bodies.

Connect a Streamable HTTP MCP client to the public resource. Onto accepts JSON
POST requests and DELETE for session termination. It checks each bearer token
by HTTPS introspection using HTTP Basic client authentication. The response must
include `active: true`, matching `iss` and `aud`, a future `exp`, `sub`, `client_id`
and the `onto:use` scope. Reinitialize after an hour or a policy reload.

For versioned deployments, start the service with `ONTO_DIR=/srv/onto/current`
where `current` links to a complete trusted project directory. Keep each
version intact and immutable. Place the new `ontology.yaml`, relative files
and folders together at their final location. With the service credentials
run `ONTO_DIR=/srv/onto/releases/v2 onto doctor --preflight`. It checks the existing edit
schema, constructs the OAuth client and plans sources, rules and derived SQL
using the activation planner. It can read source files and contact S3. It skips
health probes, leaves sessions and approvals intact and makes no database changes.
The edit check distinguishes a connection failure, a missing or incomplete
schema, missing CREATE permission and missing table ownership. Confirm the
database and search path first. On a new store, one authorized `onto serve`
startup creates the tables. Investigate a partial migration before restarting.
It checks required column names and PostgreSQL types on all six shared tables.
It does not exercise DDL or guarantee that dependencies stay available.
Resolve failures before sending HUP.

Atomically replace the `current` symlink with a link to the validated directory
and send `kill -HUP <pid>`. Serialize promotions. The server stays in the
old directory until reload, then resolves `ONTO_DIR` again. Other CLI processes
follow the link immediately. Pause scheduled jobs during the switch. To roll
back, review the previous grants, preflight the retained version, switch the
link back and signal again. This does not undo database or external changes.
For a fixed directory, only replace YAML alone if all dependencies already
exist at their final paths. Onto pauses admissions,
drains active requests and invalidates sessions. Wait for `policy activated`
before treating revocation as complete. A failed reload returns HTTP 503
until a corrected reload succeeds. Inspect the private `reload_failure` event's
`reason` for the failing stage or object and repeat preflight on the corrected file. Restart to change environment variables.

Shared projects disable local data commands and stdio MCP. Inspect an edit
with `onto history sales-prod north Order 42`. Shared history uses `onto_edits`
and ignores legacy edits. Never reuse dataset IDs or record keys for unrelated
data. Decisions and identifier access go to `onto_audit`. Edits and their audit
entries commit together. Shared requests skip local audit files and OpenLineage.

## Inherit source permissions

When the source knows who can read each row, export those subject IDs with
the data. For example, a private text column named `readers` can contain
`["alice","priya"]`. Add one line to the source object in the sales example.

```yaml
Order:
  source: postgres://crm/public/orders
  tenant_key: tenant_id
  source_acl: readers
  key: id
  properties: {id: {}, customer_id: {}, amount: {}}
```

Keep `readers` out of `properties`. Use a JSON array encoded as text on
PostgreSQL and file sources, including S3. In a JSON file the field would
look like `"readers":"[\"alice\",\"priya\"]"`. Match verified subject IDs
exactly. An empty list or SQL NULL denies access. Invalid lists grant
nothing and malformed PostgreSQL data can fail the query.

Every purpose still needs its normal grants. The tenant and any owner filter
must also match. Onto applies the list before SQL totals, links and edits.
Reviewers need access too. Changing the list can invalidate pending approvals.
A tenant-wide materialized summary cannot carry a per-row list.

Onto reads the list when it scans the source. Your export must keep it current.
For a file snapshot, publish updated rows and permissions together. Check a
known allowed and denied subject after publishing. `onto diff` compares the
column configuration only. It cannot detect changes to the list in a row.

## Test record access offline

Run `onto explain sales Order.amount` to see the field decision and row
controls. For derived objects the explanation lists the controls on their
source dependencies. A field grant alone cannot establish record visibility.

To test a specific record, use synthetic rows in `onto.tests.yaml` and run
`onto test`. This example assumes the sales configuration and the
`source_acl: readers` setting above.

```yaml
fixtures:
  Order:
    - {id: 42, tenant_id: north, readers: '["alice"]'}
    - {id: 43, tenant_id: north, readers: '[]'}
    - {id: 44, tenant_id: south, readers: '["alice"]'}
cases:
  - {purpose: sales, subject: alice, client_id: sales-bot, read: Order.amount, key: "42", expect: allowed}
  - {purpose: sales, subject: alice, client_id: sales-bot, read: Order.amount, key: "43", expect: denied}
  - {purpose: sales, subject: alice, client_id: sales-bot, read: Order.amount, key: "44", expect: denied}
```

Use an assigned subject, client and purpose. Supply the source key, tenant,
reader list when configured and any private owner columns used by this
purpose. Include the key even for a denied case. Missing assignments, missing
keys, ambiguous rows within a tenant and malformed lists fail the test.
Visible rows still require the field grant and any identifier justification.

These cases exercise source reads against fixtures. Existing action cases
check grants and business rules independently and cannot use private scope
columns in those rules. Use an authenticated session to check live records,
derived totals and changes to an export. Test one permitted and one denied
record, then revoke a reader and repeat the read in the same session.

## Check reader lists before serving an export

Run `onto doctor --data` against a trusted shared project after each export.
It reads the configured `source_acl` columns across tenants with source
credentials, including file and S3 sources. It does not need an OAuth token
or access to the edit store. Allow time for a full scan. PostgreSQL sends
the private reader lists to the operator process over the source connection.

```text
PASS Customer source_acl
FAIL Order source_acl invalid_rows=3
```

The command exits 1 for malformed lists or an unavailable scan. It prints
object names and counts without reader IDs. NULL and empty lists deny
everyone and pass validation. A project without ACL columns reports SKIP.
A pass checks list format only. Test real access separately and keep exports
current.

Monitor this separately from `/readyz`, which can remain green when a bad
list breaks an aggregate. For a scheduled check using the
[deployment kit](../deploy/README.md), run the following on a trusted host
with the project and source credentials configured. Set the timeout to suit
the export size.

```sh
deploy/monitor.sh "$OUT" source_acls timeout 600 onto doctor --data
```

## Correct a record over HTTP MCP

Call `get` for the base object and key. Keep the returned text and
`result._meta["onto/recordVersion"]` together. Only editable top-level records
include a version. Read linked objects separately before editing them.

For example, after reading order 42, send these `tools/call` parameters.
Replace the example version with the one you received. Generate a fresh UUID
for the intended change and save the complete arguments before sending.

```json
{
  "name": "act_CorrectAmount",
  "arguments": {
    "key": "42",
    "amount": 125,
    "reason": "Customer confirmed the corrected amount",
    "expected_version": "5b39c63e-dafb-4d19-961a-e386d0704b78",
    "idempotency_key": "db799370-62c8-47f7-bc3f-2d47fe65e86f"
  }
}
```

Read `result.structuredContent.status` or its JSON text equivalent.

| Status | Next step |
|---|---|
| `recorded` | Save the receipt. Replaying the same request returns the same receipt, even after a later edit. |
| `pending` | Tell the user the change awaits review. Save the approval ID and check `approval_status`. |
| `conflict` | Read again, reconsider the change and obtain fresh confirmation. Use a new UUID for a new intent. |
| `idempotency_mismatch` | Stop. The caller already committed different arguments under this key. |
| `unavailable` | Check the target, permissions and proposed values. |

After a timeout, disconnect or HTTP 503, retry with exactly the saved arguments
and bounded backoff. Reinitialize the session if necessary. Never replace the
version or retry key automatically. If still uncertain, give the operator the
`Onto-Request-Id` response header or receipt. An operator can run
`onto audit sales-prod north <request-id-or-receipt-or-approval-id>` to look up a decision
or trace all successful replays. Scoped history hides reasons and identifier
values. The restricted edit database retains the original inputs.

## Review shared corrections

For a high-value change, add this block inside the action in the
[shared example](specs/security.md#configuration-contract). Amounts here are USD cents.

```yaml
    approval:
      when: "amount > 50000"
      purpose: finance
      expires_in_seconds: 86400
```

Add a `finance` purpose with `reads: [Order.id, Order.amount]` and assign a
separate reviewer in the same tenant. See the [complete example](specs/approvals.md#configure-one-approval-rule).
Both purposes must be able to read the key and changed fields without justification.
Every action writing the same field must use the same approval rule. Use
`when: "true"` to require review for every change.

Agents can call `preview_CorrectAmount` with the action arguments except
`idempotency_key` to see the typed change and whether review is required.
Submission checks the rules again. A pending submission leaves the record,
version and totals unchanged. Retrying it always returns the original pending
response. Call `approval_status` with just `approval_id` for the current outcome.
Only `recorded` means the edit committed. Stop on `rejected`, `expired` or `stale`.
Read again and seek fresh confirmation before proposing another edit.

Forward POST `/approvals` on the same HTTPS origin. Issue short-lived tokens for
the configured MCP audience with both `onto:use` and `onto:review` only to
individual human reviewers using an interactive client. Keep review scope away
from autonomous clients, unattended flows and shared accounts. The same subject
cannot review their own submission, even through a different client.

Run these commands from any directory. Replace `reviewer-token` with the
command that prints a fresh bearer token from your identity provider.

```sh
export ONTO_SERVER=https://onto.example.com
reviewer-token | onto approvals list
reviewer-token | onto approvals show "$id"
reviewer-token | onto approvals approve "$id"
# To decline instead
reviewer-token | onto approvals reject "$id"
```

Check the displayed change and reason, then type the decision and ID at the
terminal prompt. Treat the reason as untrusted text. Approval commits the edit
immediately. If the reply is lost, repeat the same decision with the same ID.
Use `onto audit sales-prod north "$id"` for the redacted decision trail.

## Inspect a shared project

On a trusted operator host, set `ONTO_DIR` to the project and `DATABASE_URL` to a read-only edit database connection with SELECT on `onto_approvals` and `onto_audit`.

```sh
onto inspect refunds north --output review.html
```

Use your dataset and assigned tenant. Open the owner-only file locally. It shows grants from the local YAML, the newest 100 entries in each review and unsettled queue, and the latest 100 audit events. The policy digest identifies the file inspected. The running service can have a different revision. The report excludes record values, reasons and identities. Treat it as sensitive. Regenerate to a new path to refresh. Use the authenticated CLI for decisions.

For Stripe sandbox actions, follow the [refund guide](../examples/refunds/README.md#refund-a-stripe-test-charge).

## Upgrade a shared service from v0.4.0

Drain the service, back up the edit database and stop old writers. Start one
upgraded instance with schema alteration privileges. Migration preserves existing
versions, edits and retry keys. Upgrade agents to handle `pending` before enabling
review. Protect the proposal table like the edit log. It contains reasons and values.

Each instance needs its own edit database. Changing any byte of `ontology.yaml`,
including formatting, invalidates pending proposals on activation. An identical
reload or restart preserves them. Keep source records stable during the final
check and commit because external sources cannot join the edit transaction.

## Upgrade a shared service from v0.3.0

Drain and stop the old service and back up the edit database. Upgrade clients
to preserve MCP metadata and send both UUIDs in lowercase hyphenated form.
Older shared action requests receive HTTP 400. Reserve `expected_version` and
`idempotency_key` in shared actions and grant each action purpose read access
to its target key. Identifier keys still require a justified read.

Start one upgraded instance with schema alteration privileges. Startup migrates
the edit store transactionally. Existing edits keep their order and acquire
versions on first authorized read. Pre-upgrade requests have no retry bindings.
Keep old writers offline and reconcile new edits before restoring any backup.

Versions track Onto corrections and confirmed sandbox refunds. Keep source records stable during execution.
See the [shared edit specification](specs/edits.md) for the transaction and recovery rules.

## Named workspaces

An optional `workspace` on a security assignment gives one OAuth subject and
client a named way to select a tenant and purpose. For example, add these
entries under `security.assignments` for a user who may read both regions.

```yaml
- {subject: casey, client_id: explorer, workspace: east, tenant: east-team, purpose: sales}
- {subject: casey, client_id: explorer, workspace: west, tenant: west-team, purpose: sales}
```

Names are case-sensitive, 1–64 ASCII letters, digits, hyphens or underscores.
Each subject and client can have one assignment per name and one unnamed
assignment. Without a header only the unnamed assignment applies. Existing
unnamed clients work unchanged.

Send the bearer token to `GET /workspaces` to discover the resource URL and
the caller's named workspaces and purposes. Forward `Onto-Workspace: east`
on every MCP and approval request for that workspace. Start a new MCP session
when switching. The server rechecks the assignment on each request. A workspace
is a selector for an existing grant. Tenant filters still enforce row isolation.
Include `workspace` in row policy tests for named grants. To revoke a grant,
remove the assignment and activate the reviewed policy as usual.

## Sign in to hosted Explorer

[Choose your interface](interfaces.md#which-workspace-did-i-open) to distinguish private projects, managed engine projects and shared MCP workspaces. The following steps cover shared MCP access.

Open `/explore` on your team's Onto host. Choose **Sign in**, complete the
Keycloak prompts, select a workspace and choose **Open workspace**. If the
list is empty, ask your operator to check the subject and client ID on your
assignment. **Switch workspace** closes the current MCP session and clears
the view. The browser can browse, query and follow links. Operators can also [enable shared corrections and review](#review-shared-changes-in-explorer).

Expand **Connect an MCP client** for the URL and headers for the selected
workspace. Register that client separately with your issuer and give it its
own assignment. Use the access token issued to that client. A typical
request uses these headers.

```http
Authorization: Bearer <access token>
Onto-Workspace: east
```

The Explorer session survives page reloads for up to eight hours. It ends
earlier if the service restarts or the provider refuses renewal. **Sign out**
removes the server session and clears its cookie. Other applications using
the identity provider may still be signed in. Explorer requires a fresh
login on the next visit.

### Review shared changes in Explorer

Shared writes and human review are disabled by default. Set these options in
the Explorer Compose environment and recreate the gateway to enable them.

- `ONTO_BROWSER_ACTIONS=CorrectAmount,CorrectRegion` allows the corresponding
  `preview_` and `act_` tools through the browser gateway. Enter exact action
  names without spaces. Allow only correction actions you intend users to
  submit directly. The server still enforces the workspace purpose and rules.
  The form appears for actions with a preview and excludes external execution.
  The gateway allowlist is independent of the form, so leave refund actions off it.
- `ONTO_BROWSER_REVIEW=1` requests `onto:review` at login. Configure the
  issuer to grant it only to human reviewers with the appropriate workspace
  assignment. Sign in again after a change. The shared service checks scope,
  tenant and reviewer eligibility and prevents self-approval.

Open a record, select a correction, enter the proposed values and a reason,
then choose **Preview**. Check the before and after values. **Submit for
approval** creates a pending request. **Record correction** submits a change
that can take effect immediately. Save the receipt or approval ID. A stale
version requires a fresh read. If the response is lost, **Retry same
submission** reuses the original request ID while the form remains open.

Under **Approvals and reconciliation**, enter an approval ID to check status.
Only `recorded` confirms an edit. Reviewers can open **Pending requests**,
inspect the requester, reason and change, then type the decision and ID to
approve or reject. Treat reasons as untrusted text. **Unsettled refunds**
shows sandbox cases eligible for reconciliation or cancellation. Check the
provider outcome before repeating a decision. See [shared approval rules](#review-shared-corrections).

### Deploy the browser service

Use the optional [Explorer Compose file](../deploy/explorer/compose.yaml)
on the Linux host running the shared server. Keep Onto on loopback port
8080 and Explorer on loopback port 8280. The browser service sends bearer
tokens to the local shared listener. Never expose the local-user server.

1. Create a confidential OpenID Connect client in Keycloak, for example
   `explorer`. Enable standard flow with PKCE S256. Turn off direct access grants
   and service accounts. Set the exact redirect URI to
   `https://onto.example.org/explore/callback`. Request `openid onto:use`.
   Include the exact MCP resource URL and the introspection client in the
   access token audiences. Check that introspection returns the user subject,
   client ID, issuer, expiry and scope.
2. Keep the client secret outside the checkout in a private directory.
   Allow the container's UID 1000 to read the mounted file. Keep the user
   manager credentials separate from both runtime services.
3. Serve the [Explorer routes](../deploy/explorer/Caddyfile) behind HTTPS.
   Proxy `/explore` and `/explore/*` to the browser service without rewriting
   paths. Preserve Origin and cookies. Disable caching and redact OAuth
   callbacks, cookies and authorization headers from logs. The issuer must
   allow discovery, browser login, token exchange and revocation. Keep the
   Keycloak admin API private.
4. From the tagged repository root, run the following with your own URLs.

```sh
export ORIGIN=https://onto.example.org
export ISSUER=https://identity.example.org/realms/onto
export CLIENT_ID=explorer
export CLIENT_SECRET_FILE=/srv/onto/private/explorer
docker compose -p onto-browser -f deploy/explorer/compose.yaml up --build -d
```

The service uses one in-memory session store. Run one instance. Allow the
proxy to forward `Onto-Workspace` and `Mcp-Session-Id` on MCP requests.
No browser cookie authenticates a direct call to `/mcp`.

### Manage users and purposes

Use Keycloak's admin console or the optional [operator helper](../deploy/explorer/users.py).
The helper requires a separate confidential service account authorized
to manage users in the target realm. Give it the Keycloak admin API
audience and the realm management role for managing users. Run it on a
trusted host. The create and reset commands print a temporary password.
Deliver it privately and keep it out of logs.

```sh
export ISSUER=https://identity.example.org/realms/onto
export MANAGER_ID=onto-user-manager
export MANAGER_SECRET_FILE=/srv/onto/private/user-manager
python3 deploy/explorer/users.py create casey
python3 deploy/explorer/users.py list
```

Copy the immutable user ID from the list into `subject` in the
[named workspace](#named-workspaces) example. Choose an existing purpose,
validate the policy and reload the shared service. Creating a login grants
no data access by itself. Test that the user sees only their assigned
workspaces and that switching starts a new session.

For a purpose change, update the assignment and reload. To remove access,
remove the assignment, reload and verify the old session is refused.
Run `python3 deploy/explorer/users.py disable casey` to disable the user
and end their Keycloak sessions. Use `reset casey` to issue a temporary
replacement password.

### Administer hosted Explorer

Open **Administration** from the Explorer header after signing in as an
operator. The console is optional. Only subjects explicitly configured on
the host have access. Workspace membership never grants administrator rights.

1. Enter a lowercase username under **People** and select **Create user**.
   Share the temporary password privately. Closing the dialog clears it.
   If delivery fails, select the account and use **Reset password**.
2. Select the person, choose a workspace, then choose a purpose. To create a
   workspace, choose **Create workspace…**, enter its name and pick an existing
   tenant. The name identifies one tenant. Each member can have a different
   purpose.
3. Review the fields, row filters, quality checks, actions and reviews before
   confirming. Explorer reads by default. A direct MCP client needs its own
   token and remains subject to the policy and source restrictions.
4. Select **Assign workspace**. The server validates the policy and reloads
   it. This ends current MCP sessions. Reconnect clients and reload Explorer.
5. To change a purpose, select the same person and workspace and save the new
   purpose. **Revoke** removes one membership. A workspace exists from its
   first assignment until you remove its last member. To rename one, create
   the new assignments and revoke the old ones.

**Disable** ends Keycloak sessions and leaves grants in the policy. Revoke
them as well when offboarding someone. Resetting a password also signs the
person out. Protected administrator accounts require the host operator.
**Recent changes** shows the last 50 console operations including failed
attempts that reached the save step. Expand a row for the operator ID and
assignment changes. Check the actual account and policy before retrying an
interrupted operation. Keycloak and the policy file have separate commits.

#### Enable the console on a Compose host

The [operator service](../deploy/explorer/admin.py) targets the Linux
deployment kit under `/opt/onto` with systemd, Python 3.11+, PyYAML 6,
Docker Compose and loopback metrics on port 8080. It runs privileged host
commands to validate and reload the policy. Install only reviewed, root-owned
code and keep the Compose project, secrets and systemd units root-controlled.
The browser container has no Docker socket. Keep its control socket private.

Use a dedicated realm for Explorer users. Configure Keycloak to return the
immutable user subject in both the ID token and introspection. Check the
`sub` mapper if the realm lacks the basic scope. Use the same management
client as the operator helper above. The service reads the existing
introspection credentials from `private/client_id` and `private/client_secret`.
Create a root-only `/etc/onto-admin.env` with the following settings.

```sh
ISSUER=http://127.0.0.1:8180/realms/onto
MANAGER_ID=onto-user-manager
MANAGER_SECRET_FILE=/opt/onto/private/user-manager
ADMIN_SUBJECTS="replace-with-operator-uuid"
EXPLORER_CLIENT=explorer
```

Use space-separated UUIDs for multiple operators. Only accounts created in
the console are managed by default. To enroll existing ordinary accounts,
set `MANAGED_SUBJECTS` to their space-separated UUIDs. This authorizes
password resets and disabling those accounts. Never enroll privileged or
service identities. The operator list takes precedence.

From the source checkout, install the socket and its handler as root.

```sh
groupadd --system onto-admin
install -d /opt/onto/admin
install -m644 deploy/explorer/admin.py deploy/explorer/users.py /opt/onto/admin/
install -m644 deploy/explorer/onto-admin* /etc/systemd/system/
systemctl daemon-reload
systemctl enable --now onto-admin.socket
```

Set `ADMIN_SUBJECTS` to the same value in the Explorer environment and
`ADMIN_GID` to the numeric ID from `getent group onto-admin`. Include
[the console override](../deploy/explorer/admin.compose.yaml) whenever
starting Explorer. Use the same project name and environment as before.

```sh
docker compose -f deploy/explorer/compose.yaml -f deploy/explorer/admin.compose.yaml up -d --build
```

Use a block list for `security.assignments` in `project/ontology.yaml`.
Keep at least one assignment. The console rewrites that list, so keep comments
outside it. Coordinate manual edits with the operator. Projects with
reconciliation policies require offline review. Back up the project, Keycloak
database, operator configuration and `private/admin.sqlite` together.
This SQLite file holds managed IDs and console history. The shared data
access audit remains in PostgreSQL.

## Private file projects

Sign in to [hosted Explorer](https://onto.datashaman.com/explore) and
choose **New project** under **Projects and workspaces**. You can import data
without a shared workspace assignment. Use only files you are authorized
to store on this host. The public demo accepts no uploads.

1. Give the project a name. Choose up to ten CSV, Parquet or JSON files,
   or one Excel workbook (`.xlsx`). The combined limit is 8 MiB.
2. Select **Import files**. Onto discovers objects, columns and keys.
   Review the import report for skipped columns and suggested links.
   If the key is ambiguous, open **Choose keys manually** and enter
   `Orders=id Customers=code`, using the actual object and column names.
3. Open the saved project. Browse records or run SQL against the discovered
   objects. For example, with `Orders.csv` containing `id` and `amount`,
   try `SELECT SUM(amount) AS total FROM Orders`.
4. Use **Switch workspace** to return to the chooser. Reopen the project
   after signing in again or choose **Delete** to remove its files and
   ontology from active storage. Deletion does not erase previous backups.

Use short, distinct file names such as `Orders.csv`. Start with a letter or
underscore and use only letters, digits and underscores before the extension.
JSON accepts an array of objects or one object per line. Excel uses visible
worksheets with supported names and includes hidden rows and columns. Review
the workbook before uploading. Formula, mixed-type and unsupported columns
can be skipped. Each object needs a stable, nonblank, unique key.

Each account can save ten projects. The private owner workspace includes
all discovered fields. Existing projects stay private until you publish a view. Fields
tagged as identifiers require a reason. Automatic tagging can miss sensitive
values. Uploaded files are static copies. To replace data, import a new
project and delete the previous one when ready. The browser supports
read-only exploration. File projects have no correction actions. Operators can grant
[read-only MCP access](#connect-an-agent-to-a-hosted-project). You can also [import from a connection](#import-from-a-connection).

### Import a private native ZIP

Anyone with private projects enabled can import a native ZIP. **No operator
approval or checksum registration is required.** Use this path for your own
ontology, purposes, links, policy tests and multi-source SQL.

1. Put `ontology.yaml` at the ZIP root. Include local files, SQL and tests
   using relative paths. Leave out credentials, hidden files, state,
   `connections/` and `output/`. Allow up to 256 entries, 8 MiB compressed
   and 32 MiB expanded. Use simple file names starting with a letter,
   digit or underscore.
2. Choose **New project → Native project ZIP**, name the project and enter
   a purpose declared in the model. This purpose governs exploration.
   The owner can download the whole archive and run project-wide builds.
3. Optionally select up to four authorized sources. Copy the displayed paths
   into the model before zipping, for example
   `source: connections/sales/Orders.json`. Registered live datasets use
   `connections/live/Orders.json`. Choose distinct paths. Live datasets
   with identifier fields are excluded. Each input must fit the connector's
   8 MiB limit and the combined base64 payload must fit 12 MiB.
4. Choose **Import native project**. Open **Private native** to explore,
   or use **Activity and diagnostics** to compare purposes or suggest links.
   **Plan** and **Test** check your project before you run **Build**.
5. Write materializations under `output/`, for example
   `materialize: {target: output/report.parquet}`. **Download last build**
   returns up to 256 files totaling 32 MiB. Manual, hourly and daily builds
   replace the saved output only on success. **Download project** returns
   the original ZIP without fetched inputs or build results.

Each run fetches selected data through separate authorized connectors.
All model SQL can access those inputs. The ZIP runs in a disposable worker
without network, host mounts or connector credentials. Access is checked
again on each run. Revocation stops new fetches but does not erase previously
saved output. Delete the project to remove the saved archive and results.

For external publication, download and review the last build first. With
an assigned [writer](#publish-a-saved-result), choose **Publish saved result**,
enter the unique key and confirm the destination. The build must contain
exactly one Parquet file up to 8 MiB. A separate writer receives that file
and a generated model. It never runs the uploaded SQL. A changed build or
destination requires fresh review. Scheduled private builds do not publish
externally. Use a [managed project](#live-engine-projects) for direct network
access, scheduled external writes, persistent corrections or privileged actions.

### Move a file project between Explorer and the CLI

The picker labels private snapshots, live connections, managed engines and shared workspaces. Only the owner of an uploaded file project can select **Download project**. The ZIP contains `ontology.yaml` and the data files in `data/`, including fields omitted from published views. JSON arrays become one object per line. Protect the download as you would the original files.

1. Extract the ZIP into an empty directory. From that directory run `onto doctor` and inspect the model before running queries.
2. To bring the project back, choose **New project** and select the extracted data files together. Select `ontology.yaml` separately under **Optional native model**. Choose **Import files**. A new private copy appears. Existing projects and workspace assignments stay unchanged.
3. Check a known record before sharing. Publish new views and assign members separately.

Explorer verifies the model against fresh discovery. Use matching object names, keys, fields and relative paths such as `./data/Orders.csv`. The model can add identifier tags and links using `to` and `via`. Keep the single `local` purpose with `reads: ["*"]` and empty actions. The importer rejects other access rules, including an unconfigured empty read list, instead of widening access. The YAML limit is 128 KiB. Use a [private native ZIP](#import-a-private-native-zip) for other policies, links and SQL definitions, or a [managed engine project](#live-engine-projects) for actions and direct external access.

Archives exclude credentials, edit history, schedules and memberships. For computed projects use [build files and export definitions](#build-files-and-export-definitions).

### Import from a connection

Choose **New project**, give the copy a name, then choose a source under
**Source**. The list shows only connections the operator has approved for
your account. If you see only **Upload files**, ask the operator to add a
connection for your immutable Keycloak user ID.

The import reads one PostgreSQL or MySQL table, Google Sheets tab or S3
dataset into a private snapshot. The source must have a stable unique key,
at least one row and at most 8 MiB of newline-delimited JSON output.
Queries use the saved data. They never run against your source system.

Choose **Refresh** beside a connected project to replace its copy. The
existing workspace permissions apply to the new rows. The service keeps the
previous version if discovery fails or the generated ontology changes.
To accept a different layout, import a new project and review its grants.
Removing a connection stops future imports and refreshes. Previously saved
copies and published workspaces remain accessible until removed.

### Materialize a SQL result

Choose **New project** and select **SQL from** one of your own projects.
Enter a read-only query against its saved objects. For example, with an
uploaded `Orders.csv` containing `id` and `amount`, try

```sql
SELECT id, CAST(amount AS BIGINT) * 2 AS total FROM Orders
```

Use `Results` as the output object and `id` as the unique key. Choose
**Materialize project**. The new private project holds the result and
the saved SQL. Do not include secrets in SQL. Shared workspace members
cannot inspect the recipe. If the input ontology contains identifier fields,
all result fields require justification because SQL can rename columns.
Review the fields before publishing a workspace.

Queries run offline against one project and may join its objects. They
cannot use another owner's shared workspace as input. Results must contain
at least one row and fit in 8 MiB of newline-delimited JSON. To change the
query, create another project. Delete dependent results before their input.

### Define a metric for workspace members

Open **Workspaces** beside your project. Select the field holding the
measure and the fields that identify one row. Under **Metrics**, choose
the measure and click **Define metric**. For example, for daily revenue
per store, use these settings.

| Setting | Example |
| --- | --- |
| Measure | `Sales.total` |
| Owner and unit | Finance, EUR |
| Calculation and inclusion rules | Sum paid orders after discounts, excluding cancelled orders |
| Rollup | `sum` |
| One row per | `day` and `store_id` |
| Time field, period and timezone | `day`, day, Europe/Paris |

Choose **All time** when there is no window. Leave the grain empty for a
single total. For rates or distinct counts that cannot be added together,
choose `none` for rollup. A window requires a time field in the grain and
an IANA timezone. Measures and grain fields must be readable without
identifier justification.

Publish the workspace. Members see the definition with the field in
Explorer. The definition documents the calculation performed by the source
or saved SQL. Changing the definition does not recalculate the value.
Edit or remove the metric and republish to change what members see.
Other workspaces keep their own definitions.

### Verify a workspace total before publishing

In **Workspaces**, add one optional **Reference check SQL** query under
**Reconciliation**. Compare the aggregate with an independently confirmed
value for the same dates, units and population. For example, if Finance
confirmed 500 cents in paid orders for a closed period, use

```sql
SELECT SUM(CAST(amount_cents AS BIGINT)) AS actual,
       CAST(500 AS BIGINT) AS expected
FROM Orders
WHERE status = 'paid' AND month_id = '2026-01'
```

Use a fixed value only for a closed period. For a changing total, select
the expected amount from a separate reference object in the same project.
The query runs offline under the workspace purpose and tenant filter.
Only select fields members can read without justification. Members see
the outcome. The owner can inspect and change the saved SQL.

The same rules as `onto test metrics` apply. Return exactly one row and
two equal, non-null integers or decimals of the same type, including
precision and scale. A mismatch, query error or timeout blocks publication.
An existing workspace keeps its previous definition and permissions.

Every manual or scheduled refresh checks the candidate snapshot against
all published reference checks before replacing the project's data. If
any check fails, all workspaces keep the previous data. Look in **Refresh
history** for the failure category. A passing check applies to the saved
snapshot and can appear alongside a stale-input warning.

Clear the query and republish to remove a check. Unpublishing also removes
it and always allows revocation. Existing workspaces have no reference
check until their owner adds one.

### Build a visual pipeline

Choose **New pipeline** beside a private snapshot or a live project you
registered with **Connect data**. A pipeline uses datasets from one project.
For a join, include both inputs in that project. Workspace readers and
operator-managed projects do not expose this editor.

Start with a dataset at **stage0**. Add up to twelve steps. **Preview**
on any card runs through that step, returns up to ten rows and shows the SQL.
Enter a reason before previewing identifier fields. Each step uses the previous
result. Removing a step renumbers later stages, so check any SQL references.

For example, start with Orders and a Products dataset in the same project.

1. **Filter** on quantity greater than zero. Select Number for numeric comparison.
2. **Join** Orders.product_id to Products.id. Bring in category as product_group.
   Left joins keep unmatched orders. Inner joins drop them.
3. **Group** by product_group and sum quantity as units.
4. Use **SQL** for a custom projection such as
   `SELECT product_group, CAST(units AS BIGINT) AS units FROM stage3`.
   Numeric filters and measures use double precision. For exact decimal
   arithmetic, use a SQL step with an explicit decimal type instead.

Enter a project name, a new object name and a unique nonblank key (in the
example, product_group if every order has a match). **Publish snapshot** runs
the query and checks the resulting dataset before saving a private project.
Use **Workspaces** to share it. Output fields inherit identifier protection
conservatively if any input field is tagged. Choose **Edit as copy** to change
a saved pipeline without replacing its published views.

The output must be nonempty and fit in 8 MiB. Revoking live access stops new
reads and builds. Existing snapshots and downloads remain available.
**Recalculate** replaces the snapshot after successful checks. Schedule
refreshes as described below.

#### Build files and export definitions

Open **Build or export** beneath the saved pipeline. Choose Parquet or SQLite.
**Build file** reruns the query against the current input, verifies the build
and downloads the result (up to 32 MiB). It leaves the hosted snapshot alone.

**Download YAML** exports a native `ontology.yaml` with the entire input
model, a SQL object and a local target under `output/`. Keep this private.
It includes owner permissions and SQL literals. Database credentials and
input files are excluded. Restore the referenced files under `data/`, adjust
host paths such as `/inputs`, or supply `SOURCE_DATABASE_URL` for a connected
database. Run `onto build --all --verify` in a separate project directory.
The SQLite target is `output/results.db` and uses the output object name as
the table. Hosted builds never write to the connected source.

#### Publish a saved result

Under **Build or export**, choose a configured writer and review its exact destination. **Publish saved result** replaces that destination with the stored pipeline snapshot. Check the calculation time and confirm the replacement. A changed result, freshness warning or expired age limit blocks publication. Recalculate and review before retrying. The hosted snapshot limit remains 8 MiB. For larger external outputs or scheduled writes, [run a managed build](#live-engine-projects).

The writer receives only the saved output and runs a generated query with `onto build --all --verify`. It has no access to the original connection or user SQL. On failure inspect the destination before retrying. Publishing is manual and separate from automatic snapshot refreshes.

Operators can add `/opt/onto/private/writers.json` as a root-owned file with mode `0600`. Use a dedicated account restricted to the named output. Anyone granted a writer can replace its contents with any of their saved pipeline results. Never grant a source as its own destination. Keep the file and its backups private.

```json
{
  "weekly": {
    "issuer": "https://login.example.org/realms/onto",
    "subjects": ["replace-with-user-uuid"],
    "target": "postgres://warehouse/reporting/weekly",
    "env": {"WAREHOUSE_BUILD_DATABASE_URL": "postgres://writer:REPLACE@db.example.org/reports?sslmode=verify-full"}
  }
}
```

For MySQL use `mysql://warehouse/reporting/weekly` with the corresponding [writer URL](usage.md#publish-to-a-database). For [S3](usage.md#publish-to-s3), use a fixed location such as `s3://example/reports/weekly.parquet` and supply AWS credentials and region in `env`. The browser receives the destination and a revision fingerprint. Credentials remain on the host and inside the disposable writer.

### Pipeline operations

Open **Operations** in hosted Explorer. Select a project in the lineage tree
to see its input, all downstream projects and affected published workspaces.
A branch represents a saved project dependency. Managed builds appear as
individual projects for operators. Their internal datasets are visible in
**Plan**. Shared workspace readers cannot see the owner's operations or logs.

**Reload status** checks for new runs and alerts. The project list highlights
failed or blocked runs, stale inputs, source age limits and schedules more
than ten minutes overdue. Alerts appear in Explorer when you load the list
or reload status. No email or webhook is sent.

For a connected snapshot or a transform, set **Maximum age** to a number of
hours from 1 to 8760. Zero disables the limit. Onto measures time since it
read the original source. Recalculating a saved snapshot does not make
its source newer. An upstream system may have last changed earlier.

History shows the last 20 refreshes or managed builds for your account,
including the UTC completion time, trigger, outcome and duration. Runs
before the upgrade have no duration. The panel suggests what to check for
each failure category. Raw source errors and credentials stay out of the
run history. Downloading an individual file does not refresh a project.

### Refresh automatically

Connected and SQL projects start in **Manual** mode. Select **Hourly** or
**Daily** to schedule replacements. Explorer shows the next due time in
UTC. The host checks every five minutes. For each enabled account, it runs
due inputs before due dependents. Each project keeps its own schedule.
Schedule the upstream projects too if you need them to refresh.

A pipeline over a live connection reads current rows on each run. A scheduled
calculation over a snapshot waits if its input has a freshness warning or has
reached its age limit. **Blocked by input** keeps the previous output. Refresh
the source and recalculate any intermediate snapshots in order.

Scheduled snapshot failures and blocked runs get one retry at the first
check at least five minutes later. The regular schedule stays in place.
Changing the schedule or finishing a manual refresh cancels that retry.
Managed builds may have written to external targets before failing, so
inspect them before trying again. They receive no extra automatic retry.

Choose **Refresh** to fetch source data or **Recalculate** to run a saved
query. A manual calculation can use the previous snapshot even when the
input has a warning. Review the downstream impact before replacing data.
Owners and workspace readers see warnings when an upstream refresh fails
or a newer input is available. Failed checks keep the last successful snapshot.

If a project database is unavailable, the scheduler logs its owner hash and
error class in `journalctl -u onto-projects-refresh.service` and continues
with other accounts.
Choose **Manual** to stop future runs. Removing a connection blocks new
source reads but leaves its saved snapshots available for SQL.

### Connect data in Explorer

Choose **Connect data** and select **Public PostgreSQL** or **Public MySQL**.
Enter the database hostname, port and database name. For PostgreSQL, specify
the schema too. Public connections require a DNS hostname with a public IPv4
address and a trusted TLS certificate matching that name. You can connect
directly without approval. For private databases and file directories, select
a destination your operator has approved. Ordinary uploads still create snapshots.

1. Check the displayed destination before entering your database username and
   password. Use a read-only account. File directories need no password.
2. Choose **Test and discover**. Onto runs native discovery and shows supported
   datasets, their keys, fields and detected identifiers. Discovery can skip
   unsupported types and tables without suitable keys.
3. Preview up to five rows. Detected identifiers are omitted. Check other
   fields for sensitive data yourself.
4. Select up to 30 datasets, enter a name and choose **Create live project**.
   Open the project to query current data or join the selected tables.
5. Use **Workspaces** to publish selected fields, tenant filters and members.
   Members query through the owner's connection. They cannot retrieve the
   password or browse the rest of the source.

**Update password** tests a replacement for the same database user. To change
the destination, user or registered datasets, create a new project and review
its workspaces. **Delete** removes the saved connection and published views.
Source records and previous server backups are unaffected.

Live projects created here use the same worker limits as managed live projects.
They do not accept user-supplied YAML, writes, build credentials or scheduled
builds. Use a [managed project](#live-engine-projects) for those operations.
For live S3 and Google Sheets choose an approved alias in **Connect data**. The host supplies credentials. Select **Test and discover** and preview the configured fields before registering. For a private copy instead, use [snapshot import](#import-from-a-connection).

#### Configure live S3 and Google Sheets

Set up the [connection encryption key](#enable-public-database-connections) first. Add an entry to the private [target registry](#approve-private-destinations) with the same fields as an [S3 or Sheets connection](#register-a-connection), plus the exact `issuer`. Include the key in `fields`. Use `identifiers` for a list of sensitive field names. For Sheets use the exact tab name as the object. For S3 use a credential-free location because exported pipeline definitions include it. Only grant read access to the intended data. A credential or target change requires registering the live project again. Removing a grant stops new reads, leaving previously saved copies intact.

#### Enable public database connections

Enable private projects on the Compose host first. For database connections
install `iproute2` and `python3-cryptography` on the Linux host. Create a Fernet key
once as root and store a separate protected recovery copy. Losing it requires
registering database projects again. Keep the key separate from project
database backups.

```sh
cd /opt/onto
umask 077
python3 -c 'from cryptography.fernet import Fernet; open("private/connections.key","xb").write(Fernet.generate_key())'
```

Public workers run with Docker networking disabled. For every worker the host
resolves the hostname, rejects private, special or mixed answers and requires
the chosen IPv4 route to use the default gateway. The worker reaches a single
numeric address and port through a temporary socket. TLS passes through the
relay and the database driver verifies the original hostname. IPv6-only
destinations, literal IPs and hosts without a default gateway are unsupported.
Allow outbound database traffic from the Compose host and restrict access to
trusted Explorer users. Saved public connections remain usable without an
entry in the private registry.

#### Approve private destinations

For a file directory, prepare the directory on the Compose host.

```sh
cd /opt/onto
install -d -m700 inputs
install -d -m755 inputs/inventory
```

Place only approved CSV, JSON or Parquet files readable by UID 65534 in
`inputs/inventory`. Keep the directory operator-owned without symlinks or
nested mounts. Every approved owner can discover all its supported files.

Add entries to `/opt/onto/private/targets.json` (root, mode 0600). Replace
the issuer and immutable Keycloak subject IDs. Keep database passwords out of the registry. Protect cloud credentials and backups as secrets.

```json
{
  "sales": {
    "kind": "postgres",
    "issuer": "https://login.example.org/realms/onto",
    "subjects": ["11111111-2222-3333-4444-555555555555"],
    "host": "warehouse.example.org",
    "port": 5432,
    "database": "warehouse",
    "schema": "public"
  },
  "inventory": {
    "kind": "files",
    "issuer": "https://login.example.org/realms/onto",
    "subjects": ["11111111-2222-3333-4444-555555555555"]
  }
}
```

For MySQL use `mysql`, port 3306 and the same name for database and schema.
Use verified TLS with a trusted server certificate. Restrict worker network
egress to the approved database hosts and ports. Directory workers run
without network access. Keep request body logging disabled. Credentials are
encrypted in the owner's SQLite database and supplied to workers over stdin.
The host operator controls the decryption key.

Remove a subject to block further reads by that owner and their workspace
members. Avoid reusing directory aliases for unrelated data. Database
credentials are bound to the original destination, owner and project.

### Live engine projects

Use a live project when a query must join current sources or a build must
publish to a configured destination. Explorer runs the native project on
demand without importing an 8 MiB snapshot. Existing uploads and snapshot
connections keep their current behavior.

Install a trusted local Onto project on the Explorer host. Use a separate
project per tenant. This runs local purpose policies and local edits, without
the shared service's `security:` tenant enforcement or approval workflow.
Only host operators can install definitions, credentials and destinations.

```sh
cd /opt/onto
install -d -m700 engines
install -d -m755 engines/sales
install -m644 /path/to/sales/ontology.yaml engines/sales/
install -d -o 65534 -g 65534 -m700 engines/sales/.onto engines/sales/output
```

Copy the project's SQL, test files and local inputs alongside the ontology.
Use relative paths readable by UID 65534. The worker mounts this directory
read-only at `/engine`, with writable state in `.onto` and, during builds,
writable local targets under `output/`. Keep definitions root-owned. Avoid
symlinks and nested mounts. Back up state using SQLite's backup API and
include project files, outputs and the protected registry in recovery plans.

Add an entry to `/opt/onto/private/engines.json` (root, mode 0600). Replace
the issuer and subject with the exact issuer and immutable Keycloak user ID.
The purpose must exist in the project.

```json
{
  "sales": {
    "issuer": "https://login.example.org/realms/onto",
    "grants": {
      "11111111-2222-3333-4444-555555555555": {
        "purpose": "analyst",
        "correct": true,
        "operate": true
      }
    },
    "network": false,
    "env": {},
    "build_env": {}
  }
}
```

Start with just a purpose for readers. Grants are checked on every request.
For remote sources, restrict Docker bridge egress to approved services before
enabling `network`. Supply read credentials through `env`. Keep destination
credentials in `build_env`, passed only to Plan and Build. Use distinct
least-privilege accounts and keep secrets out of project files and reports.

Open **Managed engine · sales** in Explorer. Query across datasets or open a row.
With `correct`, users can submit permitted actions with a reason after
reviewing the change. The UI confirmation submits the action directly.
Corrections persist in the project edit store and leave source rows intact.

Grant `"history": true` separately to trusted operators who may inspect the
entire project's edit log. **Edit history** can disclose values and reasons
outside the current read purpose. **Source conflicts** uses the assigned
purpose. On unified records use **Identity history** to inspect prior decisions
and the field source controls to trace contributing records. Reports stop at
32,000 characters. Use the native CLI for complete text reports.

Grant `operate` only to trusted operators. Builds process the full project
across all configured targets independently of the operator's read purpose.

- **Plan** runs `onto build --plan` to inspect dependencies and destinations.
- **Test** runs configured policy tests, transform tests and configured metric tests.
- **Build** runs configured policy tests and `onto build --all --verify`.
  Configure incremental builds and local, SQL or S3 targets in the native
  project. A failure can leave earlier targets published. Inspect destinations
  before retrying.
- Choose manual, hourly or daily builds with the project refresh timer.
  Disable an existing schedule before assigning it to another operator.

Each request has one CPU, 768 MiB of memory, 96 MiB of temporary storage,
40 seconds and a 2 MiB response cap. Live reads also use bounded MCP limits.
Filter large queries and run longer builds outside Explorer.

### Review native projects in Explorer

Set each permission below to `true` on the individual managed grant. Open
**Activity and diagnostics** beside the project unless indicated otherwise.

| Grant | Workflow |
|---|---|
| `compare` | **Compare purposes** takes two declared purpose names. It can disclose access rules across the project. |
| `discover` | **Suggest links** scans the assigned purpose. Verify suggestions before changing the model. |
| `monitor` | **Refresh quality** shows current measurements and eligible observation IDs. **Check schema drift** compares live sources with a named schema. |
| `baseline` | **Save schema** creates a new name under `.onto`. **Approve baseline** requires an object and a current observation ID. These operations affect the whole project. |
| `match` | Open a unified view and choose **Reconcile records**. The assigned purpose must also be a reviewer. [Preview the evidence](usage.md#reconcile-records-across-sources), acknowledge competing matches and confirm within two minutes. A new preview replaces the previous one for that account and project. |
| `inspect` | **Export tenant inspection** downloads the [sensitive HTML report](#inspect-a-shared-project) for a fixed assignment. |

For inspection, use a dedicated managed entry containing a copy of the
shared ontology. Set `dataset` and `inspect_env` on that entry, including
a read-only `DATABASE_URL` for the shared store in `inspect_env`. Set
`tenant` alongside `inspect` on the individual grant. Configure restricted
network access to the store. The browser cannot choose the scope or credentials.
The report must fit the 2 MiB response limit after encoding.

### Register a connection

On the Compose host, create `/opt/onto/private/sources.json` as a root-owned
regular file with mode `0600`. Keep it outside the repository. Each alias
identifies one source and a list of authorized Keycloak subjects. Give each
connection a dedicated read-only identity. An authorized account can import
every row of the selected fields and share the resulting data. Restrict
the source itself when different accounts need different rows.

```json
{
  "sales": {
    "kind": "postgres",
    "subjects": ["replace-with-user-uuid"],
    "url": "postgres://reader:REPLACE@db.example.org/shop?sslmode=verify-full",
    "schema": "public",
    "object": "orders",
    "key": "id",
    "fields": ["id", "region", "amount"]
  }
}
```

Use short aliases with letters, digits, underscores or hyphens. Keep
`subjects`, `object`, `key` and `fields` for every kind. Include the key
in the field list. Use simple identifiers and keep aliases stable across
credential rotations. Assign a fresh alias when changing the underlying data.

- **postgres** requires a PostgreSQL URL using `sslmode=verify-full`.
  For a private CA, set `ca` to the PEM contents and add
  `&sslrootcert=/tmp/source-ca.pem` to the URL.
- **mysql** uses `mysql://reader:REPLACE@db.example.org/shop` with
  `schema` set to `shop`. The reader checks TLS identity and direct SELECT
  grants. For a private CA, use `ca` and `?ssl-ca=/tmp/source-ca.pem`.
- **sheets** uses `spreadsheet` for the document ID, `object` for the tab
  and `account` for the Google service account JSON object. Share the
  document with that account as a viewer. Hidden rows and columns count.
- **s3** uses `url` such as `s3://my-bucket/orders.parquet`,
  `AWS_REGION`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY` and optionally
  `AWS_SESSION_TOKEN`. Use `format` set to `json` for a JSON folder.

For snapshot connections, only the import worker uses the Docker bridge network. It receives a single
configured connection over stdin and runs a fixed projection. Browser SQL
and uploaded files never enter this worker. Limit network egress to the
approved services. Protect backups containing the registry as credentials.

### Publish a project workspace

A project owns the uploaded files and discovered objects. A workspace
selects the rows, fields and relationships members can read. You can
publish up to ten workspaces per project. Publishing leaves your private
view unchanged.

1. Choose **Workspaces** beside your own project. Enter a workspace name,
   a purpose such as `sales` and existing usernames separated by commas.
   The purpose names the access rules you select here. It does not inherit
   grants from other projects. Include your own username to open the
   published view yourself.
2. Select fields. Include the key of each object you want to share.
   Leave an object unchecked to exclude it. Mark additional sensitive
   fields as identifiers to require a reason. Detected tags stay in force.
3. Choose **Add relationship** to link a readable field such as
   `Orders.buyer_id` to the key of `Buyers`. Give the link a name such
   as `buyer`. Open **Workspace relationship map** to see the selected
   objects and named links. Select an object to edit its fields or a link
   to edit its definition. Check that the keys refer to the intended rows.
4. To limit access to one tenant, enter a column and value such as
   `region` and `east`. Every included object must have the column.
   The filter applies independently to each object, even when the column
   is hidden. **Leaving both blank shares all rows of the selected objects.**
5. Optionally [add data quality rules](#check-workspace-data-quality).
   Select **Validate draft** to test the model, permissions and checks
   against the current data. This leaves access unchanged. Account lookup
   happens when you publish.
6. Review the fields and members. For an existing workspace, check the
   additions and removals, especially removed identifier tags, quality
   checks or tenant filters. Select **Publish workspace**.
   Members can reload Explorer and open the shared view. They cannot
   change the model, grant access or delete the project.

Reopen the editor and choose an existing workspace to change the model
or remove members. Publish again to apply your changes. **Unpublish**
revokes everyone's access to that view. Deleting the project also removes
its workspaces. Each new read checks membership against the account's
immutable ID. Revocation cannot recall results already received.

The service uses the configured Keycloak directory to resolve usernames.
Each agent needs a separate project grant. The administrator-managed shared MCP
service continues to use its own assignments.

#### Check workspace data quality

In **Workspaces**, select **Add quality rule**. Choose a readable field
that does not require justification. The checks use the workspace purpose
and tenant filter, so each workspace tests the rows it shares.

| Rule | What fails |
|---|---|
| Required | A null, empty string or string containing only spaces |
| Unique | A repeated non-null value within the visible rows |
| Nonnegative number | A missing value, failed numeric conversion or value below zero |

For example, mark `Orders.amount` as **Nonnegative number** and add
**Required** and **Unique** to `Orders.reference`. Choose **Validate draft**
before publishing. Use up to twelve rules with simple object and field names.
Use a [reference check](#verify-a-workspace-total-before-publishing) when a
delivery must include a particular total. Field rules alone allow zero rows.

Publication and snapshot refresh both rerun the checks. A failure keeps
the previous snapshot for all workspaces on the project. For live data the
checks run at validation and publication. Subsequent source changes can
affect reads immediately. Use [native quality checks](usage.md#check-data-quality)
for anomaly baselines and scheduled observations.

### Inspect activity and recover managed edits

Open **Activity and diagnostics** on a project. **My activity** shows up to
100 recent operations on that project for your identity, newest first in UTC.
Agent reads include the client ID. The host retains up to 10,000 operations
per account across projects. This list records operation names, omits SQL and
record values and excludes requests rejected before logging. Use the native
audit store for identifier evidence.

Operators can grant these permissions independently in the user's
[managed project grant](#live-engine-projects). They apply to the entire
installed project. Grant them only to trusted operators.

| Grant | Explorer control | Effect |
|---|---|---|
| `"diagnose": true` | Check connections | Runs `onto doctor --connect` with project read credentials. This contacts configured sources. |
| `"audit": true` | Identifier audit | Runs `onto audit`. The report can disclose identities, fields and justifications across users. |
| `"recover": true` | Verify edits | Checks that current edits agree with recorded history. |
| `"recover": true` | Rebuild current edits | Reconstructs the current projection from edit history and verifies it in the native store. |

Reports show the first 32,000 characters. For a failed verification,
check the database connection and inspect the store on the host first.
Pause writers and take a consistent backup. If repair is appropriate,
select **Rebuild current edits**, type the exact project ID and verify again
before reopening access. A rebuild cannot recover lost history. Use the
[shared service procedures](#inspect-a-shared-project) for tenant records.

### Connect an agent to a hosted project

Use this opt-in endpoint for **read-only** access to one uploaded, live,
managed or published project. For a restricted view grant the published
workspace ID to a member. An owner project ID exposes the owner's view.

1. Register a dedicated OAuth client with the configured issuer. Issue a
   bearer token with `onto:use`, the configured Onto resource audience,
   and the subject that can already open the project. Keep the Explorer
   browser client separate. Use a client ID with letters, digits, underscores
   or hyphens, up to 64 characters.
2. Copy the exact project ID from **Activity and diagnostics**. On the host
   create `/opt/onto/private/project-clients.json` (root, mode `0600`).
   Each client ID maps to a list of grants. Replace all example values.

```json
{
  "reporting": [{
    "issuer": "https://login.example.org/realms/onto",
    "subject": "immutable-user-id",
    "project": "shared-0123456789abcdef0123456789abcdef"
  }]
}
```

3. Set `ONTO_PROJECT_MCP=1` alongside the private projects configuration
   and recreate the Explorer gateway. Forward the project URL through
   the HTTPS proxy with its Authorization header. Exclude credentials
   and request bodies from access logs.
4. Configure a stateless Streamable HTTP client with the URL shown in
   Explorer, substituting the registered client ID for `CLIENT_ID`.
   For example, use
   `https://onto.example.org/explore/project-mcp/reporting/shared-0123456789abcdef0123456789abcdef`.
   Send the bearer token on every POST. Browser cookies cannot authorize
   this endpoint. Initialize and [discover tools](mcp-tools.md#discover-your-tools).

The project endpoint exposes `describe`, `get` and `query` only. Use
`tools/list` for callable tools even if the model describes additional actions.
The host checks the token, grant and current project access on each request.
Remove a grant to prevent subsequent requests. For purpose-scoped agent
actions and activity journals, use the [shared MCP service](#named-workspaces).

### Enable private projects on a host

Start with the [console deployment](#enable-the-console-on-a-compose-host).
Keep uploads disabled until the operator has configured storage, quotas
and backups. Enabling uploads allows every signed-in Explorer account with
a valid Onto token to store files. Keep account creation restricted.

Run these commands as root from the matching source release on the Linux
Compose host. The worker image uses the locally built `onto:1.47.0` engine.
Rebuild the worker when upgrading the engine.

```sh
install -d -m700 /opt/onto/projects
install -m644 deploy/explorer/{admin,users,projects,workspaces,sources,refresh,engines,connected,public_db,relay,pipelines,operations}.py /opt/onto/admin/
install -m644 deploy/explorer/onto-projects* /etc/systemd/system/
docker build -f deploy/explorer/Project.Dockerfile -t onto-project:1.47.0 deploy/explorer
systemctl daemon-reload
systemctl enable --now onto-projects.socket onto-projects-refresh.timer
```

Set `ONTO_PROJECTS=1` in the Explorer Compose environment and rebuild Explorer
with the console override. The proxy must accept 12 MiB JSON requests at
`/explore/projects` to allow for base64 encoding. Disable body logging.

The socket service verifies the access token on every operation and selects
a private SQLite file using the issuer and immutable user ID. The host
checks workspace memberships across these files when listing or opening shared views. Back up
`/opt/onto/projects` using SQLite's backup API and restrict access to host
operators. Each database stores the source files, ontology and up to 10,000
successful operations with project ID and timestamp. The activity log excludes SQL text,
results and reasons. Backups include saved SQL recipes and their results. The snapshot worker's local edit store is temporary. The shared
service's PostgreSQL audit covers shared workspaces only.

The host passes one project's input to each disposable worker over stdin.
Snapshot discovery and query workers have no network, host mounts or OAuth credentials. Each gets one CPU,
768 MiB memory, 96 MiB temporary space and a 40-second timeout. A compressed
file can exceed those limits after expansion. Split large files before import.
