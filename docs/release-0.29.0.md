# Onto v0.29.0 verification

**Preliminary · 23 December 2026 · Tag blocked**

Local evidence from macOS 15.8.2 ARM64, PostgreSQL 18.6, working tree
based on `ec6eaa3`. The candidate is a debug build. Repeat the
[release checks](validation.md#release-hardening) on the exact main
commit and record its CI run, packaged hashes and results before tagging.

| Binary | SHA-256 |
|---|---|
| v0.27.0 published macOS | `a2667f846b4471094e297a6f32098de8d76a4485b6e65cbb5e8ab1ca74572fe2` |
| v0.28.0 published macOS | `1c6a0f1aba81e048d51aa0204c51125efb9b3f0f71cf87319344ae51f16d71ea` |
| v0.29.0 local debug | `6a0cf3fff96a276c91db4bfa7b68a14488d82bfdd0d6be2a0d7f043cc1c67c14` |

## Local results

| Check | Result | Observed |
|---|---|---|
| Build and tests | Pass | Locked build, Clippy with warnings denied, 63 active Rust tests. Two ignored entries cover the native keyring and a helper invoked by the HTTP fixture. |
| CLI and stdio contract | Pass | Both old and new binaries preserved text and large integer keys, hid denied values, rejected invalid edits and reported a failing policy case. |
| Local upgrade | Pass | v0.28.0 to candidate on SQLite and PostgreSQL. Current and recorded values, decisions, provenance and cursors survived. One new edit produced one event. The original binary read the restored backup. |
| Older replay | Pass | v0.27.0 to candidate on SQLite. v0.28.0 omitted v0.27.0 from its reader list. This candidate accepts both releases. Earlier versions were not replayed. |
| Shared upgrade | Pass | Restored both v0.28.0 fixture databases. Pending and unsettled requests, receipt, scoped audit and retry binding survived without duplicate dispatch. The provider was simulated. |
| Native clients | Partial | [Codex tool calls passed](compatibility.md). Claude Code connected on three transports. Claude Code tool calls remain unverified. |
| Packaging | Partial | A locally archived debug binary passed checksum, help, demo, guided setup and upgrade checks in a fresh home. |
| Performance | Partial | Smoke workload, short mixed run and comparison boundary tests passed. These runs establish no release performance baseline. |

The initial shared audit assertion ran after a new retried request had added
audit evidence. Comparing the restored audit before the retry passed.
The first stdio reconnect check expected a number for a CSV field. The
corrected check requires text. The old-token test initially failed because
a transport flag shadowed the HTTP module. Both clients passed the corrected
connection check.

## Remaining evidence

- Before tagging, require green main CI, both optimized packages, verified
  clean installs, disposable tap rehearsals, the complete native-client
  matrix and the isolated Linux comparison and ten-minute run. All remain
  unverified on a release commit. A local pass cannot replace these gates.
- After publication, verify the tag and digests, fresh Homebrew install,
  upgrade and project reopen on each platform. Do not announce until verified.
- Before v1, repeat on the final builds and record the first-time operator
  timing and dedicated Stripe sandbox exercise. Both are unverified.
