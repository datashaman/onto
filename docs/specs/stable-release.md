# Onto v1.0.0 — Stable release

**Draft for review · 23 December 2026**

An operator can upgrade a v0.29.0 project, run the same agent and prove
that the same data is visible, the same actions require approval and each
committed change still has one explanation in the audit history.

Ship directly from v0.29.0 when the evidence below is complete. Limit code
changes to demonstrated defects, regression tests and release preparation.
Keep the existing commands, storage formats, connectors and release workflow.

## 1. What stays compatible

Adopt the [reference contract](../reference.md#compatibility-for-v1) for
the lifetime of v1.x. Keep that section authoritative. At release, replace
its provisional wording with the supported upgrade paths and link the
verification report. Every subsequent v1.x change must pass these tests.

| Consumer | What must keep working |
|---|---|
| Project owner | Load unchanged ontology and policy tests. Preserve key types, grants, denials, justifications and action rules. |
| Script | Run documented commands with the same flags, exit statuses and output channels. Parse existing JSON fields with the same types and nullability. Resume a saved cursor. |
| Agent | Discover and call documented MCP tools on supported transports with existing inputs. Preserve result shapes, purpose and tenant boundaries, confirmation, approval and retry semantics. |
| Operator | Resolve issued IDs in their original scope. Retain edits, recorded versions, provenance, reconciliation decisions, pending work, receipts and audit history. |

Allow additive optional fields. Keep help layout, internal tables, opaque
ID encoding and experimental client APIs outside the contract. Deprecate
public behavior with a replacement and migration steps before removing it
in a major release. A security fix may narrow unsafe access immediately.
Document affected callers and add a denial test. Never widen access silently.

## 2. Prove the upgrade

Use the published v0.29.0 binaries and the exact optimized candidate from
one green main commit. Verify archive checksums before extraction. Run the
[contract and recovery checks](release-hardening.md#3-upgrade-and-recovery)
with v0.29.0 as the old writer. Update the packaged upgrade fixture and
pinned checksums for both platforms. Keep prior snapshot readers working.
Explicitly open a snapshot written by v0.29.0 after changing the package
version. List older versions actually replayed separately from the reader
support list.

- Compare CLI and MCP results on separate fresh stores, including a denied
  read, a failed policy test, an invalid edit and a successful correction.
- Upgrade SQLite and PostgreSQL in place. Check current and recorded reads,
  exact IDs, conflict choices and identity provenance. Restart twice, resume
  a saved cursor and verify one new correction produces one new event.
  Revoke a grant and verify the protected value disappears immediately.
- Restore both shared databases together. Check overlapping tenant keys,
  pending and unsettled requests, scoped audit and a committed receipt.
  Require zero dispatches on startup and no duplicate effect on retry.
- Restore the untouched backup with v0.29.0 and verify the original results.
  Keep external dispatch disabled during recovery. Reconcile later writes
  and provider outcomes before resuming service. Never run mixed writers
  or point the old binary at upgraded stores.

Publish a short migration guide linked from the README and
[backup instructions](../usage.md#back-up-and-restore). Include supported
starting versions, any prerequisites, exact stop, backup, install, verify
and restore steps for local and shared deployments. State whether any
manual edits are needed. Follow the guide verbatim during rehearsal.

## 3. Close the remaining checks

The [v0.29.0 report](../release-0.29.0.md) records preliminary evidence.
The [published release](https://github.com/datashaman/onto/releases/tag/v0.29.0)
establishes the baseline. Repeat the following checks on the v1 candidate.

| Check | Acceptance criteria |
|---|---|
| First use | On clean macOS ARM64 and Linux x86-64 installs, have a first-time operator follow the [CSV walkthrough](first-run-usability.md#1-walkthrough) without coaching. Time through verified phone denial. Repeat the [example quick start](../../examples/listings/README.md#explore-a-local-project) through the first linked record, including an offline run. Record elapsed time and help separately. Target under two minutes per task. Investigate misses, revise the guide and retest with a new operator. |
| Native agents | Complete the [client matrix](release-hardening.md#4-native-clients) for Codex CLI and Claude Code over stdio, local HTTP and shared HTTP. Record versions and actual tool results for all six combinations. Verify effects independently. Connection alone leaves tool calls unverified. |
| External actions | An operator runs the [dedicated Stripe sandbox exercise](../validation.md#operator-only-stripe-test). Require two successful test refunds totaling 110,000 cents, one rejection, matching scoped receipts and no duplicate refund. Never use live payments. |
| Performance | Run the [full comparison](release-hardening.md#5-performance) against v0.29.0 on the same isolated Linux reference host. Require 24 measured runs per binary. Investigate each median p95 increase above 20% or throughput drop above 15%. Publish any accepted trade-off with release-owner approval. Require saturation recovery and a ten-minute mixed run without unexpected failures, tenant leaks, duplicate effects or out-of-memory exits. |
| Distribution | Follow the [installation rehearsal](../validation.md#release-hardening) on both platforms, including the Linux glibc 2.38 floor. Verify clean archives, demo, guided setup and disposable Homebrew formula installs with `brew test`. Use v0.29.0 for the upgrade path. |

Keep credentials and real accounts out of CI. Use synthetic projects and
record only sanitized outcomes. Keep the [client matrix](../compatibility.md),
usage guide and validation commands consistent with observed behavior.

## 4. Release decision

Create a versioned report linked from [validation](../validation.md).
Record the commit, CI link, archive and executable hashes, platform and
client versions, procedure, expected and actual outcomes, and evidence for
each check. Mark each **pass**, **fail** or **unverified**. Retain failed
attempts and explain reruns. Missing access, hardware or human participation
leaves a check unverified. Recheck affected results after any change.

**Before tagging**, require green main CI, both optimized builds, passing
sections 2 and 3, and reviewed compatibility and migration documentation.
A failed or unverified required check blocks tagging. Only the measured
performance trade-offs described above allow explicit acceptance.

**Before announcing**, verify the published tag resolves to the tested
commit. Match both archives and checksum files to CI and both public tap
URLs and hashes to the release. On each platform, test a fresh Homebrew
install and a separate upgrade from v0.29.0. Check the resolved executable,
version and binary hash, run the demo and reopen the saved project. Record
the results in the report before marking the roadmap released.

If publication verification fails, pause the announcement, identify the
affected installs and publish recovery instructions. Repair the formula
or issue a patch for changed binaries. Keep published tags immutable and
repeat the affected checks.
