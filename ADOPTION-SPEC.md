# Onto v0.7.0 — Adoption and trust

**Draft for review · 21 December 2026**

A developer trying Onto should be able to request a refund, explain why it needs finance approval, make the decision and trace the result in **under five minutes**. An operator evaluating the same workflow should be able to inspect a shared project and reproduce the deployment with their own identity provider.

This milestone builds on [shared security](SECURITY-SPEC.md), [human review](APPROVALS-SPEC.md) and [sandbox execution](EXECUTION-SPEC.md). All commands and artifacts introduced below are proposed.

## 1. Try the workflow offline

```sh
brew install datashaman/tap/onto
onto demo --interactive
```

Start the clock at command launch on an installed binary. Require only a terminal. Bundle the scenario with both release binaries. No account, model, browser, Docker, network, local project or database service is required. Preserve the existing noninteractive `onto demo` output, exit codes and isolation.

Show **Simulation · synthetic data · no money moves** at startup and on the receipt. The user plays two roles in one process. Label the scripted agent and simulated reviewer at each step. Explain that a shared deployment authenticates two separate people.

| Step | Visible evidence |
|---|---|
| Investigate | Support sees a synthetic duplicate charge with $800.00 captured and $0.00 refunded. A private customer field is denied. Explain the missing grant without printing its value. |
| Preview | Show the equivalent `preview_Refund` request for 60,000 USD cents, the reason, remaining balance and finance rule. Above 50,000 cents requires review. No intent or provider call yet. |
| Request | Ask before submitting. Show `act_Refund`, one approval ID and `pending`. Support cannot approve its own request. No refund has occurred. |
| Decide | As finance, show the same charge, amount, reason and requester. Offer explicit approve, reject or quit. An empty answer never approves. |
| Recover | On approval, simulate a lost response after the fake provider records one refund. Show `pending_reconciliation` and let finance reconcile the original ID. Match its marker, show `refunded` and one receipt. On rejection show `rejected` and zero provider writes. |
| Inspect | Print the timeline for that ID, decision, final status and provider write count. Explain why retrying with a fresh key would be unsafe. Show the next command for inspecting a shared project. |

Use the real policy evaluation, amount checks and approval threshold from the bundled example. Simulate identity, storage and provider responses in memory. Derive the timeline and counts from actual scenario events. Keep simulation code unreachable from `serve`, MCP and ordinary approvals. Check the same transitions against the existing PostgreSQL and HTTPS fixture suite to catch drift.

Ignore project, database, OAuth, Stripe, fixture, proxy and lineage settings. Leave the working directory untouched. Invalid input repeats the prompt. Quit or EOF ends the scenario without advancing it, clearly reporting any unresolved simulated outcome. A noninteractive invocation fails promptly with a hint to use `onto demo`. Completed approval and rejection paths exit zero. Failed invariants exit nonzero.

## 2. Inspect a shared project

```sh
onto inspect refunds north --output review.html
```

Run on the trusted operator host with the shared project and read-only access to its edit database. Open the resulting self-contained HTML in a browser. Regenerate to refresh. Display the dataset, tenant, generation time in UTC and policy file digest prominently. Label permissions as calculated from the local file. Never claim that the running service has activated that revision.

| View | Contract |
|---|---|
| Permissions | Group fields by purpose and object. Reuse `onto explain` decisions and matching grants. Show justification requirements, presence of row filters, permitted actions, reviewer purpose and mandatory refund threshold. Distinguish a grant from authorization for a particular row. |
| Review queue | Separate pending reviews from unsettled executions. Show approval ID, action, state, creation time and deadline. Flag elapsed deadlines without changing stored state. Point to `onto approvals show` for authorized details. |
| Activity | Show chronological events with UTC time, operation, outcome and available request, approval and receipt IDs. Link queue entries to events by approval ID. Provide the equivalent scoped `onto audit` command for a full trace. |

Use native headings, tables, anchors and expandable sections. Support keyboard navigation, narrow screens, text status labels and explicit empty states. No JavaScript, external assets, telemetry, listener, automatic browser launch or mutation controls. A proposed `onto demo --interactive --output demo.html` uses the same renderer on synthetic state, visibly labeled as a simulation. An explicit output path is the only demo file write.

- Reuse the operator dataset and nonblank tenant checks. Additionally require the tenant to appear in the project assignments. Restrict permissions to purposes assigned in that tenant. Filter every database query by both dataset and tenant in one read-only snapshot. Never run migrations, query source records, contact providers or update expiry on inspection.
- Show at most the newest 100 entries per queue and the newest 100 audit events. Show totals and truncation. If a trace falls outside the window, say so. A missing event never establishes that an operation did not happen.
- Render only the fields described above. Omit raw context, subjects, record keys, values, reasons, SQL, credentials, provider references and retry keys. Escape all dynamic text. Use restrictive content security policy and no remote resources. Treat the report as sensitive operator material.
- Refuse existing paths and symlinks. Create an owner-only file without overwriting another file, remove incomplete output on errors and return nonzero. A failed read must never look like an empty queue.

