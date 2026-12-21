# Onto v0.10.0 — Serve a local ontology

**Draft for review · 21 December 2026**

A developer with Onto installed should be able to start in an empty directory, inspect the fields an agent can see and fetch a synthetic listing over HTTP in **under two minutes**. The first run needs no account, model, repository checkout, Docker, OAuth server or external database. Time the browser exercise separately from installing or configuring an MCP client.

The commands below are proposals. Keep [local stdio](../../README.md#agents-mcp) and the [authenticated shared service](../../README.md#shared-mcp-service) working independently. Never infer local mode from missing security configuration or failed authentication.

## 1. Start with two commands

```sh
onto init
onto serve --local
```

Bare `init` creates a small, persistent example in an empty project directory. Respect `ONTO_DIR` as elsewhere. Print the destination, label the data synthetic, list the files created and suggest the second command. Do not scan the user's filesystem for data. Refuse a nonempty destination before writing, including hidden files and symlinks. Use exclusive creation and clean up only files created by this invocation on failure. A second invocation must leave every existing byte unchanged.

Bundle the fixture in both release binaries. Use ordinary project files the user can inspect, edit and delete.

| File | Contract |
|---|---|
| `data/Listing.csv` | Listing `1` has price `120000` and links to agent `7`. Include another listing so ordering and limits are visible. |
| `data/Agent.csv` | Agent `7` has a synthetic name and a private phone sentinel. |
| `ontology.yaml` | One purpose named `local`. Grant listing ID, price, agent ID and agent name. Deny the phone even with justification. Declare the link and no actions. |
| `onto.tests.yaml` | Passing cases for the visible listing key, agent name and denied phone. |
| `.gitignore` | Reuse the existing exclusions for local state and audit output. |

If `DATABASE_URL` is set, refuse bare initialization before writing and suggest running both starter commands in a shell with that variable unset. Keep explicit discovery unchanged.

Use CSV string semantics. The first linked get should show the price and agent name and omit the phone. Include a copyable query such as `SELECT listing_id, price FROM listing ORDER BY listing_id LIMIT 2`. The generated example must also work with `onto doctor`, `onto test`, `onto get local Listing 1` and `onto mcp local`.

Keep explicit discovery commands unchanged. In particular, `onto init ./data` and PostgreSQL discovery still generate **zero grants**. A project with no visible fields gets an empty explorer with guidance to review grants and policy tests. Never add grants while serving.

## 2. Serve an existing project

From the repository's [listings example](../../examples/listings/ontology.yaml), skip initialization entirely.

```sh
cd examples/listings
onto serve --local listing-maintenance
```

| Invocation or condition | Required behavior |
|---|---|
| `onto serve --local` | Select the sole declared purpose. With multiple purposes, list safe purpose names and require an explicit choice, even if one is called `local` or `owner`. |
| `onto serve --local <purpose>` | Use exactly the named purpose for the lifetime of the process. Reject unknown or missing purposes before binding. |
| Local mode with a `security` block | Refuse startup and point to shared deployment. Never bypass assignments, approvals or tenant filters. |
| Bare `onto serve` on a local project | Keep refusing startup. Suggest `onto serve --local` and explain purpose selection. |
| Invalid project, unreadable configured source, unavailable configured edit store or occupied address | Exit nonzero with an actionable, sanitized diagnostic. Never silently switch stores, ports or modes. |

Default to `127.0.0.1:0` and print the actual bound port. Support a fixed port through `ONTO_LISTEN=127.0.0.1:8787`. Accept only numeric loopback addresses, including `[::1]`. Reject wildcard, LAN and hostname binds. Keep the existing shared default. Run in the foreground. A normal launch might print the following on stderr.

```text
Onto · local · purpose listing-maintenance
MCP       http://127.0.0.1:52143/mcp
Explorer  http://127.0.0.1:52143/
Tools     describe, query, get, act_CorrectPrice
Edits     enabled · local SQLite
Stop      Ctrl-C
```

Print the actual tools and backend. Highlight write access before clients connect. Respect the local project's existing SQLite overlay, PostgreSQL selection and identifier audit rules. Never print connection strings. For an existing local project with `DATABASE_URL` set, identify PostgreSQL before opening it. Document that the starter remains an ordinary project after initialization and inherits the environment on each launch.

## 3. Connect a client without exposing a credential

Local mode is for one trusted OS user. Other processes running as that user can already access the project. A session ID, loopback address or random port alone grants no access. Do not expose the listener through a proxy, tunnel or published container port.

Generate a fresh random bearer credential with at least 128 bits of entropy per launch. Put it in a user-only file inside a new private temporary directory outside the project. On Unix require directory mode 0700 and file mode 0600, exclusive creation and no symlink following. Print its location and a shell-safe command for loading it in a second terminal. Keep the value out of command arguments, URLs, logs, diagnostics, localStorage, clipboard automation, generated configuration and shell history. Remove temporary credentials on orderly exit. A crash may leave a file, but the next process must reject its contents.

Print ready-to-copy Codex and Claude Code instructions using the bound URL. Include the exact command for loading `ONTO_LOCAL_TOKEN` from the generated file. For example, the Codex configuration should have this shape.

```toml
[mcp_servers.onto]
url = "http://127.0.0.1:52143/mcp"
bearer_token_env_var = "ONTO_LOCAL_TOKEN"
```

Show how to start the client from the environment holding the token, verify connection and remove the registration. Use a verified environment reference or a protected header helper for Claude Code. Never substitute the literal credential into an example. If a supported client cannot safely consume the token, say so and offer its working stdio setup. Do not register anything, change client files or launch a browser automatically. Explain that restarting requires a fresh token and possibly an updated URL. A fixed port avoids the URL change.

### HTTP contract

- Reuse the existing Streamable HTTP MCP protocol, initialization, session lifecycle, request IDs, body bounds and [resource limits](production.md#2-bound-shared-work). Authenticate every MCP request, including initialization and deletion. Missing or invalid credentials return 401. Reject duplicate credentials, expired sessions and attempts to supply identity, tenant or purpose. Do not advertise OAuth locally.
- Check the Host authority against the actual numeric listener and port. Reject foreign, malformed, null or repeated origins and unexpected authorities before processing a body. Native clients may omit Origin. Accept an Origin only for the exact local origin. Ignore forwarded host and client identity headers. Never enable wildcard CORS.
- Use the same local tool discovery, field masking, linked lookups, identifier justification, validation rules and edit persistence as `onto mcp <purpose>`. Enforce grants again at dispatch. A guessed action cannot run. Preserve local action schemas and receipts. Require the same read-only SQL restrictions as shared HTTP. SQL must never expose an unregistered source.
- Keep the existing local audit attribution and explain that a local token does not establish an individual identity. No shared reviewer routes, provider execution, policy editing, operator history or OAuth endpoints. Keep shared HTTP routes and authentication unchanged.
- On SIGINT or SIGTERM stop admission, finish admitted work within the configured drain deadline and invalidate sessions. Never retry a local edit automatically after a lost reply. Direct the operator to inspect history. Require a restart to change the purpose or policy. SIGHUP must never switch into shared mode or broaden access.

## 4. Explore exactly one purpose

Serve a small, read-only page at `/`. Before authentication return only a generic connection screen. Let the user enter the local credential in a masked field using the printed file instructions. Clear the input on submission. Save only a verified token in tab-scoped sessionStorage. On refresh clear results and start a new authenticated session. Clear the token on disconnect or failed authentication. Fall back to memory when tab storage is unavailable. Use the same authenticated MCP path as a native client. No additional query API.

1. Show the active purpose, endpoint, connection state and whether the agent can edit. List visible objects, table names, keys, fields, justification requirements and navigable links from `describe`. Never infer hidden fields by reading the original YAML or source schema.
2. Let the user select a visible object and enter a key. Offer a bounded example query using only visible fields. Run reads on explicit submission. Show a justification input where applicable. Display masked NULLs, omitted values, empty results and failures distinctly without explaining whether a hidden record exists.
3. Show allowed action names and their required inputs as information only. No submit button, editable policy, raw configuration, audit ledger or alternate purpose picker. The browser must never issue a mutation. Explain that a connected agent with the same credential can use the advertised actions.
4. Show a short recovery instruction for expired sessions, refused access, limits and a stopped listener. Clear stale results on failure. Provide keyboard navigation, visible focus, labeled controls, accessible status announcements and readable narrow layouts.

Bundle assets locally. Render values, schema labels and errors as text. Disable caching, framing, referrer leakage and external resource loads. Restrict scripts and connections to the bundled application and its own origin. No analytics, service workers, third-party scripts or storage of queries, justifications or results. Keep the existing operator-only `onto inspect` report separate. It can reveal multiple purposes and history.

## 5. Move to a shared deployment

Close the quick start with a decision guide. Use stdio for a client-managed subprocess, local HTTP for one user's browser and agents, and authenticated shared HTTP for a team. Link the [deployment kit](../../deploy/README.md) and [security contract](security.md). Explain what changes when adding tenant keys, OAuth assignments, HTTPS and a separate PostgreSQL edit store. Local edits and identities are never migrated implicitly. Stop the local process before enabling shared access.

## Release gates

- On clean macOS ARM64 and Linux x86-64 installations, time the two-command path through the first linked browser get. Record elapsed time, version, commit and platform. Repeat offline with no external services. Confirm the private sentinel never appears in catalog, results, logs or page source.
- Test fresh initialization, rerun, partial failure, a symlink collision and a populated directory. Compare existing bytes before and after. Re-run explicit discovery tests and confirm zero grants. Test `ONTO_DIR`, spaces in paths, a busy port, both loopback families, multiple purposes and both local/shared configuration mismatches.
- Exercise a real browser with keyboard only. Test hostile cell contents, denied and justified reads, empty grants, stale results, disconnect and restart. Verify no outbound requests, credentials in history or persistent storage, executable data, or action calls from the page.
- Check missing, wrong, repeated and previous-launch credentials, spoofed Host, cross-origin requests, session theft without a token and purpose overrides. Require zero source reads or edits on rejected requests. Verify file permissions and cleanup. Confirm shared mode never accepts the local credential or serves the explorer.
- Compare stdio and HTTP for the same purpose on the bundled listings. Verify an allowed read, hidden phone, denied action, rejected price and one successful correction visible in CLI history after restart. Exercise row, byte, deadline, memory and admission limits plus drain during an edit.
- Run the printed instructions verbatim against installed Codex and Claude Code versions. Record connection, discovery, read, denial, authorized edit, restart and cleanup separately in the [compatibility matrix](../compatibility.md). A connection alone does not establish tool compatibility. Publish limitations and a safe fallback. Any leaked credential, bypass or duplicate effect blocks release.
- Keep the existing Rust, policy, CLI, stdio, shared PostgreSQL, Compose, benchmark smoke and release checks green. Carry forward the outstanding [v0.9.0 performance and recovery evidence](production.md#release-gates).

Implement the starter first, then the protected local transport, then the explorer and tested client instructions. Defer background daemons, LAN access, hosted deployment, automatic client installation, a policy editor and browser mutations.
