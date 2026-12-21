# Onto v0.9.0 — Production readiness

**Draft for review · 21 December 2026**

An operator sees a slow query, a reviewer loses a response and a deployment begins while work is in flight. The operator should be able to identify the bottleneck, stop the service safely and establish what committed without reading customer data or issuing a duplicate action.

Target one `onto serve` process behind the existing HTTPS proxy with a dedicated PostgreSQL edit store. Keep local CLI and stdio behavior, existing policy files, tool schemas, retry keys and audit history compatible. The following settings and interfaces are proposals. Performance targets below are acceptance criteria, not measured results.

## 1. Trace one request without exposing its contents

Preserve the server-generated `Onto-Request-Id` UUID across the HTTP response, operational events and existing audit context. Ignore caller-supplied IDs for this purpose. Generate it before admission for MCP and approval requests, including refusals. An operator with authorized dataset and tenant context can investigate with `onto audit <dataset> <tenant> <request-id>`. Requests refused before authentication may have no tenant-scoped record.

Emit one JSON object per line on stderr for startup, activation, reload failure, drain, shutdown and request completion. Keep stdout clean. Preserve the existing startup address and lifecycle messages in a fixed message field so supervisors can detect readiness and reloads. Use UTC timestamps and monotonic durations. Record completion after response delivery or disconnect where observable. Distinguish the business outcome from delivery.

```json
{"time":"2026-12-21T12:00:00Z","event":"request","request_id":"c0709c18-08b3-43cd-9598-42a91d7a7842","operation":"query","status":200,"outcome":"limit","reason":"result_rows","duration_ms":184,"delivery":"sent"}
```

Use fixed operation classes for authentication, session, discovery, describe, query, get, preview, action, status, review, recovery and unknown. Include elapsed authentication, execution and audit times when measured. Count an MCP error carried by HTTP 200 as an error. A pending decision or reconciliation is a distinct outcome. A disconnected client does not determine the outcome of a write.

Never log tokens, session IDs, subjects, tenant or dataset names, SQL, tool arguments, record keys, amounts, reasons supplied by users, source locations, provider references, raw errors or returned data. Keep diagnostic reason codes on an allowlist. Retain the existing private audit ledger and its fail-closed behavior. Operational logging must not hold database transactions open or substitute for a required audit commit.

### Private metrics

Serve Prometheus text on loopback `GET /metrics` with `Cache-Control: no-store`. Keep it outside the proxy allowlist alongside `/livez` and `/readyz`. Scraping performs no database, OAuth, source or provider calls. Do not count probes or scrapes as business requests.

| Series | Meaning |
|---|---|
| `onto_requests_total{operation,outcome}` | Completed requests, including admission refusals |
| `onto_request_duration_seconds{operation}` | Histogram with buckets 0.01, 0.05, 0.1, 0.25, 0.5, 1, 2, 5, 10, 30 and +Inf, plus sum and count |
| `onto_requests_in_flight` | Admitted work still consuming a permit |
| `onto_limit_rejections_total{reason}` | Fixed reasons for concurrency, deadline, memory, result rows and result bytes |
| `onto_reload_total{outcome}` | Successful and failed activations after startup |
| `onto_ready` | Whether the process is accepting work with an active policy. Use the readiness probe to check database health too. |

Use request outcomes `success`, `denied`, `error`, `limit`, `pending`, `unavailable` and `unknown`. Use reload outcomes `success` and `failure`. Use the four execution reason codes below plus `concurrency` for admission. Counters reset on restart. No request IDs, arbitrary tool names, policy revisions or identity values in labels. Document example queries for error rate, p95 duration and saturation, plus how to correlate a request with the ledger. A collector, hosted dashboard and distributed tracing backend are outside this release.

## 2. Bound shared work

Retain the existing 128 connection ceiling, 1 MiB request body limit, 10-second header and body timeouts, 10,000 sessions and one-hour session lifetime. Keep the existing OAuth, provider and readiness timeouts. Add these service settings, read once at startup.

| Variable | Default | Accepted range | Scope |
|---|---:|---:|---|
| `ONTO_MAX_IN_FLIGHT` | 8 | 1–120 | Concurrent MCP and reviewer operations combined |
| `ONTO_QUERY_TIMEOUT_MS` | 15000 | 100–120000 | Read and preview execution, including source access and serialization |
| `ONTO_QUERY_MEMORY_MIB` | 256 | 16–4096 | Shared DataFusion execution pool across all service contexts |
| `ONTO_MAX_RESULT_ROWS` | 1000 | 1–100000 | Final rows of a query |
| `ONTO_MAX_RESULT_BYTES` | 1048576 | 1024–16777216 | UTF-8 bytes of an encoded read or preview response body |
| `ONTO_SHUTDOWN_TIMEOUT_MS` | 30000 | 1000–300000 | Whole drain, including response delivery |

