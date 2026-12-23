# Onto v0.29.0 — Release hardening

**Draft for review · 23 December 2026**

An operator upgrading from v0.28.0 should be able to answer three questions.
Will my existing project work? Will my agent retain exactly its permissions?
Can I recover if the upgrade fails?

Use the existing release archives, test fixtures and operator guides. Fix
defects the checks uncover and add focused regression tests. Keep the CLI,
connectors, policy language, storage formats and release infrastructure
unchanged unless a demonstrated defect requires a change.

## 1. Release decision

Use v0.28.0 as the immediate upgrade and performance baseline. Keep older
compatibility checks where Onto already promises them. Test one clean
candidate commit. Record the source commit and binary SHA-256 separately
for each platform. An archive also has its own checksum.

| When | Required result |
|---|---|
| Before tagging | Main CI and both packaged builds pass on the candidate. The contract, upgrade, native-client and performance checks below pass. Rehearse installation with the candidate archives. |
| After publishing | Verify the tag, published archives, checksums, public tap and real installs. Record the result before announcing success. |
| Before v1.0.0 | Repeat these checks on the final candidate. Close outstanding manual checks, including the first-run timing and the existing operator-only sandbox exercise. |

Record **pass**, **fail** or **unverified** for each check in a short
versioned report linked from [validation](../validation.md). Include date,
platform, dependency or client versions, exact reproducible steps, expected
and observed results, and links to sanitized evidence. Missing prerequisites
mean unverified. A required unverified check blocks its milestone. Preserve
failed attempts and explain reruns. Recheck affected results after changes
and identify the commit each result covers.

Keep credentials, private paths, raw client transcripts, customer data and
database dumps out of published evidence. Use synthetic projects, disposable
credentials and isolated stores. No hosted dashboard or new reporting service.

## 2. Compatibility contract

Add one concise section to the [reference](../reference.md) describing the
proposed v1 guarantees. Exercise them now against v0.28.0. Distinguish
documented interfaces from implementation details.

| Surface | What an existing consumer can rely on |
|---|---|
| Project files | Existing valid ontology and policy test files load unchanged. Keys, types, grants, denials, identifier justifications and permitted actions keep their meanings. |
| CLI | Documented commands, flags, exit statuses, stdout and stderr roles, JSON field names, types and nullability remain compatible. Preserve leading zeroes, large integer keys and event cursor semantics. |
| MCP | Preserve transport support, tool names, required inputs, result shapes, purpose filtering, tenant isolation and confirmation or replay behavior for each supported mode. |
| Stored state | Upgrading preserves edits, audit history, snapshots, versions, reconciliation decisions, approvals and retry bindings within their documented scope. |

Consumers should tolerate additional optional response fields. A new
required input, changed meaning, expanded default access or lost history
is a breaking change. Human-readable formatting, help layout, internal
tables and opaque ID encoding may change. Already issued identifiers must
still resolve in their original scope. Never silently broaden a grant.

For v1.x, document deprecations and migration steps before removal in a
major release. A security fix may narrow unsafe behavior immediately.
Describe its impact and test the new denial. State explicit limits on
downgrades, mixed-version writers and experimental client APIs.

Run representative commands and MCP calls against both binaries using the
same synthetic inputs in independent stores. Assert behavior and parsed
fields rather than whole transcripts. Compare generated IDs by their
relationships, then check exact persisted IDs during upgrade. Include a
denied read, invalid edit, failed policy test and a successful correction.
Add deterministic contract assertions to existing CI suites.

## 3. Upgrade and recovery

Extend the [release tests](../../tests/release.py) with a repeatable
two-binary rehearsal. Accept explicit baseline and candidate paths. Verify
their provenance outside the fixture. Never download or run a binary named
by an untrusted project. Use a fresh fixture per store.

1. With v0.28.0, create a project, capture a snapshot, correct a value and
   record a source conflict decision. In the separate identity fixture,
   confirm a match, choose a conflicting field and reject another pair.
   Save expected reads, IDs, history, provenance and the event cursor.
