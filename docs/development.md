# Build and test Onto

Run from the repository root.

```sh
cargo build --locked
export PATH="$PWD/target/debug:$PATH"
onto demo
```

See the [operator checklist](validation.md) for browser, deployment and client checks.

## Connector contract

Start in [connector.rs](../src/connector.rs). Classify the saved source
locator with `Connector::of`. Discovery inputs may differ from saved locators.
Declare the adapter's capabilities and add a valid locator to
`connector::source_contract`. Run it offline with
`cargo test --locked connector::source_contract`.

| Adapter | Explicit field types | Database metadata | Shared projects |
|---|---|---|---|
| Local files and S3 | No | No | Yes |
| PostgreSQL | No | Yes | Yes |
| SQLite, MySQL and MariaDB | No | Yes | No |
| Excel, Google Sheets and REST | Yes | No | No |

The contract test loads a project without opening its source, checks routing
and verifies local versus shared eligibility. Shared eligibility still requires
the project's security checks. Keep new adapters local until they can enforce
tenant and subject predicates before user SQL runs.

For each adapter, verify these boundaries with a disposable fixture.

1. Validate locators offline. Keep credentials out of YAML and errors. Exercise
   malformed aliases, paths, options and unsupported modes.
2. In scripted and guided discovery verify stable keys, missing values,
   unsupported types and sensitive fields. Scripted discovery starts with no grants.
3. Register only declared columns. Exercise a masked query, a keyed read and a
   correction. Keep the source read-only and charge memory and time limits.
4. Check doctor, drift, status and snapshot replay. Test missing credentials,
   schema changes and failed reads. Keep live credentials out of CI.

Use the adapter suites below for end-to-end coverage. File readers also run
through Rust tests and `tests/local.py`. S3 tests use an in-memory object store.

## Rust tests

With a scratch PostgreSQL server running, for example
`docker run -d --name onto-db -e POSTGRES_USER=onto -e POSTGRES_HOST_AUTH_METHOD=trust -p 127.0.0.1:54329:5432 postgres:16-alpine`, run

```sh
createdb -h 127.0.0.1 -p 54329 -U onto onto_test   # once
TEST_DATABASE_URL=postgres://onto@127.0.0.1:54329/onto_test cargo test --locked -- --test-threads=1
```

Run tests serially because the append-only test needs exclusive locks on shared tables.
Tests write real edits. They check that `TEST_DATABASE_URL` connects to a dedicated database
named `onto_test` before setting up the schema. If `DATABASE_URL` is set, it must use a different
database name, even on another server.

The REST tests need Python 3 and OpenSSL 3. They run a disposable HTTPS
provider on loopback using a binding compiled only into the Rust test binary.
To exercise Author and Explorer with Chrome and Playwright Core, run
`python3 -B tests/rest.py <test-binary> --browser` with the executable path
printed by `cargo test --locked --no-run`. Add `--postgres` to test a join across
REST, CSV, Excel and a private PostgreSQL cluster, plus PostgreSQL corrections.

## Release checks

`python3 tests/shared.py target/debug/onto` runs the two-tenant HTTP suite
with a temporary HTTPS issuer, a local Stripe API fixture and a PostgreSQL cluster.
It requires no Stripe account or network access outside loopback. Put OpenSSL 3 and
PostgreSQL server tools on PATH and run as a non-root user.

`python3 tests/release.py target/debug/onto` exercises the CLI and real stdio MCP
sessions in temporary directories. It checks Excel discovery, sorting, edits,
reconciliation and snapshot replay with [a synthetic workbook](../tests/operations.xlsx).
Rust tests exercise OAuth with synthetic responses and an in-memory credential store.
On macOS, `cargo test` also writes, reopens and removes a synthetic entry
under a unique service name in the unlocked Keychain. The macOS packaging
job runs this test against a temporary keychain before uploading artifacts.
Linux CI runs the same test on every PR and on `main` using a temporary GNOME
Keyring in a private D-Bus session. To run it locally on Linux with an unlocked desktop keyring, use
`cargo test --locked auth::tests::native_round_trip -- --ignored --exact`.
Use [the Google authentication release gates](specs/google-auth.md#release-gates)
to check the native store and browser with both packaged binaries. Keep live grants out of CI. Before release, repeat the
[walkthrough](specs/spreadsheet-sources.md#1-walkthrough) with a private
Google spreadsheet and a disposable viewer account. Add `--postgres` with PostgreSQL server tools
on PATH to check edits, source discovery and file joins in a private cluster.
Verify a downloaded archive with `shasum -a 256 -c <archive>.sha256`.

Run `python3 -B tests/relational.py target/debug/onto` for SQLite. Add `--docker`
to run MySQL 8.4 and MariaDB 11.4 with disposable TLS certificates and loopback
ports. These tests need OpenSSL and Docker. CI runs both suites and verifies
SQLite with each packaged binary.

### Publishing a release

GitHub Actions runs three workflows. Only Release can publish.

| Workflow | Trigger | What it does |
|---|---|---|
| [CI](../.github/workflows/ci.yml) | Branch pushes, pull requests, manual dispatch and release fallback | Runs Clippy, Rust and policy tests, CLI and MCP integration suites, and release automation tests on Linux. |
| [Build](../.github/workflows/build.yml) | After CI tests pass on `main`, manual dispatch or release fallback | Builds and tests Linux x86-64 and macOS arm64 archives with separate dependency caches and SHA-256 checksums. |
| [Release](../.github/workflows/release.yml) | Version tags | Reuses verified Build artifacts, publishes GitHub assets and updates Homebrew. |

1. Merge the version change in `Cargo.toml` and `Cargo.lock` into `main`.
2. Wait for a green **CI** run including both **Build** jobs for that commit. Complete the
   [pre-tag checks](validation.md#release-hardening) against those artifacts.
   If a required check fails or is unverified, stop before publication.
   Push an annotated stable tag matching the package version, for example
   `git tag -a v0.6.0 <commit> -m "Onto v0.6.0"` followed by `git push origin v0.6.0`.
   **Pushing the tag publishes publicly and updates Homebrew.**
3. Check the GitHub release and the `homebrew` job. The workflow verifies both
   archive checksums and all four uploaded digests before publishing. It then
   updates the [tap](https://github.com/datashaman/homebrew-tap) from the
   published digests. Rerun failed jobs to resume an interrupted upload or tap
   update. Investigate any digest mismatch before retrying.

Tags must point to a commit on `main`. Release waits for the matching push CI
run, including both platform builds. If that run fails, times out or is
cancelled, Release stops. Resolve the failure and rerun CI successfully before
retrying Release. If no matching run exists or its artifacts are missing or
expired, Release runs CI on the tag before rebuilding both platforms.

The `homebrew` GitHub environment allows `v*` tags only. Its
`HOMEBREW_DEPLOY_KEY` secret holds the private half of a write deploy key
dedicated to `datashaman/homebrew-tap`. Restrict who can push release tags.
To revoke tap access, remove that deploy key from the tap and delete the
environment secret.

Run `actionlint` and `python3 -m unittest discover -s tests -p release_workflow.py`
to check release automation locally with Python 3.11 or newer.
