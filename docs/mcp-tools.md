# MCP tools

Every Onto MCP session offers **`describe`**, **`query`** and **`get`**.
[Hosted project MCP](shared-service.md#connect-an-agent-to-a-hosted-project) exposes just those three read tools.
Use native MCP for activity tools.
The other tools depend on the connection, project and permissions.
Start with [client setup](agents.md#agents-mcp) if you haven't connected yet.

## Discover your tools

After initialization, send the MCP request below. Each entry in
`result.tools` gives the tool name, description and `inputSchema` for this session.

```json
{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}
```

Then call `describe` to see which objects, fields, links, metrics and actions
your purpose can use.

```json
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"describe","arguments":{}}}
```

For example, in the [listings project](../examples/listings/README.md),
`onto mcp listing-maintenance` adds `act_CorrectPrice`. The `agent-outreach` purpose has no correction tool.

## Activity runs

| Tool | Arguments | What it does |
|---|---|---|
| `start_run` | `objective` | Start a journal with a short, non-sensitive objective (1–512 bytes). |
| `list_runs` | None | Show your latest 100 runs for this purpose. |
| `get_run` | `run_id` | Return the journal, including ordered events. |
| `complete_run` | `run_id`, `status`, optional `conclusion` | Close once as `completed`, `failed`, `interrupted` or `abandoned`. The optional caller statement can be up to 2,048 bytes. |

Pass the returned `run_id` on each operation you want to record. Look for
`x-onto-activity: true` on the input property. An action with an existing
business field named `run_id` keeps its original meaning and cannot be
attached this way. The run must belong to the same actor and purpose and,
in shared mode, the same dataset, tenant and client. Journals survive
reconnections. See [the worked example](usage.md#trace-an-agent-investigation).

## Read data

These tools work over stdio, local HTTP and shared HTTP.
Arguments in brackets are optional. Pass record keys as strings.

| Tool | Arguments | What it does |
|---|---|---|
| `describe` | None | Discover the schema and permissions for this purpose. |
| `query` | `sql`, [`format`], [`justification`] | Run read-only DataFusion SQL. Use lowercase object names as tables. The default format is `table`. Use `json` for rows with null fields omitted. |
| `get` | `object`, `key`, [`justification`] | Fetch one record and follow its links one step. Hidden fields are omitted. |

Supply a `justification` when reading permitted identifier fields. Onto audits
those reads. A justification cannot grant access to a denied field.

## Follow links and check sources

| Tool | Available when | Arguments and result |
|---|---|---|
| `incoming` | Local HTTP | Find records pointing to `key` through a `link` on the `source` object. Pass the returned `next` as an integer `offset`. Optionally pin a `version`. [Example](agents.md#incoming-records) |
| `reconcile_provenance` | A reconciliation view has a readable ID | Pass `view`, `id` and `field` to inspect the sources behind a readable unified value. [Identity matching](usage.md#reconcile-records-across-sources) |
| `query_fresh` | Shared HTTP with a readable published-summary definition | Pass `object`, `sql`, `from_month` and `through_month` to check coverage and read the summary in one snapshot. Both months are inclusive (`YYYY-MM`). Optional `format` and `justification` work as in `query`. [Dashboard example](../examples/aggregates/README.md#require-fresh-coverage-in-one-read) |

## Change records and check approvals

Replace `<Action>` with the exact action name from your project.
**Ask for confirmation before calling a tool that saves or submits a change.**
An agent with permission can call the action directly, even when a preview is available.

| Tool | Available when | What to send |
|---|---|---|
| `act_<Action>` | The purpose permits the action | Send `key`, `reason` and the action's fields. This can save an edit, submit it for review or request a sandbox refund. |
| `preview_<Action>` | Eligible local HTTP corrections or shared actions with approval configured | Validate without committing. Send the action arguments without `idempotency_key`. |
| `confirm_<Action>` | Eligible local HTTP corrections | Send the single-use `preview_id` to record the reviewed correction in the same session. |
| `approval_status` | A permitted action has approval configured | Send `approval_id` to check the outcome. Only `recorded` confirms an edit and only `refunded` confirms a sandbox refund. |

For [local previews](agents.md#explore-a-local-project), the key and all edited
fields must be readable without justification. A new preview replaces the last one.

For [shared actions](shared-service.md#correct-a-record-over-http-mcp), include
`expected_version` from the top-level `get` result's `_meta["onto/recordVersion"]`.
For submission, also send a fresh UUID as `idempotency_key`. Retry an unchanged
request with the same key. A shared preview does not submit the action.

## Commit a batch

If this purpose has an action without approval or external execution, the
server offers two more tools. Inspect the `action` enum under `steps.items`
in the advertised schema to see eligible names. Use the `act_<Action>`
schema for each action's editable fields.

| Tool | What to send | Result |
|---|---|---|
| `check_batch` | `steps` and `reason` | Validate without writing corrections. Returns `preview` and a count. |
| `apply_batch` | Same arguments, plus one `idempotency_key` UUID in shared mode | Commit together. Only `recorded` confirms success. |

Use the [local batch format](usage.md#commit-several-corrections-together).
In shared mode, first call `get` on each target. Add its `onto/recordVersion`
as `expected_version` on that step, outside `params`. Preserve step order.
A shared commit returns one receipt per step in input order. After a lost
reply, retry the identical request with the same UUID. Changed inputs can
return `idempotency_mismatch`. On `conflict`, reread every target and
reconsider the entire change before submitting a new intent with a new UUID.

You can include a `run_id` at the top level on either tool. A successful
commit records the local batch ID or shared receipt list in the run.

## Inspect recorded versions

Local HTTP adds the following tools once [version tracking](agents.md#recorded-versions)
starts. Reconnect after creating the first snapshot to refresh discovery.

| Tool | Arguments | What it does |
|---|---|---|
| `timeline` | `object`, `key`, [`before`] | List visible versions newest first. Pass `next` as `before` for another page. |
| `get_at` | `object`, `key`, `version`, [`justification`] | Read a record and its links at that version. |
| `changes` | `object`, `key`, `from`, `to` | Compare visible fields between versions. |
| `impact` | `object`, `key`, `from`, `to` | Compare derived results the caller can read independently. |
| `undo_preview` | `object`, `key`, `version`, `reason` | Preview a reversal of the latest eligible correction. Use the named action's `confirm_<Action>` to save it. |

## Review source changes

These tools also require local HTTP with version tracking.
Follow the [source review workflow](agents.md#source-reconciliation-tools) when
upstream data changes under a saved correction.

| Tool | What to send |
|---|---|
| `conflicts` | Use no arguments for all visible conflicts, or pass `object` and `key` together. For another page, pass `next` as a decimal string in `offset`. |
| `reconcile_preview` | Send `object`, `key`, `field`, `snapshot`, `action`, `reason` and a `decision` of `keep`, `accept` or `replace`. Only `replace` takes `value` as exact text. |
| `reconcile_confirm` | After review, send the single-use `preview_id` in the same session to record the decision. |
| `cancel_preview` | Use no arguments to discard the current preview. |
