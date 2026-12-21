# Onto v0.8.0 — Policy change safety

**Draft for review · 21 December 2026**

A maintainer adds a customer field, changes a review threshold and updates the policy tests. All tests pass. Before merging, the reviewer should still see who gained access, which agents may break and which decisions now bypass review. The same comparison should work locally and in a pull request without access to customer data.

This milestone adds two CLI commands, a GitHub Action and client compatibility evidence. Existing YAML, policy tests, MCP tools, storage and enforcement stay compatible. Commands below are proposed.

## 1. Compare the policy a developer will deploy

From the project directory run `onto diff main`. Compare the committed ontology at the named revision with the current working file, including unstaged edits. A sample shared project changes three field decisions and one ordinary edit approval.

```text
$ onto diff main
EXPAND  support  CorrectAmount   review above 50000 -> above 500000
EXPAND  support  Customer.email  denied -> allowed
EXPAND  support  Customer.phone  requires_justification -> allowed
REDUCE  sales    Order.margin    allowed -> denied
3 expansions, 1 reduction, 0 uncertain changes
Shared policy bytes changed. Activation invalidates pending reviews.
```

The command compares configured capabilities. Row contents, current tokens, the running service revision and provider state are outside the comparison. A reduction can break an agent even when the change is intentional.

### Inputs and failure behavior

- `onto diff <revision> [--json] [--check]` uses `ONTO_DIR` or the working directory and the same repository-relative `ontology.yaml` on both sides. Resolve the revision once to a commit. Read the blob directly without checkout, filters, fetching or shell interpolation. Reject option-like revisions, paths outside the repository, symlinks and non-regular inputs.
- `onto diff --from <base.yaml> [--json] [--check]` compares an explicit file with the same working ontology without requiring Git. Resolve the explicit path from the invocation directory. Missing inputs, including a new or deleted project, require explicit review and produce an error. Never assume an empty policy.
- Validate both documents with the normal strict loader and Cedar compiler. Label errors by side and location where available. Compare definitions in memory without opening sources, planning user SQL, loading credentials, starting a service or writing state. A valid static comparison cannot establish that SQL runs against a particular schema.
- Plain diff exits 0 on a complete comparison. With `--check`, exit 1 for any expansion or uncertain change. Reductions alone remain visible and exit 0. Exit 2 for usage, input, Git, validation or evaluation errors in either mode. An error must never produce a clean result.

### What counts as a change

Use the union of names. Compare effective field decisions using the same evaluator as `onto explain` and `onto inspect`, and action access using the same Cedar decision as MCP discovery. Treat a missing field, purpose or action as unavailable for the capability comparison. Separately identify removed or changed interfaces so callers can find breakage. Never infer renames.

| Surface | Classification |
|---|---|
| Reads | Order decisions as denied, requires justification, allowed. Moving right expands access. Moving left reduces it. Expand wildcards against each revision's own fields, including derived fields. Removing an identifier tag matters when it changes a decision. |
| Actions | Gaining or losing an action is an expansion or reduction per purpose. Report changes to required fields and preview/status tool availability. Changing the target, writable field set or execution provider requires review. |
| Row scope | Removing a conjunctive subject filter expands the eligible rows. Adding one narrows them. Replacing bindings is uncertain. Identify the affected purpose and object without exposing private column names. |
| Identity | New subject/client assignments expand access. Removed assignments reduce it. Reassignment across purposes or tenants, changes of dataset, issuer, resource, introspection endpoint, tenant key or shared mode are uncertain. Report assignment counts and affected purposes, omitting identity and tenant values. |
| Approval | Adding mandatory review narrows direct execution. Removing review broadens it. Changing reviewer purpose or expiry is uncertain. Compare reviewer grants by action and purpose separately. Adding a reviewer grant expands decision authority and removing one reduces it. |
| Rules and data | Removing a required rule expands eligibility and adding a conjunct narrows it. Replaced expressions, changed derived SQL, source, format, key or link bindings are uncertain. Flag changed dependencies even if the projected field names stay identical. |

