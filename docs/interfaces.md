# Capability matrix and parity gaps

## Capability matrix

Compare the native CLI with hosted Explorer in Onto 1.46.0. **Yes** assumes access to the data. **Limited** means the browser supports only part of the task. **Grant** requires an operator to configure access. **No** means hosted Explorer has no control for that task.

| Capability | Native CLI | Hosted Explorer |
|---|---|---|
| Browse records and follow links | Yes | Yes |
| Import a native project | Yes | **Limited** to matching file projects with local full reads and no actions |
| Compare access between two purposes | Yes | **No** |
| Discover candidate relationships | Yes | **No** |
| Build and publish SQL results | Yes | **Limited** to one owned project in the visual editor. External writes require approved destinations. |
| Check required, unique and nonnegative fields | Yes | Yes, on project workspaces |
| Approve an anomaly baseline | Yes | **No** |
| Compare schemas against a saved baseline | Yes | **No** |
| Decide identity matches | Yes | **No**. Managed projects can show identity history. |
| Correct managed records | Yes | **Grant** for corrections |
| Audit identifiers or rebuild current edits | Yes | **Grant** for each operation on a managed project |
| Export a shared tenant inspection | Yes | **No** |

## Remaining parity gaps

- **Project portability.** A ZIP cannot bring arbitrary policies, external sources, actions or SQL definitions into the hosted editor. Ask an operator to [install the native project](shared-service.md#live-engine-projects) to run those definitions.
- **Access review.** The workspace draft shows how access changes on publication. To [compare two purposes](usage.md#compare-purposes), run `onto compare` locally.
- **Relationships.** The graph shows declared links. Run `onto discover --links` locally to suggest new ones. To decide identity matches, use [interactive review](reference.md#onto-reconcile) or open local Explorer with `onto serve --local`.
- **Publishing.** Hosted publication uses a saved snapshot up to 8 MiB. The 32 MiB limit applies to downloads. For larger writes or scheduled publication, use a [managed build](shared-service.md#publish-a-saved-result).
- **Monitoring.** Workspace rules cannot approve an anomaly baseline or compare source schemas. Use [`onto status --promote`](usage.md#check-data-quality) and [`onto drift`](usage.md#check-for-schema-drift) respectively.
- **Tenant inspection.** Personal activity covers the last 100 operations per project. For a tenant export, run [`onto inspect`](reference.md#onto-inspect) with the appropriate access.

## Choose an interface

Start with the task and the data you can access. The [CLI](reference.md) runs against a native project. Local Explorer runs alongside it with `onto serve --local`. On a hosted installation, check which project or workspace you opened before looking for a control.

| Task | Native CLI | Hosted Explorer |
|---|---|---|
| Start a project | `demo`, `init`, `auth`, `author` | [Import or export a file project](shared-service.md#move-a-file-project-between-explorer-and-the-cli) or [connect a database, S3 or Google Sheets](shared-service.md#connect-data-in-explorer). Use local Author for the full YAML draft. |
| Check configuration and permissions | `doctor`, `test`, `explain`, `policies`, `compare`, `diff` | [Review workspace access and validate drafts](shared-service.md#publish-a-project-workspace). Operators can test installed builds. Review Cedar and compare purpose changes locally before deployment. |
| Explore records | `get`, `query`, `metrics`, `discover` | Browse, query and follow links. Define [workspace metrics](shared-service.md#define-a-metric-for-workspace-members) on private projects. Run relationship discovery locally. |
| Transform and publish | `build`, `refresh` | [Visual pipelines](shared-service.md#build-a-visual-pipeline) start from one owned project. Downloads support Parquet and SQLite up to 32 MiB. [Publish a saved result](shared-service.md#publish-a-saved-result) to approved S3, PostgreSQL or MySQL destinations. Use a managed build for larger external results. |
| Monitor sources | `status`, `drift`, `runs` | [Workspace rules](shared-service.md#check-workspace-data-quality) check required, unique and nonnegative fields. [Pipeline operations](shared-service.md#pipeline-operations) show freshness, dependencies and recent runs. Use the CLI to approve a quality baseline or check schema drift. |
| Correct data | `act`, `approvals`, `conflicts`, `reconcile` | Managed projects require a correction grant. [Shared corrections, approval decisions and refund reconciliation](shared-service.md#review-shared-changes-in-explorer) require operator setup. Use local Explorer to decide identity matches. |
| Investigate changes | `history`, `snapshot`, `changes`, `events`, `audit` | Managed projects can grant edit history, identity history and source conflict reports. Use [Activity and diagnostics](shared-service.md#inspect-activity-and-recover-managed-edits) for recent operations and managed identifier audit. |
| Operate the service | `serve`, `mcp`, `projection`, `inspect` | [Administer access](shared-service.md#administer-hosted-explorer) in the console. Managed operators can check connections and verify or rebuild edits. Use the CLI for shared tenant exports. |

## Which workspace did I open?

- **Private project** — You own the imported snapshot or live connection. Publish a workspace to let assigned members read it. A published view does not transfer credentials.
- **Managed engine project** — An operator installs a native project and grants access by identity. Reading, correcting and operating builds have separate permissions.
- **Shared MCP workspace** — The browser forwards the tools below. [Operator-enabled actions](shared-service.md#review-shared-changes-in-explorer) can also use `preview_<Action>` and `act_<Action>`. For other [MCP tools](mcp-tools.md), [connect an authorized client](shared-service.md#sign-in-to-hosted-explorer). The server still checks your purpose.

Browser tools: `describe`, `query`, `get`, `list_runs`, `get_run`, `approval_status`.

[Hosted project MCP](shared-service.md#connect-an-agent-to-a-hosted-project) uses a separate client and project grant.

Project MCP tools: `describe`, `get`, `query`.

## From a browser pipeline to a native build

[Export the definition](shared-service.md#build-files-and-export-definitions), review its sources and configure credentials on the machine running Onto. [Plan and test the transform](usage.md#plan-and-test-sql-transforms) before publishing to [S3](usage.md#publish-to-s3) or [a database](usage.md#publish-to-a-database). A downloaded result is a point-in-time copy. Rebuild it when the source changes.
