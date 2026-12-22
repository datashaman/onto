# Onto v0.14.0 — Reconcile source changes

**Draft for review · 22 December 2026**

When an upstream value changes under an Onto correction, the operator should see both values, decide which one to trust and explain the decision. Ordinary reads continue to apply the correction until someone acts. Onto never writes to the source.

Build on [recorded versions](temporal-ontology.md) and [local action previews](action-playground.md). Start with tracked local file projects, SQLite or local PostgreSQL edit stores, and one field per decision. All commands and UI changes below are proposed.

## 1. Walkthrough

In a fresh directory, run `onto init --playground`, then `onto snapshot create` and `onto serve --local`. Open Listing 1 and confirm a price correction from `120000` to `125000`. Separately change that listing's price in the source CSV to `130000`. Capture another snapshot.

The explorer shows **Review source changes**. The listing still reads `125000`. Open the review to see the previous source price, current source price and active correction side by side. The operator can also inspect the pending work from the project directory.

```sh
onto conflicts local
onto conflicts local Listing 1
```

Preview one of the following decisions. The last column shows what happens when the supplier later changes the price to `140000` and the operator captures another snapshot.

| Decision | Effective price after confirmation | After the next source change |
|---|---|---|
| Keep correction | 125000 | 125000, review again |
| Accept source | 130000 | 140000, no override |
| Replace correction with 135000 | 135000 | 135000, review again |

Choose **Accept source**, enter a reason and confirm. Check the receipt with `onto history Listing 1`. Compare the versions immediately before and after confirmation. The source is identical at both versions. Only the effective price changed. Repeat with independent projects to exercise the other decisions.

## 2. Identify changes that need review

Use the raw field value at the verified revision where the active override was written or last acknowledged as its comparison point. Compare it with the newest published source using the reader's typed equality. Preserve exact decimals, CSV text and leading zeroes. Distinguish null, empty text, zero and false. Never substitute the previous effective value for the previous source.

- A field without an override follows the source. A change to a different field alone opens no review.
- A changed source field with an active override opens one review per project, object, stable key and field. If the source now equals the override, label it **Values match**. Offer explicit release because the override would still mask later changes.
- Repeated snapshots of identical inputs create no duplicate work. Subsequent source changes update the pending comparison and invalidate old previews. Preserve the original comparison point until resolution. If the source returns to that point, clear the pending difference without recording a human decision. Historical versions remain available.
- A verified ordinary correction to the same field supersedes the old override and establishes its own comparison point. Preserve the original edit and its relationship to the pending difference in history. Unrelated corrections cannot dismiss it.
- For overrides predating tracking or written during a coverage gap, show **Baseline unknown** at the first verified snapshot containing them. Require explicit review even if values match. Show only known values and label incomplete coverage. A later snapshot alone cannot establish what the operator originally saw.

Discovery runs against published snapshots. A live file change can precede detection. If drift is observed, show that the review is out of date and require a fresh snapshot before deciding. Preserve ordinary live reads and the temporal rules for uncovered edits. Never present an unavailable comparison as a clean result.

Missing rows stay absent. A missing or ambiguous key, suspected key reuse, incompatible schema or unverifiable identity blocks resolution. Report the problem to the operator and require explicit source or identity repair. Never resurrect a row or transfer an override to a different entity. Stable upstream identities are a prerequisite. File snapshots alone cannot detect every reuse between captures.

## 3. Decide what future reads should do

Every decision requires an eligible current local action authorized for exactly the selected field. Check ordinary read access to the key and field, validate the resulting whole record with the action's existing type and SQL rules, and reject invalid results. Require a choice of action when several qualify. An action requiring other fields, approval or provider execution is ineligible. Show an authorized comparison as read-only when no action qualifies.

