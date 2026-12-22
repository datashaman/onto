# Onto v0.12.0 — Preview and confirm local actions

**Draft for review · 22 December 2026**

A user should be able to open a listing, try a price that fails a rule, review a valid correction and save it once. Every preview leaves the record unchanged. After setup, the whole exercise runs in the local explorer without SQL, a model or an external database.

## 1. Try a correction

In an empty directory with `DATABASE_URL` and `ONTO_DIR` unset, run

```sh
onto init --playground
onto serve --local
```

1. Connect using the printed instructions. The header identifies the purpose, edit store and whether changes are available.
2. Open Listing 1 and select **CorrectPrice**. Its current price is `120000`. Enter `-1` and the reason “Correct the advertised price”. Select **Preview**. The positive-price check fails. There is no confirm button.
3. Change the price to `125000` and preview again. Both checks pass. Review **Price** changing from `120000` to `125000`, the listing key and the reason.
4. Select **Confirm price change**. See the edit receipt and the refreshed listing. Return to Records and verify the updated price. A fresh lookup after a restart must agree.
5. Optionally run `onto history Listing 1` as the operator. Expect one edit. The original CSV still contains `120000`.

The saved correction lives in the Onto edit overlay. Explain this beside confirmation and in the receipt. Someone reading the source file directly still sees the original price.

### Starter contract