## 3. Deploy the shared service

Ship a versioned Dockerfile, a Compose example and an operator runbook alongside the tagged source. The first kit targets Linux x86-64. Build locally from the checkout with the locked dependencies and a non-root runtime. Document the exact build, configuration, start, probe, reload, backup, restore and upgrade commands. Keep the native macOS and Linux archives and Homebrew flow unchanged.

```sh
docker compose -f deploy/compose.yaml config --quiet
docker compose -f deploy/compose.yaml up --build -d
docker compose -f deploy/compose.yaml ps
```

These commands assume the documented configuration and secrets are already provisioned. Include a sample project and synthetic seed data, separate source and edit databases with distinct roles, persistent storage and an HTTPS reverse proxy. Require operator-supplied certificates, OAuth settings and assignments. Start with shared edits so Stripe credentials are optional. Document enabling the dedicated refund project separately.

Keep `onto serve` bound to loopback. Have the proxy share the Onto network namespace. Declare only the proxy HTTPS port on the Onto service and bind it to host loopback. Keep PostgreSQL and the backend port private. Forward the existing MCP, discovery and reviewer routes with their required headers. Disable caching and sensitive request logging. Mount the project directory read-only so atomic replacements remain visible. Supply secrets at runtime, outside the image, repository and rendered Compose output.

Add two private, unauthenticated GET probes to the backend only. Return an empty body and disable caching. Never forward probes through the proxy.

- `/livez` returns 200 while the HTTP process can answer, including after a rejected reload.
- `/readyz` returns 200 only with an active policy accepting requests and a successful bounded edit database check. Return 503 while unavailable, draining or after failed reload. Before binding, connection refusal also means unready. No source queries, token introspection or payment calls. Readiness does not certify upstream availability.

Use readiness for Compose health. Document how to diagnose an unhealthy service, restore a valid policy and verify recovery. Rehearse a v0.6.0 upgrade with pending and unsettled requests. Drain old writers, preserve the database and policy bytes, and verify the original IDs after restart. Never restore stale state over unresolved provider operations.

## 4. Verify against a real Stripe sandbox

Provide an opt-in operator checklist using the [sandbox project](EXECUTION-SPEC.md#configure-a-sandbox) and the release candidate binary. Keep the deterministic fixture in normal CI. Never put account credentials in CI, command arguments, evidence or agent sessions.

1. Use a dedicated test account, a server-only test key and two fresh captured USD test charges with matching scope metadata and read-only source rows. Verify test mode and balances before proceeding. Stop on any mismatch.
2. Submit a 50,000-cent refund on the first charge under the example rule. Verify immediate execution. Replay the identical request and confirm the same outcome and one provider refund.
3. Request 60,000 cents on the second charge. Verify no provider write before decision. Reject it and verify zero refunds on that charge. Submit a fresh intent after rereading the charge and have a distinct finance reviewer approve it.
4. Compare provider records, Onto status, receipts and scoped audit history. Require two successful refunds totaling 110,000 cents across the two charges, one rejected intent and no duplicates. If uncertain, stop new submissions and follow [operator recovery](EXECUTION-SPEC.md#operator-recovery). Keep lost-response injection confined to the fixture.
5. Record candidate SHA, date, platform, counts and pass, fail or skipped in the release checklist. Keep identifiers and receipts private. Missing credentials mean **unverified**. Require a recorded pass before claiming real sandbox validation. No live keys or live charges.

## Acceptance and release evidence

| Check | Required evidence |
|---|---|
| First use | A developer unfamiliar with the project completes the approved path without coaching in under five minutes and can identify the threshold, reviewer and confirmed outcome. Record elapsed time separately from installation. |
| CLI | Run both packaged binaries through a pseudo-terminal for approval, rejection, quit, EOF and invalid input. Exercise hostile environment settings and an unwritable working directory. Assert no external traffic, no implicit files and exact provider counts. Preserve the plain demo smoke test. |
| Inspector | Compare field decisions and traces with CLI output. Seed identical record keys across tenants and datasets, hostile HTML, secrets, expired reviews and more than 100 events. Verify isolation, redaction, limits, safe output and zero writes under a read-only database role. Check keyboard navigation and offline rendering manually. |
| Deployment | On a clean Linux runner build the Compose kit using disposable TLS and OAuth fixtures. Exercise authenticated MCP and reviewer operations through HTTPS, reject invalid tokens, verify port isolation, interrupt the edit database, fail and recover a reload, then restart with persisted state. Tear down only test volumes. |
| Regression | Keep existing Rust, policy, release and shared-service suites green, including the seven-intent refund scenario. Report manual usability and real sandbox results separately from CI. |

Deliver the terminal scenario first, then the shared report and its demo output, then the deployment kit. Run sandbox validation once the candidate and operator account are available. No hosted service, browser-based approvals, live payments, additional providers, public image registry or background reconciliation in this milestone.
