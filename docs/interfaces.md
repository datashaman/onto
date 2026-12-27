# Capability matrix and parity gaps

## Capability matrix

Compare the native CLI with hosted Explorer in Onto 1.47.0. **Yes** assumes access to the data. **Grant** requires an operator to configure access.

| Capability | Native CLI | Hosted Explorer |
|---|---|---|
| Browse records and follow links | Yes | Yes |
| Import a native project | Yes | Yes · [Import a private native ZIP](shared-service.md#import-a-private-native-zip) |
| Compare access between two purposes | Yes | Yes on private ZIPs · Compare purposes |
| Discover candidate relationships | Yes | Yes on private ZIPs · Suggest links |
| Build and publish SQL results | Yes | Yes for private builds · External publication requires an assigned writer |
| Check required, unique and nonnegative fields | Yes | Yes, on project workspaces |
| Approve an anomaly baseline | Yes | **Grant** · Refresh quality, then Approve baseline |
| Compare schemas against a saved baseline | Yes | **Grant** · Save schema and Check schema drift |
| Decide identity matches | Yes | **Grant** · Reconcile records on a unified view |
| Correct managed records | Yes | **Grant** for corrections |
| Audit identifiers or rebuild current edits | Yes | **Grant** for each operation on a managed project |
| Export a shared tenant inspection | Yes | **Grant** · Export tenant inspection for a fixed tenant |

## Remaining parity gaps

All tasks above have a hosted path. The project type determines what you can do.

- **Private snapshots** use the [restricted file importer](shared-service.md#move-a-file-project-between-explorer-and-the-cli). The visual editor starts with one project. Its saved results are limited to 8 MiB and downloads to 32 MiB.
- **Private native projects** support [self-service ZIP imports](shared-service.md#import-a-private-native-zip), local policies, links and SQL. Edit YAML outside Explorer. Scheduled builds save private files. You can manually publish a reviewed Parquet result to an authorized destination.
- **Managed projects** support direct access to external sources and scheduled external writes. Operators configure the credentials and grants.
- **Operator reports** use [separate grants](shared-service.md#review-native-projects-in-explorer). Text reports stop at 32,000 characters. Use the CLI for longer reports, interactive schema rename review and jobs exceeding the hosted limits.

## Choose an interface

Start with the task and the data you can access. The [CLI](reference.md) runs against a native project. Local Explorer runs alongside it with `onto serve --local`. On a hosted installation, check which project or workspace you opened before looking for a control.

| Task | Native CLI | Hosted Explorer |
|---|---|---|
| Start a project | `demo`, `init`, `auth`, `author` | [Import or export a file project](shared-service.md#move-a-file-project-between-explorer-and-the-cli) or [connect a database, S3 or Google Sheets](shared-service.md#connect-data-in-explorer). Use local Author for the full YAML draft. |
| Check configuration and permissions | `doctor`, `test`, `explain`, `policies`, `compare`, `diff` | [Review workspace access and validate drafts](shared-service.md#publish-a-project-workspace). Operators can test installed builds. Use Compare purposes to review access. Review Cedar locally. |
| Explore records | `get`, `query`, `metrics`, `discover` | Browse, query and follow links. Define [workspace metrics](shared-service.md#define-a-metric-for-workspace-members) on private projects. Select Suggest links on a private native or managed project. |
| Transform and publish | `build`, `refresh` | [Visual pipelines](shared-service.md#build-a-visual-pipeline) start from one owned project. Downloads support Parquet and SQLite up to 32 MiB. [Publish a saved result](shared-service.md#publish-a-saved-result) to approved S3, PostgreSQL or MySQL destinations. Use a managed build for larger external results. |
| Monitor sources | `status`, `drift`, `runs` | [Workspace rules](shared-service.md#check-workspace-data-quality) check required, unique and nonnegative fields. [Pipeline operations](shared-service.md#pipeline-operations) show freshness, dependencies and recent runs. Use Activity and diagnostics for quality baselines and schema drift. |
| Correct data | `act`, `approvals`, `conflicts`, `reconcile` | Managed projects require a correction grant. [Shared corrections, approval decisions and refund reconciliation](shared-service.md#review-shared-changes-in-explorer) require operator setup. Use Reconcile records for identity decisions. |
| Investigate changes | `history`, `snapshot`, `changes`, `events`, `audit` | Managed projects can grant edit history, identity history and source conflict reports. Use [Activity and diagnostics](shared-service.md#inspect-activity-and-recover-managed-edits) for recent operations and managed identifier audit. |
| Operate the service | `serve`, `mcp`, `projection`, `inspect` | [Administer access](shared-service.md#administer-hosted-explorer) in the console. Managed operators can check connections and verify or rebuild edits. Use Export tenant inspection for an assigned tenant. |

## Which workspace did I open?

- **Private project** — You own the imported snapshot or live connection. Publish a workspace to let assigned members read it. A published view does not transfer credentials.
- **Managed engine project** — An operator installs a native project and grants access by identity. Reading, correcting and operating builds have separate permissions.
- **Shared MCP workspace** — The browser forwards the tools below. [Operator-enabled actions](shared-service.md#review-shared-changes-in-explorer) can also use `preview_<Action>` and `act_<Action>`. For other [MCP tools](mcp-tools.md), [connect an authorized client](shared-service.md#sign-in-to-hosted-explorer). The server still checks your purpose.

Browser tools: `describe`, `query`, `get`, `list_runs`, `get_run`, `approval_status`.

[Hosted project MCP](shared-service.md#connect-an-agent-to-a-hosted-project) uses a separate client and project grant.

Project MCP tools: `describe`, `get`, `query`.

## From a browser pipeline to a native build

[Export the definition](shared-service.md#build-files-and-export-definitions), review its sources and configure credentials on the machine running Onto. [Plan and test the transform](usage.md#plan-and-test-sql-transforms) before publishing to [S3](usage.md#publish-to-s3) or [a database](usage.md#publish-to-a-database). A downloaded result is a point-in-time copy. Rebuild it when the source changes.