Reuse the [starter safeguards](local-serving.md#1-start-with-two-commands), ordinary project files and single `local` purpose. Include at least 12 synthetic listings across three agents so the exercise also covers paging, shared relationships and search. Keep the existing first listing, Agent 7, Ana Pop and denied phone sentinel. Grant only `CorrectPrice` on Listing, setting only `price`. Announce that clients with the token can edit this project.

CSV prices are strings. Keep the MCP input a string and validate its numeric meaning on the server. Require a whole number greater than zero and less than 100000000. Reject malformed, fractional and overflowing inputs without rounding. Include passing policy tests for an allowed correction, both bounds and hidden phone access.

Bare `onto init` stays read-only. Explicit discovery still creates zero grants. Existing projects need no regeneration. The [bundled listings](../../examples/listings/ontology.yaml) must also work with their existing numeric prices and `listing-maintenance` purpose.

## 2. Offer only eligible actions

This changes the [read-only explorer contract](explorer.md#boundaries) only for confirmed local overlay edits. Keep the existing authenticated, loopback-only [MCP transport](local-serving.md#http-contract). No additional HTTP API.

- Use `describe` and `tools/list` to match actions to the current record. Offer a form only if the server advertises both preview and confirmation. The server checks eligibility again on every call.
- Require the active purpose to have the action grant and ordinary read access to the key and every field being changed. A prior justified read grants no additional editing rights. Never treat an edit reason as an identifier justification.
- Exclude derived targets, key changes, provider execution, approval workflows and unsupported input types. When no action qualifies, keep browsing fully functional. Distinguish agent permissions from available browser controls.
- Keep the existing local `act_*` tools for native clients. The explorer never calls them. A browser confirmation is a deliberate UI step, not proof of a separate human identity. The same bearer token can authorize an agent.

## 3. Preview the exact proposal

Build labeled inputs from the advertised schema. Keep the object and key fixed. Require exactly the declared fields and a nonblank reason. Preserve strings, leading zeros, booleans, zero and exact numeric values. Reject values the browser cannot transmit faithfully. Do not initialize inputs from hidden values or reuse a read justification.

For each eligible local HTTP action, advertise `preview_<Action>` with the same business arguments as `act_<Action>`. For example, the playground uses

```json
{"key":"1","price":"125000","reason":"Correct the advertised price"}
```

Use the existing authorization, unique lookup, overlay, type conversion and rule evaluator. Run rules in declaration order against the proposed row. Stop at the first failure. Distinguish passed, failed and unevaluated checks. Use safe labels such as “Rule 2” when a meaningful public label is unavailable. Do not echo SQL, casts, hidden values, source paths or database errors in feedback.

| Outcome | Explorer behavior |
|---|---|
| `ready` | Show the server-computed before and after values for the changed fields, check results, reason and explicit confirmation. |
| `rejected` | Explain the invalid input or failed check. Keep inputs editable. No confirmation. |
| `unchanged` | Explain that the proposed values already match. No edit or confirmation. |
| `unavailable` | Give the same response for denied access, missing records and ambiguous keys. Clear any previous preview. |

Return a bounded structured MCP result. Only `ready` includes an opaque, single-use preview ID. Bind it server-side to the current session, purpose, action, object, exact key, typed proposal, original arguments, reason and observed record state. Keep at most one active proposal per session for five minutes. A new preview attempt invalidates the previous proposal. Expire it on session deletion, expiry or server restart. Never hold a database lock while waiting for the user.

Preview is a bounded read. It cannot append an edit, emit a successful change event, request approval or contact a provider.

## 4. Confirm once

Advertise `confirm_<Action>` only alongside its preview tool. Accept only the preview ID. Never trust replacement fields, a browser-computed diff or a client assertion that rules passed.

1. On a separate, explicit activation, disable confirmation immediately. Enter in a form may request preview only. Cancel, Back, refresh, navigation, disconnect, edits to any input and an expired preview must remove the displayed confirmation. Ignore late responses from previous views or drafts.
2. Atomically claim the matching proposal before processing it. Reject unknown, expired, consumed, cross-session and wrong-action IDs without writing. Parallel requests for one ID can produce at most one edit.
3. Recheck grants, reload the source and latest overlay, and validate again. Serialize the final overlay check and append with competing local Onto writes for the same record, including CLI and stdio writers. Cover SQLite and local PostgreSQL. Keep existing command arguments, action schemas and receipt formats compatible.
4. If the record changed since preview, return `conflict` and require a fresh read and preview. Track intervening overlay edits even if a value was changed back. Compare the current source row as well. External files and independent source databases cannot be locked atomically with the overlay. Document that limitation.
5. Commit one ordinary history entry with the authenticated session’s local attribution, purpose, action, object, key, reason and before/after values. Emit change lineage only after commit. Return `recorded` with the edit ID. Refresh the record and invalidate affected list results. Preserve a known receipt if the refresh fails.

A lost reply is an **unknown outcome**. Never retry a confirmation automatically or present it as a failed edit. Direct the operator to inspect `onto history <Object> <key>` before trying again. A consumed or missing preview alone cannot establish whether an edit committed. Keep the existing [shared-service retry contract](edits.md) unchanged.

## 5. Keep drafts private

Keep drafts, reasons, preview IDs and receipts in page memory only. Clear them when leaving the action. Never put them in URLs, browser history, sessionStorage, localStorage or diagnostics. Preserve v0.10.1 token handling. Render all values as text. Announce validation, conflicts and save results to assistive technology. Restore focus to the originating control on cancel.

Defer history browsing, purpose comparison, incoming relationships, policy editing, bulk edits, undo, shared browser writes and provider actions. The only history exposed in this flow is the receipt for the current edit.

## Release gates

- Run the walkthrough by keyboard at desktop width and 390 pixels. Test cancellation, changed inputs, repeated Enter, double-click, stale responses, refresh and disconnect. Inspect network traffic for zero mutations before explicit confirmation and zero direct `act_*` calls.
- Verify bare initialization remains read-only and discovery grants nothing. Run the playground policy tests and the existing numeric listings example. Exercise zero, negative, upper bound, fractional, malformed and oversized prices, unchanged values and blank reasons.
- Test denied actions, hidden or justification-only keys and fields, forged arguments, cross-session IDs, expiry and restart. Check that no restricted values appear in results, errors, logs or browser storage.
- On SQLite and local PostgreSQL, race two confirmations, two independent previews of the same record and a CLI edit between preview and confirmation. Change the source row separately. Require one winner for competing confirmations, no stale append and no duplicate receipt or lineage emission.
- Drop the reply after commit. Verify the browser reports uncertainty, sends no retry and operator history shows exactly one edit. Break the follow-up read after a known success and verify the receipt remains visible.
- Keep the [explorer checks](../validation.md#explorer), Rust, policy, CLI, native MCP, shared PostgreSQL, deployment and release suites green. Update the quick start and client compatibility notes before release.
