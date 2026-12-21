# MCP client checks

The following checks used the v0.8.0 working build based on `7bce891` on 21 December 2026, macOS 15.8.2 ARM64. Neither client test submitted a model turn.

| Client | Transport | Evidence | Result |
|---|---|---|---|
| Codex CLI 0.179.0 | stdio | App server discovered the permitted action, returned only visible fields, denied a guessed action, rejected an invalid amount and persisted one valid edit. Independent history showed 100 → 250. | Passed |
| Claude Code 2.1.346 | stdio | Local registration and connection via `claude mcp get` | Connected. Tool calls untested |
| Codex CLI 0.179.0 and Claude Code 2.1.346 | Streamable HTTP | Version metadata, pending outcomes and session renewal | Untested with these clients |

## Reproduce locally

Install the desired client separately. Run from the checkout on a Unix host. The Codex check uses its experimental app server protocol.

```sh
cargo build --locked
python3 tests/clients.py target/debug/onto codex
python3 tests/clients.py target/debug/onto claude
```

Each invocation creates a temporary configuration and synthetic CSV project, sets an isolated client home and deletes both on exit. Client startup may attempt network connections. During this run the Codex app server logged a failed Responses WebSocket connection. Local MCP calls and the history check completed successfully. The checks pass no account credentials. For release evidence record the exact build commit with `git rev-parse HEAD` from a clean checkout, client version, platform, date, transport and observed outcomes.

For a manual HTTP check use the [disposable deployment](deploy/README.md) with test identities. Point the client at the HTTPS MCP resource. Discover the tools, read Order 42, verify the client can supply the returned record version, preview a 60,000-cent correction and submit once with a fresh retry key. Verify pending status and unchanged data. Use the separate finance terminal to decide, then verify status and history. Reload the service and confirm the old session is rejected and a fresh session works. Remove the test connection, revoke test credentials and stop the isolated deployment. Keep tokens and transcripts private.

The [stdio harness](tests/release.py) and [shared-service harness](tests/shared.py) exercise the protocol independently, including identifier justification, tenant isolation, retries and review. Their results do not certify any particular client.