2. Stop writers and follow [backup and restore](../usage.md#back-up-and-restore).
   Keep an untouched backup. Upgrade in place at the same project path
   and source bindings. Repeat with SQLite and PostgreSQL.
3. With the candidate, run policy tests, compare current and historical
   reads, verify exact decision IDs and resume after the saved cursor.
   Restart twice. Require no duplicate events or effects. Record one new
   correction and verify it once through history and the resumed feed.
4. Change matching evidence. Verify the stale identity is withheld until
   reviewed. Check a revoked grant immediately hides the corresponding
   data. Use live reconciliation reads for identities, which are outside
   snapshot replay.
5. Restore the untouched backup with the original binary and verify the
   original results. Preserve path-sensitive bindings in the isolated
   environment. Document how to account for writes made after backup.
   Never point an older writer at upgraded state.

For shared service, follow the [deployment rehearsal](../../deploy/README.md#reload-backup-and-upgrade)
with both databases and overlapping tenant keys. Include pending and
unsettled work, a committed receipt and a retried request. Verify scoped
audit records, no dispatch on startup, and no duplicate effect. Keep
external provider access disabled. Retain the existing historical snapshot
support window and identify which older fixtures were actually replayed.

## 4. Native clients

Refresh the [client matrix](../compatibility.md) using the candidate and
record exact Codex CLI and Claude Code versions. Run each client over
stdio, local authenticated HTTP and shared authenticated HTTP. Reuse
[the isolated client fixture](../../tests/clients.py) and its synthetic
issuer. Prefer direct native tool calls. Where a client only exposes
registration to the harness, use a documented manual client session.
Record any model or account requirement before attempting it.

| Mode | Required observations through each client |
|---|---|
| All three | Connect, discover only permitted tools, read a permitted value, verify a hidden field remains unavailable, reject a guessed action and reconnect successfully. |
| Stdio | Reject invalid input, submit one allowed correction and verify its persistence after restart. |
| Local HTTP | Preview without mutation, confirm once, repeat confirmation and verify one effect. Invalidate another preview with a competing edit. Reject the old token after restart. |
| Shared HTTP | Deny cross-tenant access, reject a stale version, submit for approval and verify no edit while pending. Use a separate reviewer, replay the request and verify one receipt and one edit. |

The v0.28.0 Codex local fixture previews a change and then calls the
direct action. Exercise the confirmation tool with the returned preview
ID in a separate case. Keep the direct-action check. The Claude Code
fixture currently stops at connection. Record tool results separately.

Check effects independently through operator history or scoped audit.
Record transport and operation separately. Client registration proves
connectivity only. A direct protocol fixture cannot establish that a
native client invoked a tool. Do not require personal accounts in CI.

## 5. Performance

Reuse [the benchmark procedure](../validation.md#shared-service-benchmark)
and [reference host](production.md#5-publish-reproducible-performance-evidence).
For this comparison replace the historical v0.8.0 baseline with v0.28.0.
Run both optimized binaries on the same isolated Linux host with identical
budgets, fixture version, normalized policy, seed and fresh databases.

- Keep CI on the deterministic smoke check. For release evidence use
  10,000 orders per tenant, four workloads, concurrency 1 and 8, 20 warmups
  and three samples of 200 operations per combination. Require all 24
  measured runs per binary. Reject incomplete or mismatched reports.
- Report p50, p95, p99, successful operations per second, errors and peak
  RSS. Compare median p95 and median throughput separately for each
  workload and concurrency. Flag p95 increases above 20% or throughput
  drops above 15% relative to v0.28.0. Test the comparison at the boundaries.
- Investigate flagged results. Fix and rerun, or publish the measured
  trade-off and explicit release-owner acceptance. Never average away a
  regression. Retain sanitized raw reports with the comparison.
- Exercise saturation, cancellation and recovery separately. During a
  ten-minute mixed run require zero unexpected failures, tenant leaks,
  duplicate effects or out-of-memory exits. These failures cannot be waived.

## 6. Installation and documentation

Rehearse clean archive installs on Apple silicon macOS and Linux x86-64
with the documented glibc floor. Verify each archive against its checksum
before extracting. Run from outside the checkout with a fresh home and no
project settings. Check `onto --help`, `onto init --help`, `onto demo` and
the [guided CSV walkthrough](first-run-usability.md#1-walkthrough).

Before tagging, test the formula against the candidate archives in a
disposable tap. After publication, verify both archive digests against the
tested artifacts and public formula. In separate clean environments run
`brew install datashaman/tap/onto` and upgrade an existing v0.28.0 install
with `brew update` and `brew upgrade onto`. Verify the resolved executable
and installed version, rerun the demo and reopen the existing project.
A successful formula update alone cannot establish installation success.

If publication checks fail, identify the affected platform, stop the
announcement and document recovery. Repair packaging or ship a patch
without moving a published tag. Verify the corrected installation again.

Update the README, usage, reference, client matrix and validation guide
where observed behavior differs. Keep historical results dated. Record
the first-time operator's elapsed time, platform and assistance separately
from automated runs. Carry any missing human timing forward explicitly.
The [Stripe sandbox check](../validation.md#operator-only-stripe-test)
remains operator-only. Never use live payments.
