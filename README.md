# Onto

[Onto website](https://datashaman.github.io/onto/)

Onto lets people and AI agents query data and make controlled corrections.
Describe your objects, relationships, permissions and actions in `ontology.yaml`.
Use the same rules from the CLI, the browser explorer or an MCP client.

[Compare the CLI and hosted Explorer](docs/interfaces.md) or open [hosted Explorer](https://onto.datashaman.com/explore/) to
[connect a database](docs/shared-service.md#connect-data-in-explorer),
[build a visual pipeline](docs/shared-service.md#build-a-visual-pipeline) and
[monitor refreshes](docs/shared-service.md#pipeline-operations).

## Why use Onto?

- **Describe a change in plain language.** [Ask Author](docs/usage.md#describe-an-ontology-in-plain-language)
  to draft objects, links and rules. Review the resulting permissions before accepting.
- **Review model changes together.** [Share an offline proposal](docs/usage.md#share-and-review-a-proposal)
  and inspect permission changes and downstream dependencies before exporting YAML.
- **Control what each task can see.** A purpose grants access to specific fields.
  Onto checks permissions with [Cedar](https://www.cedarpolicy.com/). SQL returns
  NULL for hidden fields and zero rows for objects with no readable fields.
  Reading an identifier also requires a justification.
- **Trace an investigation.** [Inspect activity runs](docs/usage.md#trace-an-agent-investigation)
  to see which objects an agent queried and follow corrections through approval.
- **Keep source data intact.** Actions specify which fields can change and which
  rules must pass. Onto records edits in SQLite or PostgreSQL and applies them
  when reading the source. You can inspect who changed a record and why.
- **Commit related corrections together.** [Preview and apply a batch](docs/usage.md#commit-several-corrections-together)
  across records and object types. If any step fails, the entire change rolls back.
- **Query across sources.** Use [DataFusion SQL](https://datafusion.apache.org/)
  with REST APIs, Excel, Google Sheets, local CSV, local or S3 Parquet and JSON, and tables from PostgreSQL,
  SQLite, MySQL and MariaDB. [Discover relationships](docs/usage.md#discover-relationships)
  across sources and review suggested links in Author.
- **Publish SQL transforms.** [Plan and test SQL files](docs/usage.md#plan-and-test-sql-transforms), merge keys or replace partitions. Build [local or S3 Parquet files](docs/usage.md#build-sql-transforms-to-parquet) and [database tables](docs/usage.md#publish-to-a-database) in dependency order. Skip unchanged local results.
- **Speed up dashboards.** [Publish PostgreSQL summaries](examples/aggregates/README.md) one tenant and month at a time. Check freshness in the same read and optionally refresh only affected groups.
- **Spot stale data.** [Monitor source freshness](docs/usage.md#monitor-source-freshness)
  and see missed checks in Explorer and MCP.
- **Resolve conflicting records.** [Reconcile identities across sources](docs/usage.md#reconcile-records-across-sources)
  and trace each published value to its source.
- **Check data quality.** [Validate values and links](docs/usage.md#check-data-quality)
  and spot unusual changes against an approved delivery.
- **Catch schema changes.** [Check for schema drift](docs/usage.md#check-for-schema-drift)
  in CI and review column renames before changing access.

For how BI and platform work divide around Onto, see the [intelligence operating model](docs/intelligence-operating-model.md).

## Set up Onto with your AI agent

Paste this into Claude Code, Codex or another agent with terminal access.
You can [read the setup guide](docs/agent-setup.md) first.

```text
Help me answer a question using data I already have. Follow
https://raw.githubusercontent.com/datashaman/onto/main/docs/agent-setup.md

Start by asking what I wish I could find out without piecing together
information by hand. Ask one question at a time. Suggest how my sources
could fit together and agree on a plan with me before accessing them.

Then install Onto, set up a read-only project for my use case, test its
permissions and show me the answer and how to get it again.
```

## Installation

On Apple silicon macOS or x86-64 Linux with glibc 2.38 or newer, install with
[Homebrew](https://github.com/datashaman/homebrew-tap).

```sh
brew install datashaman/tap/onto
onto --version
```

You can also [download a binary and checksum](https://github.com/datashaman/onto/releases/latest)
or [build from source](docs/development.md).

## Try it in 30 seconds

```sh
onto demo
```

Run this from any directory. The demo checks its results using bundled data and
a temporary SQLite database. It ignores your project and service settings.

## Use your own data

With a hosted account, [import a private project](docs/shared-service.md#private-file-projects)
or [import from an approved connection](docs/shared-service.md#import-from-a-connection)
in Explorer. Browse your data, query it with SQL and
[publish a workspace](docs/shared-service.md#publish-a-project-workspace) with selected rows and fields.

### Start locally

Start in an empty project directory with CSV, newline-delimited JSON or
Parquet files in a `data` subdirectory.

```sh
unset ONTO_DIR DATABASE_URL
onto init --guided ./data
```

Choose datasets, confirm a stable key for each and select the fields to
show. Include a non-sensitive key to open individual records. Nothing is
granted by default. Review the plan, save and let Onto run the policy tests.

Choose **y** to open Explorer. Paste the token from the private file named
in the terminal. Stop with Ctrl-C and reopen with `onto serve --local local`.
Keep this server on your machine. For teams, see the [shared service](docs/shared-service.md) and [hosted Explorer](docs/shared-service.md#sign-in-to-hosted-explorer).
Use [Connect data](docs/shared-service.md#connect-data-in-explorer) to explore public databases and approved private sources, preview datasets and share live views.
[Build a visual pipeline](docs/shared-service.md#build-a-visual-pipeline) to join datasets, preview steps and export Parquet, SQLite or native Onto definitions.
[Pipeline operations](docs/shared-service.md#pipeline-operations) shows downstream impact, refresh history and freshness alerts.
For live joins, corrections and scheduled builds, operators can [install a native project](docs/shared-service.md#live-engine-projects).
Operators can [manage people and workspaces](docs/shared-service.md#administer-hosted-explorer) in Explorer.

For scripts, `onto init ./data` creates a project with all reads denied.
[Review the grants and policy tests](docs/usage.md#grant-read-access) before serving.
Run `onto init --help` for examples, or see [guided setup](docs/usage.md#guided-setup)
for spreadsheets and databases and [REST collections](docs/usage.md#read-rest-collections) for APIs.

## Upgrading

Follow the [upgrade guide](docs/upgrades.md) to stop
writers, back up the project and rehearse recovery. Check
[client coverage](docs/compatibility.md) and the
[v1 compatibility guarantees](docs/reference.md#compatibility-for-v1)
before relying on a particular workflow.

## Documentation

| Goal | Guide |
|---|---|
| Connect sources, query records, edit data and review policy changes | [Using Onto](docs/usage.md) |
| Capture local data, compare versions and undo a correction | [Recorded versions](docs/usage.md#recorded-versions) |
| Review upstream changes hidden by corrections | [Source reconciliation](docs/usage.md#review-source-changes) |
| Look up commands, YAML, environment variables and limits | [Reference](docs/reference.md) |
| Look up available tools, arguments and permissions | [MCP tools](docs/mcp-tools.md) |
| Connect an MCP client or use the browser | [Agents and explorer](docs/agents.md) · [Tested clients](docs/compatibility.md) |
| Set up OAuth, tenant access, source permissions and approvals | [Shared service](docs/shared-service.md) · [Deployment](deploy/README.md) |
| Build, test or publish Onto | [Development](docs/development.md) · [Validation](docs/validation.md) |
| Understand design decisions and release criteria | [Specifications](docs/specs/readme.md) |

## Examples

- [Listings](examples/listings/README.md) — browse linked records, preview a price change and inspect the saved edit.
- [Refunds](examples/refunds/README.md) — simulate approvals offline or work with a Stripe sandbox.
- [All examples](examples/README.md), including the GitHub policy review workflow.

## License

[MIT](LICENSE)