- **Keep** acknowledges the reviewed source revision for the active override. Record the decision even though the effective value does not change. Do not manufacture a duplicate edit.
- **Accept** appends an explicit release of the field override. Current and historical readers stop applying all earlier overrides for that field from this version onward. A release differs from assigning null or copying the source into a new override. Validate the actual source value, including null. Future changes follow normal source reads without running the action again.
- **Replace** validates a new value and appends one ordinary correction tied to the reviewed revision. Direct the user to Keep or Accept when the proposed value matches the current correction or source respectively.

Other fields retain their overrides, including fields written by the same original action. A later correction can override a released field again. Snapshot baselines, point reads, SQL, links and derived objects must agree on the effective result. Undo must never revive a released override implicitly.

## 4. Preview and confirm safely

Add a paginated review list and a link from live record details in the local explorer. Show purpose, field, coverage, captured versions and the effect of each choice on future reads. Label a matching value explicitly. Preserve keyboard navigation and narrow layouts. Historical views stay read-only. CLI inspection is read-only in this release.

Filter before counting, paging or returning results. Apply current purpose grants and historical compatibility checks to every exposed value. Exclude hidden and justification-only keys and fields. Never reveal hidden changes through counts, markers, rule errors, linked data or event identifiers. Keep actor details, reasons, source paths and unrestricted history operator-only. Keep values and reasons out of URLs and browser storage.

Use authenticated local MCP tools for listing, preview and confirmation. Require a nonblank reason and an explicit confirmation separate from preview. Bind a single-use, five-minute preview to the session, purpose, action, decision, reason, proposed value, record revision, active override and reviewed source revision. Changing the draft or starting another preview invalidates the previous one. Never accept replacement arguments at confirmation.

Recheck access, definitions, live source identity, record state and rules on confirmation. Serialize the decision with edits and snapshot publication. Two competing confirmations for the same review have one winner, including Keep. Reject stale attempts without writing and offer a fresh comparison. Independent files cannot be locked atomically with the database. Require stable inputs during confirmation and report later detected drift.

Return a durable receipt. A lost reply requires checking history before retrying. A failed follow-up read preserves the receipt and retries only the read. Browser confirmation does not prevent authorized agents from using existing direct actions.

## 5. Preserve evidence

Commit the decision, any field mutation and one ordered timeline event atomically. Record the decision ID, object, key, field, original override ID, reviewed source version, comparison evidence or unknown baseline, action, purpose, actor, UTC time, reason and resulting version. Show these in operator history. A Keep decision advances the review revision even when the edit ID stays unchanged.

Replay the recorded effect without invoking actions. Preserve older verified answers, including the distinction between absent overrides and explicit nulls. Resume the redacted event feed across restart using the existing cursor contract. Never emit a second correction event for the same decision. Back up decisions with the edit log and snapshots.

Defer automatic conflict resolution, scheduled capture, bulk decisions, upstream writes, shared deployments, S3 and PostgreSQL source tracking, and reconciliation of external payments.

## Release gates

1. Run all three walkthrough branches on both edit stores. Restart after each decision, capture another revision and verify history, pending reviews, event order and historical reads. Verify that Onto never modifies source bytes.
2. Cover unchanged snapshots, changes to unrelated fields, repeated changes, source reversion, matching values, pre-tracking overrides, uncovered edits and subsequent ordinary corrections. Confirm that one decision leaves other fields untouched.
3. Release an override with several earlier edits. Check that none resurface. Exercise nullable fields, zero, false, exact decimals, leading zeroes and invalid source values. Compare record, SQL, linked and derived results at the same versions.
4. Exercise deletion, duplicate and reused keys, schema changes, failed capture and corrupt evidence. Require an explicit unavailable state and no unsafe decision.
5. Race Keep against Accept, Replace against a CLI edit, and confirmation against snapshot publication. Change the file after preview. Test duplicate, forged, expired and cross-session confirmations, revoked grants and failed rules. Require no partial writes or duplicate events.
6. Verify restricted fields never leak through review counts, errors or browser storage. Test keyboard and mobile flows, cancellation, lost replies, failed refreshes and recovery from operator history. Keep untracked projects and existing local actions working unchanged.
