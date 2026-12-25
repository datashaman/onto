# Compare Onto with other tools

Choose Onto when people or AI agents need to **read linked records and make a narrowly defined correction** across existing data sources. A project describes the objects, relationships, permissions and allowed changes in `ontology.yaml`. You can try it locally with `onto demo` before setting up a shared service.

If you need a complete application platform, a warehouse transformation framework or a dashboard builder, start with the corresponding tool below. Several can work alongside Onto.

## Onto and Palantir Foundry

Both model business objects, relationships and actions. Consider a support team that needs to correct a listing price without revealing the agent’s phone number.

| Decision | Palantir Foundry | Onto |
|---|---|---|
| What does the team build? | A [Workshop application](https://www.palantir.com/docs/foundry/workshop/overview/) can present objects and actions in a custom review workflow. | Define the listing, agent link and price action in YAML. Use the built-in Explorer, CLI or an [MCP client](agent-setup.md). |
| What happens to a price change? | The [Ontology combines backing data and object edits](https://www.palantir.com/docs/foundry/object-edits/overview). Materializations can make the result available to downstream consumers. | Onto stores the correction in SQLite or PostgreSQL and applies it on reads. A report reading the original file still sees the old price. |
| How do users get access? | Configure [Ontology permissions](https://www.palantir.com/docs/foundry/object-permissioning/overview/) alongside application access. | Grant the maintenance purpose access to price and the correction action. Omit phone access. For multiple users, [bind authenticated identities to purposes](shared-service.md). |

**Choose Foundry** when building and deploying custom operational applications on an integrated platform is central to the project. **Choose Onto** when the team can use a standard record explorer or an existing agent client and wants to review the data model and access rules together in Git.

Try the [listing walkthrough](../examples/listings/README.md#correct-a-listing-price). Check that the phone stays hidden, a negative price fails and a valid correction changes the street total. If another system must receive the new price, decide how to [publish the corrected result](usage.md#build-sql-transforms-to-parquet). A successful correction alone leaves that system unchanged.

## Open-source ontology projects

These projects use the word *ontology* for different jobs. The links describe each project's own scope. Check implementation status before relying on a proposed feature.

- **[OpenFoundry](https://github.com/smilebank7/OpenFoundry)** describes a modular platform with a shared ontology across separate data tools. Evaluate it if you want to assemble and operate that stack. Onto starts with one executable and a project file.
- **[Foundry Ontology Open](https://github.com/cloudbadal007/foundry-ontology-open)** offers a Python library for object, link and action types, an MCP server and OWL and SHACL export. Consider it when embedding the model in Python or exchanging it with standards-based tools. Onto runs a YAML project against existing sources and records corrections for subsequent reads.
- **[Ontop](https://ontop-vkg.org/guide/)** maps relational data to a virtual RDF graph and translates SPARQL into SQL. Choose it when clients already speak SPARQL. Onto exposes linked records, DataFusion SQL and [purpose-specific MCP tools](mcp-tools.md).

## Open-source tools for part of the workflow

| If the main job is… | Start with | Where Onto fits |
|---|---|---|
| Build and test warehouse models | [dbt Core](https://github.com/dbt-labs/dbt-core) | Keep existing models and expose their output tables as objects. For a smaller cross-source project, Onto can [plan, test and build SQL files](usage.md#plan-and-test-sql-transforms) itself. |
| Schedule work across systems | [Dagster](https://github.com/dagster-io/dagster) | Let the orchestrator run source checks, transform tests and publication in order. `onto build --all` orders the transforms within one project. |
| Serve consistent measures and dimensions to BI clients | [Cube Core](https://github.com/cube-js/cube) | Use Cube for a shared analytics API and caching. Onto can [define and test metrics](usage.md#define-a-metric) and let an operator inspect and correct the underlying records. |
| Build interactive dashboards | [Apache Superset](https://superset.apache.org/) | Point a dashboard at a published database table. Use Onto to [check source quality](usage.md#check-data-quality) before publishing. |
| Discover datasets and trace lineage across a company | [DataHub](https://github.com/datahub-project/datahub) | Use the catalog to find the dataset and its dependencies. Use Onto to [investigate individual records](usage.md#trace-an-agent-investigation) and review changes. |

## Check the boundaries before a pilot

- **BI practitioners** can compare a published total with a known result, correct one record and repeat the check after a rebuild. Run `onto test transforms` explicitly before publishing. A successful build alone does not establish that the business definition is correct.
- **Platform practitioners** can test an allowed read and a denied read using the intended client identity. A local operator can select a purpose. Use the [shared service](shared-service.md) for authenticated access and restrict direct access to source files and published tables separately.

These comparisons describe documented workflows, without performance benchmarks or claims of feature parity. The suggested combinations use ordinary tables or CLI commands and do not assume dedicated integrations.
