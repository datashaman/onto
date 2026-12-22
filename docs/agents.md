# Connect agents and open the explorer

Choose [stdio](#agents-mcp) for a client-managed subprocess, [local HTTP](#explore-a-local-project)
for one user's browser and agents, or [shared HTTP](shared-service.md) for a team.

## Agents (MCP)

Configure your client to run `onto mcp <purpose>` with `ONTO_DIR` pointing to the project.
The operator fixes the purpose at startup. The client gets `describe`, `query`, `get`
and an `act_<Action>` tool for each permitted action. See the
[Claude Code example](../examples/listings/README.md#connect-claude-code).

The server enforces the same permissions and action rules as the CLI. Agent edits are logged as
`<user> via mcp`. Tools carry MCP annotations (read-only vs destructive) so clients can decide
what needs approval.

## Explore a local project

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
  without links to individual records.
- **By key** opens a known record. Use **View JSON** for the raw response.
  Supply a justification for a single read when required.
- **Graph** maps visible objects and their named links. Select a node or
  its entry in the list to browse records.
- **SQL query** lets you run a custom read.

Local HTTP also offers `preview_<Action>` with the same inputs as
`act_<Action>` and `confirm_<Action>` with only the returned
`preview_id`. Each confirmation consumes one preview. These tools require
ordinary read access to the key and every edited field. Actions requiring
approval or provider execution stay outside the playground. See the
[action contract](specs/action-playground.md) for error handling.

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
