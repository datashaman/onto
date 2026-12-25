# Onto v0.15.0 — Explore the ontology in both directions

**Draft for review · 22 December 2026**

An operator investigating a listing should be able to answer “What else does this agent manage?” without writing SQL or adding a reverse link to YAML. A project owner should also be able to explain why a colleague with a different purpose cannot follow the same path.

## 1. Walkthrough

In an empty directory with `ONTO_DIR` and `DATABASE_URL` unset, run the existing read-only starter.

```sh
onto init
onto serve --local
```

1. Connect to the explorer. Search for `120000`, open Listing 1 and follow **agent** to **Agent 7 · Ana Pop**.
2. Under **Incoming**, open **Listing → agent**. See listings 1 and 2 with prices `120000` and `150000`. The original search belongs to the first page in the navigation trail. It does not filter this list.
3. Open Listing 2. Use **Back** to return to the related rows with focus on Listing 2, then to Ana, Listing 1 and the original filtered results. No phone field or value appears.
4. Open **Graph** and focus Agent. Follow the incoming edge to Listing, then the outgoing edge back to Agent. The arrow always points from Listing to Agent. Open **Records** explicitly to browse agents.

For the access comparison, use the separate [listings example](../../examples/listings/ontology.yaml). From its project directory, run the proposed command.

```sh
onto compare listing-maintenance agent-outreach
```

| Capability | listing-maintenance | agent-outreach |
|---|---|---|
| Read Agent.name | Allowed | Allowed |
| Read Agent.phone | Denied | Requires justification |
| Read Listing.price | Allowed | Denied |
| Browse Listing.agent from Agent | Available | Unavailable |
| Run CorrectPrice on Listing | Allowed | Denied |

The commands and interfaces introduced below are proposed for v0.15.0.

## 2. Discover both directions

A declared link has one identity, the declaring object and link name. For `Listing.agent`, the source is Listing, the joining field is `agent_id` and the target is Agent. Incoming traversal finds all source records pointing to one target. It creates no new link, field or inverse constraint.

Extend local HTTP `describe` with structured `via` on each already visible link. Preserve `to`, the human-readable `join` and the existing visibility rules. Derive incoming groups by indexing those links by target. Never parse SQL text, infer a relationship from matching names or reveal an otherwise hidden endpoint.

- **Graph** shows the visible schema. Keep links requiring justification distinguishable from links that can be followed immediately. A visible link alone does not authorize a record read.
- **Incoming** on a record offers a group only when the source key, joining field and target key are all readable without justification. Check all three again on the server. Build the groups from metadata alone, with no counts, existence probes or automatic queries.
- Separate two links from the same source to the same target by name. Show a self-link once in each direction with one declared edge. Include isolated and derived objects. A SQL dependency alone creates no edge.

## 3. Read one incoming group

Add a read-only `incoming` tool to authenticated local HTTP MCP. The explorer and agents use the same operation. For Agent 7 the first request and response have this shape.

```json
{"source":"Listing","link":"agent","key":"7"}
```

```json
{
  "rows": [
    {"listing_id":"1","price":"120000","agent_id":"7"},
    {"listing_id":"2","price":"150000","agent_id":"7"}
  ],
  "next": null
}
```

- Resolve the target and join from the named declaration. Accept only `source`, `link`, the target `key` as exact text, an optional nonnegative integer `offset` and an optional recorded `version`. Reject unknown arguments. The client cannot supply a purpose, join expression, SQL, projection or justification.
- Require one visible target row. Apply the same key conversion and equality as forward navigation. A null joining value has no target. Preserve text including leading zeroes. Do not convert numeric keys through JavaScript numbers. A missing, ambiguous or inaccessible target, invalid link or unusable source identity returns one generic unavailable result. Only a verified, accessible target can yield a successful empty page.
- Use the purpose-scoped effective views, including corrections, [released overrides](source-reconciliation.md) and derived objects. Filter by the relationship before paging. Order by the native source key ascending. Require stable unique keys for navigation. Never silently select an arbitrary duplicate.
- Return the source key and up to three other ordinarily readable fields in the same order as Records. Encode non-null scalars as exact text and preserve null separately. Read at most 11 matching rows per page to display 10. Return the next offset only when another row exists. Avoid total counts, per-row lookups and background prefetch. Honor existing service limits and return an explicit error on truncation or timeout.
- Present the target, named link, visible range, **Previous** and **Next**. Opening a row uses the normal record detail view. Distinguish no related rows from an unavailable relationship, a busy server and a failed read. Retry only the failed read. Live pages can shift as data changes.

