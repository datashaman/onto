# Connect agents and open the explorer

Choose [stdio](#agents-mcp) for a client-managed subprocess, [local HTTP](#explore-a-local-project)
for one user's browser and agents, or [shared HTTP](shared-service.md) for a team.

See the [MCP tool list](mcp-tools.md) for arguments and availability by connection.

## Agents (MCP)

Configure your client to run `onto mcp <purpose>` with `ONTO_DIR` pointing to the project.
The operator fixes the purpose at startup. The client gets `describe`, `query`, `get`
and an `act_<Action>` tool for each permitted action. See the
[Claude Code example](../examples/listings/README.md#connect-claude-code).

The server enforces the same permissions and action rules as the CLI. Agent edits are logged as
`<user> via mcp`. Tools carry MCP annotations (read-only vs destructive) so clients can decide
what needs approval.

## Explore a local project

[Guided setup](usage.md#guided-setup) can launch Explorer directly.
Temporary worksheet previews only support browsing the selected fields.
Save a project with confirmed keys before connecting an agent.

From a [configured project](usage.md), review the grants and run `onto test`.
Choose a purpose explicitly when several exist. For a project with a single purpose, run

```sh
onto serve --local
```

Open the printed **Explorer** URL. Read the private file named in the printed
`cat` command, paste its contents into **Access token** and choose **Connect**.

**Agents with the same token can run advertised actions directly, bypassing browser confirmation.**
Use the [read-only starter](../examples/listings/README.md#explore-a-local-project)
to try the explorer with synthetic data.

- **Records** shows ten rows per page. Search and filter apply across the
  displayed columns on all pages. Select a column heading to sort. CSV
  values sort as text. A hidden or protected key leaves the preview read-only
  without links to individual records. **Back** restores the search, filter,
  sort and page. If the selected row is gone, focus returns to the heading.
  **Clear filters** keeps the sort. **First page** returns to the start
  when a later page empties. **Reload** checks an empty source again.
  **Retry** repeats a failed read without resubmitting an edit.
- **By key** opens a known record. Use **View JSON** for the raw response.
  Supply a justification for a single read when required.
- **Incoming** on a record groups other records that point to it. Open a
  named relationship to load the first page. Back restores the previous page.
- **Graph** lets you follow incoming and outgoing links without fetching
  records. Arrows point from the declaring object to the target. Select a
  node or its entry under **Browse records** to open Records.
- **SQL query** lets you run a custom read.

Local HTTP also offers `preview_<Action>` with the same inputs as
`act_<Action>` and `confirm_<Action>` with only the returned
`preview_id`. Each confirmation consumes one preview. These tools require
ordinary read access to the key and every edited field. Actions requiring
approval or provider execution stay outside the playground. See the
[action contract](specs/action-playground.md) for error handling.

## Incoming records

Local HTTP `describe` includes the joining field `via` on visible links.
Call the read-only `incoming` tool with the declaring object, link name and
target key. For example, to find the starter listings managed by Agent 7, send

```json
{"source":"Listing","link":"agent","key":"7"}
```

The source key, joining field and target key must all be readable without
justification. The server returns `rows` with up to four fields per record
as exact text or null, ordered by the source key. Pass the integer `next` as
`offset` for the next ten records. Stop when `next` is null. Live data can shift
between pages. Use the same optional `version` on every page and `get_at` for
historical details. The explorer carries the version through links automatically.

## Recorded versions

After [snapshot creation](usage.md#recorded-versions), reconnect to refresh the tool list.
Local HTTP adds `timeline`, `get_at`, `changes`, `impact` and `undo_preview`.
Each takes `object` and `key`. Pass the returned `next` as `before` for the next
page of up to ten visible versions. Use `version` with `get_at` and supply a fresh
`justification` for identifier access. Compare using `from` and `to`.

For an eligible edit, send its `version` and a new `reason` to `undo_preview`.
Review the returned values and use the named action’s existing confirmation tool
with the single-use `preview_id`. Historical reads never invoke an action.
The full event stream and operator history remain CLI-only.

### Source reconciliation tools

Authenticated local HTTP clients can [review source changes](usage.md#review-source-changes)
after tracking starts. The CLI only lists differences.

1. Call `conflicts` with no arguments or with both `object` and `key`. Each page
   has up to ten visible items. Pass `next` as a decimal string in `offset`.
   Proceed only when `status` is `current`. A null `baseline` means unknown.
2. Send the item's `object`, `key`, `field` and `snapshot` to `reconcile_preview`
   with an offered `action`, a nonblank `reason` and a `decision` of `keep`,
   `accept` or `replace`. Only replace takes `value`, a string to preserve exact
   decimals and leading zeroes. An empty action list means read-only.
3. Review the result and ask for explicit confirmation. Call `reconcile_confirm`
   with only `preview_id` in the same session within five minutes. Use
   `cancel_preview` when discarding a draft. Starting another preview supersedes
   the previous one, including action and undo previews.
4. Save the `recorded` receipt. After a conflict, list again and reconsider.
   After a lost reply, have the operator check history before trying again.

## Connect a local HTTP client

To connect an agent, run the printed `export ONTO_LOCAL_TOKEN` command in a
second terminal. Use the printed Codex configuration or Claude Code registration
and start the client in that shell. Check `/mcp`. Onto changes no client settings.
When done, remove the Codex block or run `claude mcp remove onto` in the client
project, then `unset ONTO_LOCAL_TOKEN`. See [tested clients](compatibility.md).

## Token and session safety

Use local HTTP only on one trusted user's machine. Never proxy, tunnel or publish
the port. Local audit uses the OS environment. The token gives no individual
identity. Each launch inherits the environment, including `DATABASE_URL` if set
for PostgreSQL edits. Otherwise edits persist in `.onto/edits.sqlite`. If a reply
is lost, inspect `onto history <Object> <key>` before repeating an edit.

Refreshing clears results and reconnects using the token in this tab’s
`sessionStorage`. If storage is blocked, enter the token again after refreshing.
Use **Disconnect** to clear it explicitly. Browsers may restore closed tabs
or copy their storage when duplicating them. Ctrl-C stops the server and removes
the token file on normal exit. Restart for policy or purpose changes. SIGHUP
does nothing locally. Load the new token and update client URLs on restart.
Set `ONTO_LISTEN=127.0.0.1:8787` to keep the port fixed.
[Service limits](../deploy/README.md#service-limits) apply to HTTP requests.

## Move to shared access

Stop local serving before adding a security block. Follow the
[deployment kit](../deploy/README.md) and [security contract](specs/security.md)
to configure tenant keys, OAuth assignments, HTTPS and a separate PostgreSQL
edit store. Local identities and edits do not migrate automatically.