Accept decimal integers only. Reject invalid values before binding and name only the offending variable. Share parsing with offline `onto doctor`. Document defaults, units, migration impact and Compose overrides. Existing deployments returning large results must test their workload before upgrading. A policy reload never changes process budgets.

- **Admission.** Acquire capacity before expensive authentication or source work. Do not queue requests behind busy workers. Return HTTP 429, `Retry-After: 1` and a request ID when full. Log and count pre-admission refusals without calling providers or creating proposals. Preserve all required audits for admitted requests, including denials. Reserve capacity for private probes and shutdown even when work is saturated. Keep body, header and session protection independent of query budgets.
- **Execution.** Start the read deadline before planning or snapshot acquisition. Include query, get, describe, tool discovery and preview. Propagate the remaining budget into source fetches, lock waits and database statements. Cancel work on deadline or disconnect, release resources and keep charging any still-running task against capacity. A timer racing an uncancelled worker is insufficient. Audit failures still suppress data.
- **Memory.** Use one bounded execution pool across nested contexts, joins, sorts and aggregates. Bound materialization outside that pool too, including scoped caches, PostgreSQL batches, overlay reads and result formatting. Stream where possible and fail before retaining an over-budget batch. Never skip a tenant filter, drop edits or truncate source rows to satisfy a budget. Document allocations outside DataFusion accounting and set a separate container memory limit in the deployment example. A pool limit alone cannot guarantee process RSS.
- **Results.** Check the final query after SQL ordering, aggregation and user limits. Stop at the first excess row or byte. Exactly at either cap succeeds. Count escaping and the complete encoded envelope, including linked objects and metadata. Return no partial rows or misleading success. Do not rewrite SQL to change its meaning. Preserve existing mutation receipts, reviewer decisions and recovery responses even when the read limit is small.

For authenticated MCP tool calls use the existing error result with `isError: true`, a safe explanation and a stable reason in `_meta["onto/limit"]`. Use `deadline`, `memory`, `result_rows` or `result_bytes`. For oversized protocol discovery return a bounded JSON-RPC error with the same reason in error data. Keep errors small and independent of the rejected payload. Advise a narrower projection or explicit SQL limit for result errors. Never tell clients to repeat a mutation with a new retry key.

