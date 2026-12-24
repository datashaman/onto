# Intelligence operating model

Onto is machinery for delivering governed business intelligence, not a replacement for the professional discipline of business intelligence (BI). The enduring work is to establish trustworthy sources, meaningful business definitions, metrics and aggregates, and to keep them useful as the business changes.

This document proposes an operating model rather than a new feature specification.

## Business intelligence engineering

BI practitioners own the meaning and quality of the intelligence, in collaboration with domain experts and source owners:

- Identify authoritative sources, establish ownership, and agree on quality and freshness requirements.
- Reconcile identities and conflicting records; document provenance and resolve upstream quality issues.
- Model business objects, properties, relationships and derived objects.
- Define metrics with explicit grain, dimensions, filters, time windows, units and aggregation rules. Agree on definitions with business stakeholders and validate results against authoritative figures.
- Establish reusable aggregates and their refresh and reconciliation requirements.
- Maintain ontology definitions, business rules, purposes and policy tests as the business evolves, in collaboration with governance owners.

The deliverable is a trusted, executable representation of business knowledge, not merely a report. Existing BI developers, analysts and analytics engineers bring relevant skills to this work.

## Intelligence platform engineering

Platform practitioners own the machinery that delivers intelligence:

- Develop and maintain connectors and source adapters.
- Extend query, aggregation and publication capabilities.
- Maintain authorization, controlled actions, auditability and interfaces.
- Ensure reliability, performance, scalability, security and observability.
- Maintain CLI, Explorer and MCP interfaces and develop integrations with other consumption tools as requirements emerge.
- Test, release and maintain the platform.

Ideally, onboarding a business domain or changing a metric should not require changing Onto's implementation. A new technical capability belongs in the platform; a new business definition belongs in the governed project configuration. Today `ontology.yaml` covers objects, links, purposes, actions, rules, freshness, data quality checks and materialized objects. Metric definitions record ownership, units, grain, time windows, inclusion and rollup alongside governed output fields. Reviewed SQL or source views implement the calculation. A new source type still needs a platform change.

## Two development lifecycles

Typical business intelligence engineering changes:

- Agree on a revenue metric.
- Correct a customer definition.
- Define a daily aggregate and freshness target.
- Onboard a business domain.
- Reconcile figures with source owners.
- Maintain business rules and policy tests.

Typical platform engineering changes:

- Add a database connector or source type.
- Extend query capabilities.
- Improve aggregate refresh performance.
- Improve observability.
- Release platform versions.

The distinction is about accountability, not necessarily separate teams. Source onboarding, security and data quality require collaboration.

## Consumption and dashboards

Dashboards are one interface to intelligence, alongside AI agents and operational applications. Onto need not become a full visualization product to support dashboard use cases.

Onto already documents a browser Explorer, CLI and MCP access, as well as [publishing PostgreSQL summaries for dashboards](../examples/aggregates/README.md). External visualization tools can consume published summaries where suitable; their access controls and freshness guarantees must be considered separately from Onto's query-time policies.

Possible future approaches include external dashboard integrations, lightweight declarative dashboard rendering, and agent-generated visualizations. These are options, not commitments or claims of existing native integrations.

Dashboard definitions can themselves capture business knowledge: relevant metrics and dimensions, appropriate visualizations, intervention thresholds and permitted actions. Keeping metric meaning independent of the presentation interface helps humans and agents interpret the same business consistently.

## Existing foundations

- [Using Onto](usage.md): source freshness, reconciliation, data quality, schema drift, queries and policy tests.
- [Aggregate publication example](../examples/aggregates/README.md): published summaries and refresh.
- [Agents and Explorer](agents.md): consumption interfaces.
- [Development](development.md): platform development.

AI can reduce the effort of producing queries, reports and applications, but it cannot remove the need for accountable business definitions and trusted data. The value of BI engineering shifts from producing reports to producing trustworthy intelligence; platform engineering maintains the machinery that makes that intelligence available.
