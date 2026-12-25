# MCP client checks

For available tools and their arguments, see [MCP tools](mcp-tools.md).

## v1.0.0 candidate and v0.29.0 working build

Checked 23 December 2026 on macOS 15.8.2 ARM64 with disposable client
homes and synthetic data. The [v1.0.0 debug candidate](release-1.0.0.md) reproduced
the [v0.29.0 working build](release-0.29.0.md) results below.
No model turn was submitted.

| Transport | Codex CLI 0.180.0 | Claude Code 2.1.346 |
|---|---|---|
| Stdio | Scoped discovery, hidden field, denied and invalid actions, saved correction and reconnect passed. | Connected. Tool calls unverified. |
| Local HTTP | Preview without mutation, confirmation, rejected replay, competing edit, direct action and reconnect passed. | Connected twice. Tool calls unverified. |
| Shared HTTP | Tenant denial, masking, approval, replay, stale version, expired session and reconnect with reduced grants passed. | Connected. Tool calls unverified. |

The local fixture independently rejects the old bearer token after restart.
For manual Claude Code verification, use an authorized test account with
synthetic data only. Disable unrelated tools. Follow the [per-transport
checks](specs/release-hardening.md#4-native-clients), inspect the actual
tool calls and independently check history. Record account requirements
and client version without recording credentials or raw conversations.

## Historical stdio checks

The following checks used the v0.8.0 working build based on `7bce891` on 21 December 2026, macOS 15.8.2 ARM64. Neither client test submitted a model turn.

| Client | Transport | Evidence | Result |
|---|---|---|---|
| Codex CLI 0.179.0 | stdio | App server discovered the permitted action, returned only visible fields, denied a guessed action, rejected an invalid amount and persisted one valid edit. Independent history showed 100 → 250. | Passed |
| Claude Code 2.1.346 | stdio | Local registration and connection via `claude mcp get` | Connected. Tool calls untested |

## Authenticated Streamable HTTP

Checked on 21 December 2026 UTC with the v0.9.0 working build based on `661ed95`, macOS 15.8.2 ARM64. Both clients used disposable bearer credentials, a local HTTPS proxy and HTTPS introspection. No model turn was submitted.

| Client | Connection | Discovery, scoped read, hidden email and cross-tenant denial | Record version, preview, submission | Separate finance decision, status, replay, stale version and bounded read | Old session denied and revoked field hidden after reconnect |
|---|---|---|---|---|---|
| Codex CLI 0.179.0 | Passed | Passed | Passed | Passed | Passed |
| Claude Code 2.1.346 | Passed | Untested | Untested | Untested | Untested |

Codex used its app server and a separate reviewer CLI terminal. The fixture checked zero edits while pending and one after replay. Reconnection started a new client process. Claude Code confirmed connectivity through `mcp get`. Tool behavior through Claude Code still needs verification.

## Local Streamable HTTP

Checked on 21 December 2026 UTC with the v0.10.0 working build based on
`c8cfc5a`, macOS 15.8.2 ARM64. Both clients used the printed configuration
with an environment reference to `ONTO_LOCAL_TOKEN` and no model turn.

| Client | Connected | Discovery | Read | Denial | Edit | Native restart | Cleanup |
|---|---|---|---|---|---|---|---|
| Codex CLI 0.179.0 | Yes | Passed | Scoped fields only | Guessed action refused | Invalid amount rejected, one valid change verified in history | Read persisted change | Temporary home removed |
| Claude Code 2.1.346 | Yes | Untested | Untested | Untested | Untested | Reconnected | Registration and temporary home removed |

The HTTP fixture separately verifies that a restart rejects old tokens and
sessions. If a client cannot reference an environment variable safely, use
[stdio](agents.md#agents-mcp). Never put a literal token in client settings.

### Historical local action previews in v0.12.0

Checked on 22 December 2026 UTC on macOS ARM64 using the working build
based on `f816d60`. Codex CLI 0.179.0 discovered the confirmation tool,
previewed a valid string amount over local HTTP, then used the existing direct
action to record one change and verified it after restart. The stdio regression
also passed. The Chrome and HTTP tests exercised confirmation separately.
Claude Code 2.1.346 connected over stdio and connected twice over local HTTP.
That run did not verify Claude Code tool calls or Codex confirmation.

## Reproduce locally

Install the desired client separately. Run from the checkout on a Unix host. The Codex check uses its experimental app server protocol.

```sh
cargo build --locked
python3 tests/clients.py target/debug/onto codex
python3 tests/clients.py target/debug/onto claude
python3 -B tests/clients.py target/debug/onto codex --local
python3 -B tests/clients.py target/debug/onto claude --local
python3 -B tests/clients.py target/debug/onto codex --http
python3 -B tests/clients.py target/debug/onto claude --http
```

The shared `--http` checks also require PostgreSQL tools and OpenSSL on PATH. Run on an isolated host because the temporary database trusts local clients. Each invocation creates a temporary configuration and synthetic CSV project, sets an isolated client home and deletes both on exit. Client startup may attempt network connections. During this run the Codex app server logged a failed Responses WebSocket connection. Local MCP calls and the history check completed successfully. The checks pass no account credentials. For release evidence record the exact build commit with `git rev-parse HEAD` from a clean checkout, client version, platform, date, transport and observed outcomes.

For a manual HTTP check use the [disposable deployment](../deploy/README.md) with test identities. Point the client at the HTTPS MCP resource. Discover the tools, read Order 42, verify the client can supply the returned record version, preview a 60,000-cent correction and submit once with a fresh retry key. Verify pending status and unchanged data. Use the separate finance terminal to decide, then verify status and history. Reload the service and confirm the old session is rejected and a fresh session works. Remove the test connection, revoke test credentials and stop the isolated deployment. Keep tokens and transcripts private.

The [stdio harness](../tests/release.py) and [shared-service harness](../tests/shared.py) exercise the protocol independently, including identifier justification, tenant isolation, retries and review. Their results do not certify any particular client.