Do not wrap write dispatch, approval, cancellation or reconciliation in the read timeout. Preserve authorization, transaction and [provider recovery rules](execution.md#execution-and-recovery). Any resource failure before dispatch must prevent an external write. After dispatch, only verified provider state can establish success or failure.

## 3. Shut down and recover safely

| State | New business requests | Private endpoints |
|---|---|---|
| Serving | Normal admission | Liveness 200, readiness 200 only after the bounded edit database check |
| Reloading or blocked after failed reload | 503 | Liveness 200, readiness 503, metrics available |
| Draining after SIGTERM or SIGINT | 503 with request ID | Liveness 200, readiness 503, metrics available until exit |

On the first termination signal close admission atomically, stop accepting new decisions and start one monotonic drain deadline. Termination wins over SIGHUP. A late reload cannot reopen admission. Repeated signals never extend the deadline. Finish admitted operations, required audits and response writes where possible. Exit 0 after a clean drain. On expiry cancel remaining work, close connections and exit nonzero with a sanitized forced-shutdown event. Do not wait indefinitely for sockets, logging or background tasks. Configure Compose to allow at least five seconds beyond the application deadline before forced termination.

After restart invalidate old HTTP sessions. Preserve durable versions, retry bindings, approvals, receipts and unresolved reservations. No automatic dispatch on startup. Recover a lost edit reply by replaying the identical request. Inspect unsettled refunds by original ID before explicit reconciliation. An expired deadline, missing response or restart is never grounds for clearing a reservation.

Extend the [deployment runbook](../../deploy/README.md#reload-backup-and-upgrade) with a rehearsal from v0.8.0. Stop writers, preserve exact policy bytes and both stores, verify backups and restore into isolated databases with provider egress disabled. Compare scoped counts, versions, approval IDs, receipts and audit linkage. Verify pending and unsettled IDs survive upgrade and no new dispatch occurs. Document rollback compatibility before allowing an older binary to write. Never restore stale state over an unresolved external action.

## 4. Verify actual HTTP clients

Extend the [compatibility table](../../COMPATIBILITY.md) with separate rows for Claude Code and Codex over authenticated Streamable HTTP. Test the release candidate against a disposable HTTPS deployment with synthetic records and separate support and finance identities. Use each client's native MCP path. A raw HTTP harness remains useful regression evidence.

1. Discover permitted tools, read an allowed record and verify a hidden field and a cross-tenant record stay inaccessible.
2. Verify the client can use the returned record version, preview and submit one correction requiring finance review, and retain the approval ID. Confirm the source is unchanged while pending.
3. Decide using a separate finance terminal. Verify final status, one ledger edit and safe replay with the original key. Exercise a stale version and one bounded read error.
4. Reload the policy, reject the old session and reconnect. Verify a revoked grant is unavailable. Remove test registrations and revoke disposable credentials.

Record UTC date, commit, platform, client version, transport, authentication method and pass, fail, unsupported or untested per step. Include a sanitized reproduction for failures. Require a documented attempt for each client before release. A client limitation can ship with an explicit compatibility warning. Any authorization bypass, duplicate effect or false success blocks release. Keep tokens and transcripts private.

## 5. Publish reproducible performance evidence

Provide `python3 tests/benchmark.py --binary PATH --output FILE` with a deterministic generator and a `--smoke` option for CI. Run release binaries against the same isolated Linux x86-64 host, 4 vCPU and 8 GiB RAM, with a 1 GiB service container limit, PostgreSQL and a local HTTPS introspection fixture. Record OS, CPU, versions, commit, dataset seed, policy digest, budgets and exact invocation. Use two tenants with overlapping keys and 10,000 orders each. Include scoped reads, a derived aggregate, identifier masking and a small edit overlay. Never benchmark customer records or real providers.

Compare v0.8.0 and the candidate on the same host. Reset fixture state between runs. For each successful workload run 20 warmups then three runs of 200 measured operations at concurrency 1 and 8. Initialize sessions before timing. Measure HTTPS round trips including authentication and audit. Report p50, p95, p99, successful operations per second, error counts by class and peak service RSS. Keep raw machine-readable results and a short interpretation. Separate expected refusals from successful throughput. Exercise saturation against the candidate separately because v0.8.0 lacks the new admission controls.

| Workload | Correctness check |
|---|---|
| Get one order | Correct tenant, overlay and record version |
| Ordered 50-row query | Exact keys and masked fields |
| Aggregate by customer | Matches independently calculated tenant totals |
| Preview and submit reviewed edits | No effect on preview, one proposal per distinct intent, zero duplicate edits |
| Saturation and cancellation | Hold all permits, issue excess requests, cancel reads and verify a subsequent small query succeeds |

Use the median of three runs for comparison. Investigate a p95 increase above 20% or throughput drop above 15% for any successful workload. Publish the cause and explicit acceptance or fix it before release. Do not make noisy shared-runner timing a CI gate. CI runs a small deterministic correctness and output-format check. On the reference host require zero unexpected failures, zero cross-tenant rows, zero duplicate effects and no out-of-memory termination during a ten-minute mixed-load run.

## Release gates

- Seed sentinel values in credentials, identities, SQL, reason and source data. Parse log lines and scrape metrics across success, denial, errors and disconnects. Require zero sentinel leaks and bounded series counts under arbitrary request IDs and unknown tool names. Confirm the proxy returns 404 for all private endpoints.
- Exercise every setting at both bounds and outside them. Test exact row and encoded byte limits, multibyte text, linked gets, high-cardinality joins, large overlays and a stalled database. With two permits held, the third request must receive 429 within one second on the reference host. Probes must remain responsive. After cancellation require capacity recovery and a successful read within five seconds.
- Send termination signals during reads, reload, a locked edit, approval and a simulated refund with a dropped reply. Observe readiness 503 while draining. Verify clean exit or forced exit within the configured deadline plus two seconds. Restart and prove exactly one committed effect or a recoverable pending outcome. Test a hard process kill separately.
- Retain Rust, policy, CLI, shared-service, Compose, Action and release automation checks. Publish benchmark results, recovery rehearsal and client matrix against the same candidate. Carry forward the [manual checks](../../VALIDATION.md), including operator-only Stripe sandbox validation before v1.0. No live payment test is required.

Deliver instrumentation and the baseline benchmark first, then limits, shutdown and recovery, then client and performance evidence. Defer multi-instance coordination, per-tenant quotas, automatic retries, hosted monitoring, new connectors and live payments.
