# Manual release checks

Record candidate commit, date, platform and pass, fail or unverified for each check. Keep account and operation identifiers, credentials and receipts private. CI exercises the simulated provider independently.

- [ ] Hand an installed binary to a first-time user. Time from launching `onto demo --interactive` to confirmed refund without coaching. Record elapsed time, threshold, reviewer and outcome. Target under five minutes.
- [ ] Open an approved and an interrupted demo report offline. Use only the keyboard to expand permissions and follow a queue link. Check narrow screens, focus visibility, empty states and UTC timestamps.
- [ ] Rehearse the [deployment upgrade](../deploy/README.md#reload-backup-and-upgrade) with pending and unsettled IDs. Verify the same IDs survive and no refund is dispatched on restart.

## Release hardening

Follow the [upgrade guide](upgrades.md). The [v1.0.0 report](release-1.0.0.md) records the historical v0.29.0 baseline.
Use an isolated host with Python 3.11+, PostgreSQL tools and OpenSSL.
Verify both binaries against trusted release or main CI digests before
running them. Set `OLD` and `NEW` to their absolute executable paths.
Use the previous release pinned in `.github/workflows/build.yml` as the baseline. Keep real customer data and credentials out
of these disposable fixtures.

```sh
python3 -B tests/upgrade.py "$OLD" "$NEW" --postgres
python3 -B tests/shared.py "$OLD" --upgrade-to "$NEW"
```

The first command runs the same CLI and MCP assertions on independent
stores, then upgrades SQLite and PostgreSQL projects in place. Omit
`--postgres` for SQLite alone. The second restores both shared databases
in a private cluster before opening them with the candidate. External
refunds use a loopback simulator. For native clients repeat the
[client commands](compatibility.md#reproduce-locally) with each candidate.

For each release archive check the SHA-256 before extracting into an empty
directory. In a clean home outside the checkout run both help commands,
`onto demo` and the [CSV walkthrough](usage.md#local-files). Record the
platform, glibc version on Linux, archive digest and extracted binary hash.
Check Linux at the supported glibc 2.38 floor separately from hosted CI.

Before tagging, use an isolated Homebrew installation and a disposable
copy of the tap. Update the formula URLs to the local candidate archives
using `file://`, set the candidate version explicitly and use the verified
checksums. Install and run `brew test` against that formula. Never publish
the temporary tap. After publication compare the tag commit and all four
asset digests with the tested artifacts and confirm both public formula
URLs and checksums. In separate clean environments run
`brew install datashaman/tap/onto` and, from v0.29.0,
`brew update && brew upgrade onto`. Check `command -v onto`,
`brew list --versions onto`, the executable hash, demo and saved project.
Stop the announcement on failure. Document recovery and issue a new patch
for changed binaries without moving a published tag.

## Local serving

- [ ] Time a first-time operator following the [local file walkthrough](specs/first-run-usability.md#1-walkthrough) without coaching. Record platform, elapsed time and any help needed. Target under two minutes through verified phone denial.

- [ ] On clean macOS ARM64 and Linux x86-64 installations, time the [quick start](../examples/listings/README.md#explore-a-local-project) from `onto init` through the first linked browser result. Record version, commit, platform and elapsed time. Target under two minutes. Repeat offline.
- [ ] Navigate by keyboard at desktop and narrow widths. Verify the hidden phone stays out of results, logs, source and catalog. Check hostile text, empty results, unavailable keys, zero grants, justified reads and disconnect. Check for external requests and mutations. Refresh to reconnect with cleared results. Verify only the token is in sessionStorage and Disconnect removes it. Check a separate fresh tab and a browser blocking storage both prompt for a token.
- [ ] Restart on a fixed port. Check the old token and session fail and the new token works. Follow the printed setup and removal instructions for both [native clients](compatibility.md). Record each operation separately against the [release gates](specs/local-serving.md#release-gates).

### Explorer

Run the [explorer checks](specs/explorer.md#release-gates) with Chrome, Node.js 22+ and Python 3.11+. Install the browser driver in a temporary directory. The shipped explorer has no external dependencies.

```sh
cargo build --locked
driver=$(mktemp -d)
npm install --prefix "$driver" --no-audit --no-fund --ignore-scripts playwright-core@1.66.1
NODE_PATH="$driver/node_modules" python3 -B tests/guided.py target/debug/onto --browser
NODE_PATH="$driver/node_modules" python3 -B tests/assist.py target/debug/onto --browser
NODE_PATH="$driver/node_modules" python3 -B tests/identities.py target/debug/onto --browser
NODE_PATH="$driver/node_modules" python3 -B tests/quality.py target/debug/onto --browser
NODE_PATH="$driver/node_modules" python3 -B tests/status.py target/debug/onto --browser
NODE_PATH="$driver/node_modules" python3 -B tests/drift.py target/debug/onto --browser
NODE_PATH="$driver/node_modules" python3 -B tests/relationships.py target/debug/onto --browser
NODE_PATH="$driver/node_modules" python3 -B tests/explorer.py target/debug/onto
```

- [ ] Time the [guided setup walkthrough](specs/guided-onboarding.md#1-walkthrough) on a private test sheet after sign-in. Target under one minute to the first authenticated page. Check all 39 rows, confirm other tabs are excluded and reopen the keyed copy in a fresh shell.
- [ ] Repeat the [dispatch walkthrough](specs/natural-language-authoring.md#1-walkthrough) with synthetic data on local and hosted models. Record elapsed time, provider latency, turns and incorrect grants. Target under three minutes.
- [ ] Run the [inventory walkthrough](specs/source-freshness.md#1-walkthrough) in under two minutes. Stop the schedule and verify the overdue warning.
- [ ] Complete the [drift walkthrough](specs/schema-drift.md#1-walkthrough). Check both purposes and confirm the old baseline still blocks deployment.
- [ ] Time the [relationship walkthrough](specs/relationship-discovery.md#1-walkthrough) from scan to Explorer traversal. Target under two minutes. Verify the restricted purpose cannot follow the link.
- [ ] Complete the [authoring walkthrough](specs/visual-ontology-authoring.md#1-walkthrough). Check the exported file in a fresh explorer and verify that stale validation cannot enable download.
- [ ] Search for `120000`, follow Listing 1 to Agent 7, open Listing 2 via Incoming and retrace the path. Verify the filtered row and focus return. Repeat at 390 pixels using only the keyboard.
- [ ] Compare Graph with the accessible list. Switch purposes by restarting the server. Verify the previous catalog, records and reasons are gone.
- [ ] With a low result limit, verify the explorer offers retry and still permits a narrower SQL query.

### Action playground

Follow the [playground walkthrough](../examples/listings/README.md#preview-and-save-a-local-correction) in a new directory. The browser suite above covers desktop and narrow layouts, rejected proposals, cancellation, invalidated drafts, lost responses and failed refreshes. Run both edit stores on an isolated host with PostgreSQL tools on PATH.

```sh
python3 -B tests/local.py target/debug/onto
python3 -B tests/release.py target/debug/onto --postgres
```

- [ ] Verify a stale preview after a CLI edit cannot save. Confirm one fresh correction and check history after restarting.
- [ ] Check keyboard focus and announced rule outcomes. Double-click confirmation and verify a single receipt. Inspect network and storage against the [release gates](specs/action-playground.md#release-gates).

## Operator-only Stripe test

Run only with an explicitly provisioned dedicated sandbox and the candidate binary. Skip and record **unverified** if unavailable. Keep keys on the server. Do not use live charges or share secrets with agents.

1. Follow [sandbox setup](specs/execution.md#configure-a-sandbox). Provision two fresh, fully captured USD test charges of 80,000 cents each with no refunds. Match dataset and tenant metadata, mirror rows, account and test mode. Stop on any mismatch.
2. Read the first charge. Preview and submit 50,000 cents under the example rule. Confirm immediate success. Replay identical arguments including version and retry key. Verify one provider refund and the same receipt.
3. Read the second charge. Submit 60,000 cents. Verify pending and zero provider writes. Have finance reject it. Verify zero refunds again. Reread and submit a fresh intent with a new retry key. Have a separate authorized finance reviewer approve it.
4. Require two successful provider refunds totaling 110,000 cents, one rejected intent and no duplicates. Match scoped audit history, receipts and provider records. Only `refunded` confirms success. Stop new submissions on uncertainty and follow [recovery](specs/execution.md#operator-recovery). Simulate lost replies only in the automated fixture.
5. Record counts and outcome. Refresh both source rows. Claim real sandbox validation only after a recorded pass.

## Shared-service benchmark

Use Python 3.11+, OpenSSL and PostgreSQL tools on PATH. Run as an unprivileged user on an isolated host. Each invocation creates temporary PostgreSQL databases, an HTTPS proxy and a synthetic issuer. The fixture uses local trust authentication. Do not run it on a multi-user host.

```sh
python3 -B tests/benchmark.py --binary target/debug/onto --smoke --output /tmp/onto-smoke.json
python3 -B tests/benchmark.py --binary target/release/onto --output /tmp/onto-candidate.json
```

Compare the v1.0.0 candidate with published v0.29.0. Use the same reference host, isolated service memory limit
and current harness for both builds.

```sh
python3 -B tests/benchmark.py --binary "$OLD" --output baseline.json
python3 -B tests/benchmark.py --binary "$NEW" --output candidate.json --mixed-seconds 600
python3 -B tests/benchmark.py --compare baseline.json candidate.json
```

The comparison reports ratios of candidate to baseline medians per
workload and concurrency. Exit 0 means within thresholds, 1 requires
investigation and 2 indicates invalid inputs. Verify the separate mixed
duration and operation count, saturation and cancellation checks and RSS.
Record the cause and explicit release-owner acceptance for any p95 rise
above 20% or throughput loss above 15%, or fix and repeat. Correctness
failures cannot be waived. Remove private paths from invocations before
publishing reports.

Compare the binary hashes against the intended builds. The policy hash normalizes the ephemeral issuer port. The full run uses 10,000 orders per tenant and measures gets, ordered masked joins, derived totals and paired preview/submission operations. Each combination runs 20 warmups and three samples of 200 operations at concurrency 1 or 8. Results include raw milliseconds, percentiles, successful operations per second, error classes and Linux process peak RSS. The smoke run checks correctness and JSON structure only. Follow the [reference host and release gates](specs/production.md#5-publish-reproducible-performance-evidence) before reporting release performance.

## Temporal ontology

Run the [recorded correction](../examples/listings/README.md#compare-and-undo-a-correction)
and the [release gates](specs/temporal-ontology.md#release-gates). The local and
PostgreSQL release suites exercise the same compensation, coverage, concurrent
publication and reconnect checks. The explorer suite runs the keyboard journey
at 1200 and 390 pixels.

On 22 December 2026, a macOS ARM64 debug build with SQLite captured the fresh
12-listing playground in 71 ms. The 263 source bytes took 2,325 logical bytes
under `.onto/versions`, including the manifest and identity, excluding SQLite.
After one correction the median of 11 separate `onto get local Listing 1 --at`
processes was 35.3 ms including startup. A restored copy reproduced the baseline.
These measurements cover only the small local fixture.

## Source reconciliation

Run the local and PostgreSQL suites above for the [reconciliation gates](specs/source-reconciliation.md#release-gates).
They exercise competing decisions, stale previews, filtered pagination, matching
and unknown baselines, and release of a nullable field from a multi-field edit.
Check the operator history and resume the feed at the reviewed snapshot. The
explorer suite covers keyboard confirmation, draft invalidation, lost replies
and retrying only the read at desktop and narrow widths.

## Ontology exploration

Use the [exploration gates](specs/ontology-exploration.md#release-gates).
The local and PostgreSQL suites move a link, release its override and check
live and historical membership. Run `python3 -B tests/policy.py target/debug/onto`
to compare grants with the data files absent. The Chrome suite follows both
graph directions, verifies keyboard focus on return, and pages through 23
self-linked records with keys above the JavaScript safe integer range.

## Materialized aggregate checks

Run the [isolated dashboard example](../examples/aggregates/README.md)
and the following on a dedicated machine with PostgreSQL tools and OpenSSL.
Use a verified optimized candidate. The fixture provisions a temporary
trust-authenticated cluster. Allow several GiB of disk and memory.

```sh
python3 -B tests/aggregate_benchmark.py "$NEW" > aggregate-results.log
python3 -B tests/dashboard_benchmark.py "$NEW" > dashboard-results.log
```

The deterministic workload uses 10,000 then 100,000 feeds, 100 days per
feed, 100 brands and one channel. Compare direct PostgreSQL (including
psql startup) and authenticated MCP with a 4 GiB query pool. The output
includes plans, host, throughput, latency, service RSS samples and errors.
Check all 40 summary reads per size and compare medians with raw queries.
Inspect raw failures separately. A small smoke run can use
`--feeds 100 --reads 1 --cycles 10` without a speed threshold.

The second exercise holds the input summary in a table to isolate writes.
It runs 200 cycles per strategy with concurrent reads, unchanged groups,
sparse and widespread changes and disappearing brands. Compare table and
index sizes, dead tuples, sampled lock waits, vacuum counts and read p95.
The publication cycle includes client startup. Check vacuum behavior on
the deployment before changing maintenance settings.

The dashboard benchmark compares incremental publication and forced full
refresh on the same reviewed view. Check that the one-brand plan ranks
only the relevant feeds. Compare idle, one, ten and 100 changed brands
at one and four readers. Check writer p95 and throughput alongside
refresh latency. Four writers target 40 commits per second in total.
Each read checks the relationship between the measures, and each run
drains the queue and compares every summary row with a full rebuild.
A failed assertion or transport error stops the run. The three recovery
cycles per size each start with 50,000 pending events and keep appending
while the publisher catches up. Compare retained bytes across cycles.
Run on a dedicated host before drawing capacity conclusions.