For an unchanged action and reviewer, recognize only a comparison of the same field with `>` and a nonnegative integer literal on both sides. Raising that threshold expands direct execution. Lowering it reduces direct execution. Show the raw integer units. Other changed predicates are uncertain. Never execute a predicate to guess its meaning.

For [Stripe test refunds](execution.md#request-and-review), effective review is the configured predicate **or** amount above 50,000 USD cents. For simple amount thresholds compare the lower of the configured threshold and 50,000. Raising 50,000 to 500,000 has no effective impact. Raising 10,000 to 60,000 expands direct execution only up to 50,000. Display the mandatory cap in both cases. Invalid provider configurations still fail validation.

Compare grants, assignments, tags and conjunctive rule lists independent of ordering and duplicates. Equivalent wildcard and explicit grants on today's fields produce no access change. Report a new wildcard as a future-field warning even when all current fields were already granted. Unknown effects require review. Never let a reduction offset an expansion. Count one finding per distinct affected capability or changed control, with separate informational notices for interface and operational effects.

For shared projects compare the exact policy bytes too. A comment-only edit can invalidate pending reviews when activated. Always show that notice when applicable, even with zero capability changes. Identical bytes produce no notice. Do not connect to the edit store to count pending requests.

### Output contract

Human output groups changes by severity (expand, reduce, uncertain), then sorts by purpose, target and control. Omit color when redirected. Print explicit zero counts. Do not echo source URLs, SQL, reasons, subject IDs, secrets, raw YAML or parser excerpts. Escape terminal control characters.

`--json` emits one versioned document on stdout. Use stable machine codes, fixed ordering and no timestamps or absolute paths. One expansion looks like this.

```json
{
  "version": 1,
  "changes": [
    {"kind":"read","severity":"expand","purpose":"support","target":"Customer.email","before":"denied","after":"allowed"}
  ],
  "notices": ["pending_reviews_invalidated_on_activation"],
  "summary": {"expand":1,"reduce":0,"uncertain":0}
}
```

Use `null` for inapplicable purpose or target and omit sensitive before/after details with `null`. Emit the same document on exit 1. On exit 2 leave stdout empty and write a sanitized diagnostic to stderr. The CLI owns classification and exit codes. CI must not parse prose.

## 2. Diagnose a project without changing it

```sh
onto doctor
onto doctor --connect
```

Default to offline checks. Show the failed prerequisite, one safe next step and any dependent checks skipped. Continue independent checks after a failure. Use `PASS`, `WARN`, `FAIL` and `SKIP`. Exit 0 with no failures, 1 for failed checks and 2 for invocation errors. A skipped probe is never a successful connection.

| Default checks | Additional checks with explicit `--connect` |
|---|---|
| Locate the project, validate YAML and compile policies. Check local file readability, required variable presence, source aliases, TLS options and separate shared database names. | For a trusted project, check configured PostgreSQL connections in read-only transactions, source schema and read-only privileges, and required edit tables using catalog queries. Bound each probe to five seconds. |
| Check shared assignments, reviewer coverage per tenant, required OAuth configuration and test-key configuration only for refund actions. Warn about unreachable reviewers, missing policy tests and unavailable optional checks. | For shared projects probe the configured local loopback listener's private liveness and readiness endpoints. Disable proxies and redirects. Distinguish an unreachable listener, a live but unready service and a missing probe on an older server. |

Keep `onto test` separate. Doctor must never create SQLite files, run setup or migrations, start listeners, send bearer tokens, read business rows, contact Stripe, introspect identities or emit audit or lineage events. Mark S3 connectivity and real OAuth/provider behavior untested. Use existing validation helpers without invoking service startup. Name missing variables without printing values, URLs, SQL or raw upstream errors. Never use connected mode on pull request input.

## 3. Review changes in GitHub

Ship a reusable action in this repository and a copyable Linux x86-64 pull request workflow for consumer repositories. The action accepts a repository-relative project directory and immutable base and candidate commit IDs. Default to the repository root and the pull request base and head SHAs. Name the exact revisions compared. A missing revision in a shallow checkout must fail with checkout guidance.

1. Use a trusted workflow, a commit-pinned action and a verified, version-matched Onto release binary. Supply the release digest from the trusted consumer workflow independently of the candidate. Require only read access to contents. Never use a write token, provider secrets or a privileged pull request trigger.
2. Read the two ontology blobs into an isolated directory. Never execute candidate scripts, build candidate code, load candidate actions or use the candidate's environment files. Reject traversal and symbolic links. Treat all input and diagnostics as untrusted text.
3. Run the offline file comparison with `--json --check`. Publish a bounded, escaped job summary with counts, affected capabilities, operational notices and a local reproduction command. Mark truncation. Expose the three counts as action outputs only on a completed comparison. Never post comments or modify the branch.
4. Preserve the CLI result. Distinguish review required (1) from comparison unavailable (2) in the summary. Never set zero counts on failure to compare. A passing policy suite cannot hide a change in access. Show how to run `onto test` separately. Document that a failing check signals review and has no built-in approval bypass. Start with an advisory workflow. Repositories that require it must define their own process for intentional expansions.

Test the action against local fixtures using a trusted build from the release pipeline before publishing. Include a consumer example pinned to the published artifact after its digest is available. Keep the existing main CI, build and release dependency order.

## 4. Prove MCP compatibility

Use the existing stdio and authenticated HTTP harnesses for deterministic tests. Exercise initialization, discovery, schema and annotation handling, a permitted read, a justified identifier read, a denied guessed tool, a validated edit and a rejected proposal. In shared mode also verify record version metadata, retry keys, preview, pending status, reviewer separation, tenant isolation and session invalidation after reload. Keep decisions out of agent tools.

Maintain a small compatibility table for **Claude Code** and **Codex** with client version, Onto commit, platform, transport, date, steps exercised and result. Provide setup and cleanup instructions using a disposable synthetic project. Run a real client through discovery, a permitted read, a denied operation and a confirmed synthetic edit. Verify the persisted effect independently. For HTTP, record whether the client preserves version metadata and handles pending outcomes. Record unsupported, failed and untested combinations explicitly. Fixture success alone does not establish client support. Keep transcripts, real credentials and customer data out of source control.

## Acceptance and release evidence

| Scenario | Required result |
|---|---|
| Wildcard regression | Add a field under an existing wildcard and update the tests to pass. Both CLI and action still report the expansion and exit 1 in check mode. |
| Effective policy | Compare every read pair against `onto explain` and every action grant against discovery. Cover missing purposes, new objects, tag removal, equivalent grants, reordered YAML, changed filters and cross-tenant reassignment. |
| Review boundary | Cover ordinary threshold increases and decreases, the fixed refund cap, complex predicates, reviewer changes and comment-only shared reloads. Verify exact counts and exit codes. |
| Isolation | Run from a nested project with uncommitted changes and no service credentials. Exercise malformed inputs, absent revisions, symlinks and hostile output strings. Verify stable JSON, no secret leakage, no network or source reads during diff and an unchanged working tree. |
| Diagnosis | Exercise absent configuration, unreachable databases, excessive source privileges, missing edit schema, failed reload and recovery. Verify no tables, files or audit events are created. |
| CI and clients | Test clean, reduced, expanded, uncertain and invalid comparisons through the action. Run packaged CLI fixtures on both supported platforms and publish the client evidence table with explicit gaps. |

Keep existing Rust, policy, CLI, shared-service, Compose and release automation checks green. Carry forward the [v0.7.0 manual checklist](../../VALIDATION.md) for first-use timing, offline report accessibility, upgrade rehearsal and operator-provisioned Stripe sandbox validation. Record each independently as passed, failed or skipped.

Deliver diff first, then doctor, the action and client evidence. Defer automatic policy rewrites, arbitrary SQL equivalence proofs, hosted review, live payments and an administration UI.
