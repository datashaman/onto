# Product specifications

Onto lets teams define business data, test who can see or change it, and publish results for dashboards and AI agents. Start with the [BI and platform roles](../intelligence-operating-model.md) to see who owns each part of that work.

## Current guides

| Task | Where to start |
|---|---|
| Work in [hosted Explorer](../interfaces.md) | [Connect live data](../shared-service.md#connect-data-in-explorer), [build a pipeline](../shared-service.md#build-a-visual-pipeline) and [monitor runs](../shared-service.md#pipeline-operations). |
| Model business data | [Connect sources](../usage.md#guided-setup), [discover relationships](../usage.md#discover-relationships) and [check data quality](../usage.md#check-data-quality). |
| Build SQL transforms | [Plan and test dependencies](../usage.md#plan-and-test-sql-transforms), [merge by key or replace partitions](../usage.md#merge-keys-or-replace-partitions) and publish to [Parquet](../usage.md#build-sql-transforms-to-parquet), [S3](../usage.md#publish-to-s3) or [a database](../usage.md#publish-to-a-database). |
| Deliver trusted metrics | [Define a metric](../usage.md#define-a-metric), [check dashboard inputs](../usage.md#gate-dashboard-reads-on-source-quality) and [refresh aggregates](../../examples/aggregates/README.md). |
| Give agents access | [Review policy changes](../usage.md#review-policy-changes), [connect a client](../agent-setup.md) and [check which MCP tools it can use](../mcp-tools.md). |
| Operate a shared service | [Deploy Onto](../../deploy/README.md), [review corrections](../shared-service.md#review-shared-corrections) and [plan upgrades](../upgrades.md). |

See the [CLI and ontology reference](../reference.md) for supported options and the [release notes](https://github.com/datashaman/onto/releases) for changes by version.

## Design archive

The [original product plan](original-plan.md) and the specifications below record design decisions and acceptance criteria through v1.3.0. Draft labels and proposed commands reflect when each document was written. Later releases are covered in the guides and release notes above.

### Dashboards and compatibility

- [Dashboard reads and incremental refreshes](dashboard-refresh.md) and [materialized aggregates](materialized-aggregates.md)
- [Stable release guarantees](stable-release.md) and [release hardening](release-hardening.md)

### Sources and data quality

- [Relational databases](relational-sources.md), [spreadsheets](spreadsheet-sources.md), [Google authentication](google-auth.md) and [HTTP sources](http-sources.md)
- [Schema drift](schema-drift.md), [source freshness](source-freshness.md) and [data quality rules](data-quality.md)
- [Cross-source identity matching](cross-source-reconciliation.md), [record history](temporal-ontology.md) and [reconciling corrections with upstream changes](source-reconciliation.md)

### Authoring and exploration

- [First-run usability](first-run-usability.md), [guided onboarding](guided-onboarding.md) and [relationship discovery](relationship-discovery.md)
- [Visual authoring](visual-ontology-authoring.md) and [natural language authoring](natural-language-authoring.md)
- [Local serving](local-serving.md), [Explorer](explorer.md), [graph navigation](ontology-exploration.md) and [action playground](action-playground.md)

### Access and operations

- [Identity and isolation](security.md), [shared edits](edits.md) and [policy review](policy-safety.md)
- [Human approvals](approvals.md), [sandbox refunds](execution.md) and [adoption walkthroughs](adoption.md)
- [Production readiness](production.md)
