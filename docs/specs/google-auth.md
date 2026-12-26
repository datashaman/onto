# Onto v0.20.0 — Native Google authentication

**Draft for review · 22 December 2026**

An operator should be able to sign in from the terminal, read a private Google
Sheet and leave Explorer running past the first access token's expiry. Only
the operator sees Google's consent screen. Agents keep their existing Onto
permissions and never receive Google credentials.

## 1. Walkthrough

Enable the Sheets API, create a Google OAuth **Desktop app** client and save
the downloaded JSON as `~/.config/onto/google-client.json` with mode 0600.
For an External app in Testing, add the viewer account as a test user.
Use a dedicated account with Viewer access to a private copy of the
[spreadsheet walkthrough](spreadsheet-sources.md#1-walkthrough).

Run login from any directory. In the system browser, select the viewer and
approve read-only Sheets access. Return to the terminal.

```sh
onto auth login google
onto auth status google
```

In an empty project, set the document ID from the part of its URL between
`/d/` and `/edit`. Keep the alias bound to this document. Start with
`SALES_ACCESS_TOKEN` unset.

```sh
export SALES_SPREADSHEET_ID='<document-id>'
onto init sheets://sales
onto test
onto doctor --connect
onto author
```

Discovery should generate the same tab IDs, types, empty grants and denial
tests as an externally supplied token. In Author, grant the walkthrough's
order and buyer fields, keep email denied, export and install the reviewed
YAML, then update the policy tests.

```sh
onto test
onto get local orders 001
onto serve --local
```

Follow **buyer** to Ana. Repeat after the access token expires without
restarting the server. In another terminal run `onto auth logout google`.
The next connected read should fail with sign-in guidance. Offline policy
tests should still pass.

## 2. Operator commands

Support one saved Google login per OS user. These commands work without
`ontology.yaml`, ignore project configuration and never open an edit store.

| Command | Contract |
|---|---|
| `onto auth login google` | Validate the desktop client and secure storage, open the system browser and save the grant only after successful validation and storage. A new login replaces the previous one. |
| `onto auth status google` | Check local client and saved grant only. Report ready, signed out, client missing or changed, sign-in required, or secure storage unavailable. Exit zero only when locally ready. |
| `onto auth logout google` | Remove the saved grant locally, even when the client file is missing. Succeed if already absent. Fail clearly if removal cannot be verified. Leave the client file, environment and projects untouched. |

Status must say that it has not checked Google or spreadsheet permissions.
Use `onto doctor --connect` to check actual access. Explain on logout that
Google consent remains and link to [Google account connections](https://myaccount.google.com/connections)
for revocation. Logout cannot invalidate tokens held outside Onto.
No command prints a token, client secret, authorization URL or account email.

## 3. Sign in safely

Follow Google's [desktop authorization flow](https://developers.google.com/identity/protocols/oauth2/native-app).
Read only the installed client ID and secret from the fixed user file.
Reject web clients, service accounts, missing fields, duplicate keys, symlinks,
non-regular files, other owners and group or world access. Give actionable
setup guidance without echoing file contents. Ignore endpoint and redirect
values from JSON. Never look for credentials under the project directory.

- Request offline access and exactly [Sheets read-only](https://developers.google.com/workspace/sheets/api/scopes)
  (`https://www.googleapis.com/auth/spreadsheets.readonly`). Explain before
  login that this covers all spreadsheets the account can read. The alias
  limits what Onto opens. Request no Drive, profile, email or write scopes.
- Bind a temporary listener to `127.0.0.1` on an OS-assigned port before
  opening Google's authorization endpoint in the system browser. Use a fresh
  random state and PKCE S256 verifier for each attempt. Use the identical
  loopback redirect URI for authorization and exchange.
- Accept one matching GET on the exact callback path and host. Bound request
  size and time. Ignore unrelated requests. Reject missing, repeated or
  mismatched state, duplicate parameters and ambiguous code/error responses.
  Never exchange an invalid callback. Return a static, no-store browser page
  without third-party assets, reflected input or referrer leakage.
- Exchange the code at `https://oauth2.googleapis.com/token` over verified
  HTTPS with redirects disabled. Validate status, bearer type, granted scope,
  positive expiry and usable access and refresh tokens. Request consent on
  explicit login to obtain a fresh offline grant. Never combine a new login
  with an earlier account's refresh token.
- Close the listener on completion, denial, browser failure, interruption or
  a two-minute timeout. Preserve the previous login on failure. Headless
  operators can use the existing environment token workflow.

## 4. Resolve and refresh credentials

Keep the [v0.18 Sheets contract](spreadsheet-sources.md#google-sheets) except
for credential acquisition and refresh. Validate `<ALIAS>_SPREADSHEET_ID`
before touching credentials. Apply these rules to discovery, connected doctor,
CLI reads, action validation, stdio MCP, local HTTP MCP and Explorer.

1. If `<ALIAS>_ACCESS_TOKEN` is present, use it exclusively. Reject empty or
   malformed values. On failure give external refresh guidance. Never consult
   saved credentials or switch identities after an error.
2. Otherwise resolve the configured [headless provider](../usage.md#run-without-a-desktop-keyring)
   for this alias. Fail closed if multiple providers are set or one fails.
   With no provider, use the saved login matching the installed client. Only explicit login opens a browser.
   Never make this grant available to REST aliases or shared serving.
3. Keep refresh tokens in macOS Keychain or Linux Secret Service. Keep access
   tokens in process memory only. Bind the saved grant to the client ID and a
   unique login generation. Fail closed on unavailable or locked storage.
   Never fall back to a plaintext file. External tokens must still work.
4. Before each connected operation check that the saved generation remains
   current. Discard cached access on logout, replacement or client change.
   A running server must require a restart before adopting a different login.
   Prevent an in-flight refresh from restoring a deleted or replaced grant.
5. Refresh on demand within 60 seconds of expiry. Coalesce concurrent refreshes
   for the same login in a process. Preserve the current refresh token if
   Google omits a replacement. Persist any rotation securely before use.
   Respect operation deadlines and cancellation. No background polling.
6. On a Sheets 401 with a saved login, refresh once and restart the affected
   document read from metadata. Discard incomplete results. A second 401 or
   `invalid_grant` requires explicit login. Never retry permission, quota or
   network failures as authentication failures. Preserve the grant on
   transient failures and never return stale rows.

Google's [expiration rules](https://developers.google.com/identity/protocols/oauth2#expiration)
give External apps in Testing a seven-day refresh token lifetime for this
scope. Explain this possibility when reauthentication is required. An access
token refresh does not guarantee permanent access.

## 5. Boundaries

Keep Author, plain doctor, test, explain, compare and diff independent of
Google, the client file and secure storage. Never expose credentials, callback
parameters, browser URLs or provider error bodies in project files, logs,
audit events, lineage, MCP errors, HTML or diagnostics. Preserve existing
identifier masking, audit checks, tab identity and local corrections.

Defer multiple saved accounts, bundled OAuth clients, Drive
browsing, upstream writes, Google MCP access, snapshots and shared deployment.
No changes to source YAML, existing grants or the edit database are required.

## Release gates

1. Exercise success, denied consent, wrong state, duplicate parameters, replay,
   timeout, browser failure and incomplete token responses with a synthetic
   provider and isolated credential store. Verify PKCE, exact redirect matching,
   scope, listener cleanup and preservation of a previous login. Keep test
   endpoints and credential substitutes out of production builds.
2. Test malformed and unsafe client files, locked storage, client replacement,
   token rotation, failed writes, logout during refresh and concurrent reads.
   Assert one refresh per process for a simultaneous expiry and no credentials
   in captured output. Check 401 recovery on both metadata and grid requests.
3. Run offline commands with no client, keyring or network. Verify explicit
   token precedence, including blank and expired tokens, and zero Google
   credential lookups for a REST source using the same alias.
4. With both packaged binaries, test the native store, process restart,
   sign-out and unavailable-store behavior. Keep live credentials out of CI.
   Run the walkthrough with a disposable viewer and private Google Sheet.
   Verify continued reads across expiry and denial after logout in an
   already-running server. Check stdio MCP, Explorer and connected doctor.
5. Update the operator guide, CLI reference, agent setup and troubleshooting.
   Cover desktop client setup, test users, scope breadth, seven-day expiry,
   headless use, switching accounts, local logout and Google revocation.
   Run the existing spreadsheet, policy, browser and release suites.
