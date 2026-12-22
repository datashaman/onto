# Onto v0.13.0 — Temporal ontology

**Draft for review · 22 December 2026**

A developer investigating a price correction should be able to see what changed, reproduce the listing at two recorded versions, check which derived totals changed and propose a reversal. A subscriber should be able to resume after a restart without losing committed changes.

Onto already keeps an append-only edit log. Reads combine the current source with the last edit to each field. The missing evidence is the source that those edits applied to. This release adds explicit source snapshots and a durable order for recorded changes. It makes no claim about upstream changes that Onto never observed.

## 1. Walkthrough

Start with the [editable playground](action-playground.md#1-try-a-correction) in an empty directory. The following commands are proposed.

```sh
onto init --playground
onto snapshot create
onto serve --local
```

1. The first snapshot prints a version handle. Call it **A**. Listing 1 costs `120000`.
2. Confirm a correction to `125000` in the explorer. The receipt includes version **B**. Correct it again to `130000`, producing **C**.
3. Open **Timeline** for Listing 1. Compare A and C. The price increased by `10000` across two corrections. Select B to see the intermediate value. Returning to **Current** shows `130000`.
4. Preview **Undo** on C. Confirm the proposed change from `130000` to `125000` with a fresh reason. Version **D** references C. B and D agree on price and remain distinct versions.
5. Restart Onto. A through D still resolve. The source CSV still contains `120000`. The operator sees all three corrections in `onto history Listing 1`.

Use the actual handles returned by Onto in these examples.

```sh
onto snapshot list
onto get local Listing 1 --at "$B"
onto query local "SELECT listing_id, price FROM listing ORDER BY listing_id" --at "$C"
onto changes local Listing 1 --from "$A" --to "$C"
onto events --after "$B" --follow
```

## 2. Capture a reproducible baseline

Start with local projects backed entirely by local CSV, JSON and Parquet files, including supported folders, plus SQL-derived objects. Support SQLite and local PostgreSQL **edit stores**. Defer S3 and PostgreSQL **source** capture, shared deployments and external provider actions. Refuse unsupported or mixed projects before creating a partial snapshot. Existing live commands and untracked projects keep working.

- Capture only configured source inputs. Preserve file bytes, relative paths, partition values, format settings, schemas, keys, links, derived definitions and the reader version needed to interpret them. Exclude credentials, unrelated files, the snapshot store and audit output. Reject unsafe paths and symlinks. Show the operator the storage location and estimated size before copying.
- Store immutable, content-addressed copies outside source discovery under private project state. Reuse identical content. A manifest binds the complete input set to a project identity, edit-store identity, definition revision and consistent baseline of already committed overlay values. Keep existing edit IDs and history intact.
- Stage and verify copies before publishing the manifest. Detect changes to the file set or contents during capture and fail without advancing the timeline. Coordinate publication with all local writers. Require stable inputs during capture. Independent filesystems provide no atomic cross-file snapshot.
- The first snapshot starts coverage. Earlier edits retain their original audit evidence only. Never fabricate earlier source versions from today's files or the first recorded before-value.
- A later snapshot records a new source revision while retaining applicable overlay values. An upstream price change can therefore leave the effective price unchanged. Show source and effective changes separately. A missing row stays absent. Require stable record identities and never silently attach edits to a reused key. Reject incompatible key or schema changes pending explicit operator resolution.
- Back up the edit store and snapshot files together. Explain that snapshots retain historical sensitive values even after upstream deletion. No automatic pruning in this release. Missing files, digest mismatches, incompatible readers or a mismatched edit store make affected versions unavailable. Never substitute live data.

## 3. Order committed changes and replay state

A version is an opaque, project-scoped handle to a published snapshot or committed edit. It names a position in the whole project's timeline so a listing, its linked agent and any aggregate can be read at the same cut. Preserve the existing meanings of edit IDs, [shared record versions](edits.md) and action preview IDs.

| Event | Evidence | Effect on replay |
|---|---|---|
| Snapshot published | Manifest, baseline or previous version, capture time | Select the captured source and definitions. Retain the applicable overlay. |
| Edit recorded | Existing edit entry, source revision, optional compensated edit | Replace only the fields in the recorded after-values. |
| Coverage gap | Last verified version and first observed mismatch | Mark incomplete history until the next successful snapshot. |

Serialize timeline publication in commit order within a tracked project. Use a transaction for each edit and its timeline reference. Include CLI, stdio, local HTTP and playground writers. Prevent concurrent commits from falling behind an already issued cursor. An allocated database ID or wall-clock timestamp alone cannot establish commit order. Failed transactions, rejected actions, previews and duplicate confirmations publish no edit event.

Check source and definition identity when recording an edit. Drift opens a gap. Keep ordinary live edits available, record them as uncovered and tell the operator to capture a new baseline. Never silently replay an uncovered edit against the previous files. The next snapshot incorporates the current overlay, including edits in the gap. Previously verified versions remain readable. A live read can differ from the latest recorded version.

For an exact read, start at the latest verified baseline at or before the handle and apply committed field replacements through that handle inclusively. Reuse the overlay and query engines. Never rerun action handlers, validation rules, provider calls or change notifications during replay. Retain normal read authorization, audit and resource limits. A historical read must leave edit counts and the event stream unchanged.

Use version handles for exact selection. Show UTC timestamps for orientation. Defer arbitrary wall-clock queries and continuous upstream change capture. Comparing two verified endpoints across a gap is valid, but label the intervening history incomplete.

## 4. Inspect and compare safely

Add **Timeline** to eligible record details in the [local explorer](explorer.md). Show the current purpose, selected version, capture time, coverage and a clear return to live data. Keep linked navigation pinned to the same version. Disable ordinary action forms on historical views. Preserve browse filters and focus on return.

- Evaluate today's policy on every request. Restrict historical projection to fields and relationships compatible with both revisions. Never restore an earlier grant. If an old definition cannot be evaluated safely under the current policy, refuse that view.
- Apply the same checks to keys, links, search, sorting, counts, JSON and comparisons. Omit hidden-only events and changes. Never reveal changes through empty timeline entries, sequence gaps or raw metadata. Keep identifier access explicit, justified and audited for that request. Do not replay reasons on navigation.
- The browser uses authenticated, bounded, purpose-scoped MCP reads. Keep unrestricted history, source paths, actor identity, free-text reasons and the project event stream operator-only. Preserve the existing operator history command for investigating who made a change and why. Local attribution comes from the operating environment.
- Show changed fields side by side with old and new values. Preserve exact keys, decimals, nulls, empty strings, false and zero. Distinguish added and removed rows only where disclosure is authorized. Otherwise use one unavailable state for denied, missing and ambiguous records.
- Page the timeline. Clear stale results on failure, disconnect or a newer request. Keep version selections, keys, diffs and values out of URLs and browser storage. Support keyboard navigation and narrow screens.

## 5. Trace downstream impact

Use the dependency information already used for lineage. Separate **depends on** from **observed change**. A dependency alone proves no value changed.

For the [listings example](../../examples/listings/ontology.yaml), compare the same street's StreetStats before and after a single price correction. Recompute at both versions using their captured inputs. Show the change in total price and average price per square metre where permitted. The listing count should stay unchanged. Do not attribute a multi-event difference to one correction.

Require independent authorization for the derived result and any disclosed dependency. Never expose a hidden input, raw SQL or a restricted intermediate value. Mark changed definitions, nondeterministic expressions, unsupported readers and exceeded limits explicitly. Never silently return a partial aggregate as complete. Run impact analysis on demand.

## 6. Undo by recording a correction

Offer Undo only for the latest effective edit on a record with complete coverage since that edit. Require a current, eligible action that can restore exactly the edited fields. Exclude provider effects, approvals, inaccessible values, unsupported casts, deleted records and changed source revisions. If restoring a null or removing an override cannot be expressed by that action, explain that reversal is unavailable.

Use the [preview and confirmation flow](action-playground.md#4-confirm-once) against live state. Show the target edit, current values and proposed restoration. Require a new reason and explicit confirmation. Recheck permissions, rules, source identity and intervening edits at commit. A stale proposal fails without writing. A lost reply remains an unknown outcome until reconciled.

Append one ordinary edit with a reference to the compensated edit. Never rewrite history. Restoring a value creates a new overlay value that can continue to mask future upstream changes. Explain this before confirmation. Defer arbitrary rollback, bulk undo and automatic reversal of dependent records.

## 7. Subscribe without losing commits

Provide an operator-only, newline-delimited JSON feed through `onto events`. With no cursor, start at the first tracked event. With `--after`, start strictly after the supplied cursor. Without `--follow`, stop at the committed head captured on entry. Follow mode continues in the same order across the backlog and new commits.

- Emit a stable event ID, opaque resume cursor, event kind, UTC time and object or action name where applicable. Include coverage status and a version handle only when reproducible. Exclude record keys, row values, actor details, reasons, credentials and raw SQL.
- Read from durable committed data in bounded batches. Consumers checkpoint only after processing a complete line and deduplicate by event ID. Delivery is at least once across reconnects. Reject unknown, corrupt and foreign cursors explicitly.
- A disconnected subscriber must never block a writer. Preserve optional best-effort OpenLineage delivery separately. An unavailable collector cannot roll back an edit or create a hole in the local feed. Defer webhooks, brokers and hosted subscriptions.

## Release gates

1. Run A–D on both edit stores. Check source bytes, overlay values, three immutable edits and one compensation reference after restart. Replay emits no new edit or provider effect.
2. Start tracking an existing project. Verify earlier audit entries survive without invented snapshots. Change an unedited field, an overridden field and a linked row externally. Exercise a gap, an uncovered edit and a new baseline. Older verified answers remain stable.
3. Interrupt capture, exhaust storage, corrupt a copy and restore a mismatched backup. Require no partial publication, silent fallback or lost live edits. Test source deletion, key reuse and incompatible definitions.
4. Race simultaneous writers, capture and subscription. Force transaction rollback, disconnect during delivery and resume from the last processed cursor. Compare the deduplicated feed with committed events. Repeat with OpenLineage offline.
5. Revoke grants after capture. Check historical reads, links, diffs, impact and Undo for leakage. Test hidden-only changes, justification, stale previews, duplicate confirmation, a newly failing rule and a lost reply.
6. Verify StreetStats with a known price delta, an unrelated street and an unchanged aggregate. Include a changed definition and an over-limit query.
7. Automate the keyboard journey at desktop and 390 pixels. Keep existing live CLI, policy, MCP, shared PostgreSQL, deployment and release suites green. Publish backup and restore instructions and measured capture size and replay time before release.