When opened from a [recorded version](temporal-ontology.md), pin the target, incoming rows, opened records and subsequent links to that same version. Use current grants and existing replay checks. Never fall back to live data. Keep historical records read-only until the user explicitly chooses **Current**.

## 4. Navigate the graph and return

Build on the [existing explorer](explorer.md). Provide separate **Incoming** and **Outgoing** lists for the focused object. Label every entry with the source, declared link name and target. Selecting a relationship moves focus to the opposite endpoint in Graph. Keep the selected edge identifiable when several connect the same objects. Selecting an object node still opens its Records view. Graph focus has no record key and never implies a particular related record.

Keep the diagram and keyboard list equivalent. Opening Graph, changing focus and following edges issue zero record reads. Use the bundled SVG and HTML. Provide visible focus, direction labels independent of color, and an accessible list when the graph is crowded. Handle cycles one user gesture at a time.

Back restores graph focus or the previous record, related page, applied criteria, scroll position and focus as appropriate. Re-read ordinary data on return. Keep state in memory. Never replay a justified read, custom SQL, preview or confirmation. Discard late responses after navigation or disconnect. Keep keys, versions, results and reasons out of URLs and browser storage. Preserve the existing tab token behavior.

## 5. Compare two purposes as the operator

`onto compare <left-purpose> <right-purpose> [--json]` compares two declared purposes in the same local ontology. Run it offline with the same policy evaluator as `onto explain` and MCP discovery. Read only configuration. Never open sources, create an edit store, invoke actions or require a running server. Keep [policy changes between revisions](policy-safety.md) in `onto diff`.

Show both columns for every declared field, named link and action, including equal decisions. Group by object and mark differences in text. Include the action target and fields it sets. Distinguish a configured action grant from success on any particular record. Show forward and incoming navigation separately. Forward traversal requires ordinary access to the joining field and target key from an open record. Incoming also requires the source key. Show schema visibility separately from ordinary traversal.

For JSON, return `left`, `right` and a deterministic `rows` array sorted by object, kind and name. Each row contains `object`, `kind`, `name`, `left` and `right`. Use kinds `field`, `link_visible`, `forward`, `incoming` and `action`. Field decisions are `allowed`, `requires_justification` or `denied`. Other decisions are booleans. Action rows also include `set`. Succeed with exit 0 even when differences exist. Unknown purposes, invalid configuration and shared projects exit 2 with empty stdout and a safe diagnostic on stderr.

Comparison is operator-only. A local token cannot enumerate other purposes, compare grants or change its purpose. Exclude record values, credentials, source locations, SQL, rule text and actor details from both formats. Never add comparison results to browser metadata.

## Boundaries

No visual editing, generated YAML, recursive record expansion, inferred links, reverse writes, new connectors or shared-service UI. Keep existing forward reads, direct agent actions, previews and stdio clients compatible. [Visual authoring](visual-ontology-authoring.md) can build on the same declared link identity in v0.16.0.

## Release gates

1. Complete the starter journey by keyboard at desktop width and 390 CSS pixels. Check focus restoration, loading announcements, empty and retry states, no page-wide overflow and no external requests. Verify zero record reads while exploring schema and one bounded request per related page.
2. Use 23 matching rows plus unrelated rows. Expect pages of 10, 10 and 3 without omissions or duplicates on stable data. Cover self-links, parallel links, cycles, derived sources, null joins, missing and duplicate keys, quotes, markup, leading zeroes and integers beyond JavaScript’s safe range. Check that every incoming row links back to the selected target.
3. On SQLite and PostgreSQL edit stores, move a relationship with a correction, change the upstream value and accept the source. Verify both affected groups and forward reads live and at each recorded version. Corrupt a snapshot and verify no live fallback.
4. Hide or protect each required field separately. Check catalog, graph, list, errors and direct forged MCP requests for leaked names, values, counts or existence signals. Verify that a previous justification grants no automatic traversal. Delay a response across navigation, disconnect and reconnect.
5. Reproduce the comparison table offline with sources unavailable. Check both output formats against field explanations, action discovery and actual navigation under each purpose. Swap columns, compare a purpose with itself and test unknown purposes. Confirm no data, audit or edit files are created and no comparison tool appears over MCP.
