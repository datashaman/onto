# Onto v1.0.0 verification

**23 December 2026 · Candidate in development · Tag blocked**

Working tree based on `50c257e`, macOS 15.8.2 ARM64, PostgreSQL 18.6.
These are local debug results. Repeat on a single clean main commit using
the [release decision](specs/stable-release.md#4-release-decision) and
[validation commands](validation.md#release-hardening). Record its commit,
CI link and both archive and executable hashes here before tagging.

| macOS input | SHA-256 |
|---|---|
| [v0.29.0 archive](https://github.com/datashaman/onto/releases/tag/v0.29.0) | `3ed37cfeed2777582057de70e6bc9612f2d8da6ac90c46778c1c640bf690d5a4` |
| Extracted v0.29.0 | `cf3c73293c9d36e5f35ab893834b93a5b15e964ac8b86f8bef3ca5e93807773e` |
| Local v1.0.0 debug | `7102b744f3a530aea303ee43947b51a31e98af2992aa1af621027e2dd07d9d68` |

## Local evidence

Use `cargo build --locked` with `CARGO_INCREMENTAL=0`. Set `OLD` to the
verified v0.29.0 executable and `NEW` to the absolute path of
`target/debug/onto`. Use a private PostgreSQL cluster and synthetic data.

| Check | Result | Observed |
|---|---|---|
| [Rust checks](development.md#rust-tests) | Pass | Locked build, Clippy with warnings denied, 63 active tests passed. macOS linker warned about debug unwind table size. Two ignored entries cover the desktop keyring and a REST helper. |
| [Contract and recovery](../tests/upgrade.py) | Pass | CLI and MCP assertions passed on each binary. SQLite and PostgreSQL retained recorded reads, history, decisions, provenance and cursor position across restarts. One edit produced one event. Old and new snapshots reopened. The original binary read the restored backup. |
| [Migration guide](migration.md#local-project) | Pass | Local SQLite playground with one price edit. Doctor, policy tests, snapshot list, historical read, history and resumed feed matched before upgrade, after upgrade and after restore. |
| Older replay | Pass | Repeated the SQLite fixture with the [verified v0.27.0 and v0.28.0 binaries](release-0.29.0.md). Versions v0.13.0 through v0.26.0 remain accepted but unverified here. |
| [Shared restore](../tests/shared.py) | Pass | Restored both databases. The same key returned 100000 and 80000 in different tenants. Pending and unsettled IDs, receipt and scoped audit survived. Startup and retry added no simulated provider attempts. |
| [Client matrix](compatibility.md) | Pass | Codex CLI 0.180.0 tool calls and Claude Code 2.1.346 connections passed over stdio, local HTTP and shared HTTP. |
| [Benchmark smoke](validation.md#shared-service-benchmark) | Pass | Added `--mixed-seconds 3` to the smoke command. Completed 240 mixed operations. No release performance claim. |

The standalone REST fixture first ran without its required test executable
and stopped during argument parsing. Rerunning `python3 -B tests/rest.py`
with the Rust test executable passed. The native keyring was unverified.

## Release evidence still required

| Stage | Result | Required evidence |
|---|---|---|
| Before tagging | Unverified | Green main CI, both optimized packages, repeated contract, recovery and client checks, reviewed documentation and shared deployment rehearsal. |
| Before tagging | Unverified | [First-time operator timings](specs/stable-release.md#3-close-the-remaining-checks), clean installs and disposable Homebrew tests on both platforms, including the Linux glibc floor. |
| Before tagging | Unverified | Claude Code tool calls on all transports and [operator-only Stripe sandbox](validation.md#operator-only-stripe-test). Simulated refunds and connection checks cover different behavior. |
| Before tagging | Unverified | [Isolated Linux benchmark](validation.md#shared-service-benchmark) against v0.29.0, saturation recovery and ten-minute mixed run. |
| Before announcing | Unverified | Match tag, published artifacts and public tap. Verify fresh Homebrew installs, upgrades and saved projects on macOS and Linux. |
