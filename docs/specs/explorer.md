# Onto v0.11.0 — Explore records and relationships

**Draft for review · 21 December 2026**

A first-time user should be able to find a listing, open its agent and return to the same search results without knowing a key or writing SQL. The explorer stays read-only and shows exactly what the current purpose allows.

## First run

Use the [starter project](../../examples/listings/README.md#explore-a-local-project). After connecting, the user sees both listings. Search for `120000`, open listing `1`, then follow **Agent 7 · Ana Pop**. The agent view shows the name and ID. The phone stays hidden. **Back** returns to listing 1, then to the filtered list. **Clear** restores both listings. Open **Graph** to see how Listing connects to Agent.

This replaces the [v0.10 requirement for explicit submission](local-serving.md#4-explore-exactly-one-purpose) only for bounded browsing of ordinary readable fields. Direct lookups, custom SQL and access requiring justification still need an explicit user action.

## 1. Open on records

- Make **Records** the default view after connection. Keep the current object selector, purpose, agent access summary, **By key** and **SQL query**. Prefer Listing when visible, otherwise the first visible object in name order.
- Load page one on connection or object selection. Show the readable key first and up to three other readable fields in catalog order. Use one bounded MCP `query` in JSON format. Request 11 rows, show 10 and use the extra row to enable **Next**. Keep **Previous** and the current range. Avoid count queries and background prefetch.
- If the key is hidden or needs justification, show ordinary fields without clickable rows. Never order by a hidden or masked key. If no ordinary fields are available, explain how to request justified access. If the catalog is empty, retain the grants guidance and issue no data query.
- Keep zero rows, zero matches, a busy server and a failed read distinct. Clear stale data on failure and offer an explicit retry. When limits prevent browsing, preserve direct lookup and SQL for narrower reads.

## 2. Find a record

| Control | Behavior |
|---|---|
| Search | Match a case-insensitive literal substring across displayed columns. Show the scope beside the input. Enter or **Apply** submits once. |
| Filter | Pick one readable preview column and choose **Equals**, **Is empty** or **Is NULL**. Compare equality against the exact displayed text. Empty means an empty string. |
| Sort | Activate a column header to alternate ascending and descending order. Indicate direction visually and with `aria-sort`. |
| Clear | Remove search and filter, restore default ordering and return to page one. |

Apply search and filter together to the whole permitted relation before sorting and paging. Changing criteria resets the offset. Page buttons use the last applied criteria. Sort by the underlying values with nulls last. Numeric prices sort numerically and CSV strings retain text order. Break ties with the readable key, or all remaining displayed fields if no key is available. Default to key order or displayed column order. Pages reflect live data and can shift after source changes.

Reuse the existing query builder. Take identifiers exclusively from the current `describe` response and quote them. Choose operators and sort directions from fixed lists. Encode input as a literal, including apostrophes, backslashes, percent and underscore. No free-form SQL fragments in browsing controls. Keep manual SQL separate and user-submitted.

## 3. Read a record

Open a key with MCP `get` and present the object name, key, labeled field values and linked records. Keep **View JSON** as an optional disclosure of the same response. Use text rendering throughout. Preserve zero, false, empty strings, Unicode, leading zeros and large keys. Never round a key through a JavaScript number. If the exact target key is unavailable, disable navigation.

Build labels from visible catalog fields only. Mark fields requiring justification. Show a missing value as unavailable when the response cannot distinguish null from omission. Never infer why a field or record is absent. Use one unavailable state for a missing, denied or ambiguous record.

Keep justified access deliberate. Allow a reason on a single explicit lookup or SQL submission. A successful justified read follows existing audit rules. Never carry the reason into another request, history entry, automatic page load or link traversal. Clear justified results when leaving the view.

## 4. Follow relationships and return

Render a record link only when `describe` advertises it and `get` returns a linked object with a usable visible key. Use the declared target and key. Never parse the human-readable join expression or guess links from field names. Opening a link makes a fresh scoped lookup. A protected target key requires a new explicit justification. Show missing links without probing for hidden records.

Provide an in-page **Back** control. Retain ordinary navigation state in memory, including object, applied search, filter, sort, page and focus target. Re-read the destination on return. Never replay custom SQL or a justified lookup automatically. Return to the input form if access requires a new reason. Handle cycles one click at a time. Backtracking requires no reverse relationship in the ontology.

## 5. See the ontology

**Graph** shows one labeled node per visible object and a directed edge per visible named link. Include isolated objects, self-links and multiple links between the same pair. Highlight the selected object and its immediate neighbors. Selecting a node opens its Records view. Returning to Graph restores focus to that node.

Build the graph entirely from `describe` with bundled HTML, CSS and SVG. Opening it triggers zero record reads. Include a keyboard-accessible list of the same objects, link names and targets. Keep that list usable on narrow screens and when the diagram is crowded. No external layout service or graph database.

## Boundaries

Keep the [local HTTP contract](local-serving.md#http-contract), [service limits](../../deploy/README.md#service-limits) and v0.10.1 tab authentication. Only the verified token may survive refresh in sessionStorage. Keep keys, queries, filters, results and reasons out of URLs and browser storage. On disconnect or failed authentication clear all views and navigation state. Ignore late responses after a newer request, view change or disconnect.

Use the existing authenticated MCP endpoint. The server enforces grants on every call. The browser may discover tools and call only `describe`, `query` and `get`. Keep action information visible. Defer action previews and execution, policy editing, saved searches, exports and shared-service UI.

## Release gates

- Complete the first-run walkthrough using only the keyboard at desktop width and at 390 CSS pixels. Verify visible focus, announced loading and error states, and no page-wide horizontal scrolling.
- With at least 23 records, find a match beyond page one. Combine search and filter, sort tied values in both directions and traverse every page without duplicates on unchanged data. Cover empty strings, nulls, literal wildcard characters, quotes, markup, leading zeros and keys above the JavaScript safe integer range.
- Run the [listings example](../../examples/listings/ontology.yaml) as `listing-maintenance`. Confirm four nodes and three edges including StreetStats → Street. Follow Listing → Agent and back. No phone field or value appears in any response used by the explorer. As `agent-outreach`, expect only Agent and no edges. Verify browsing never requests phone and an explicit justified lookup logs access.
- Test empty grants, hidden keys, missing targets, cycles, isolated nodes and repeated links. Verify graph and list agree. Inspect requests for bounded reads, correct literal handling, zero mutations and zero external traffic.
- Delay responses while switching objects and disconnecting. Exercise limits, restart, refresh and blocked tab storage. Confirm old results never reappear and no reason is replayed.
- Add repeatable browser coverage for the main journey and denial cases. Keep existing CLI, local HTTP, stdio, shared service and release checks green. Update the quick start and manual validation checklist when the UI ships.
