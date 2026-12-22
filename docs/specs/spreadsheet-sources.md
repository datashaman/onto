# Onto v0.18.0 — Spreadsheet sources

**Draft for review · 22 December 2026**

An operator should be able to give an agent access to orders in a spreadsheet, keep buyer emails private and correct an amount without changing the workbook. When someone sorts the sheet, the correction must follow the order.

## 1. Walkthrough

In an empty project, save `operations.xlsx` with two visible worksheets. Paste each table starting at A1. Store both ID columns as text before entering values so the leading zeroes survive.

**Customers**

| id | name | email |
|---|---|---|
| 007 | Ana | ana@example.test |

**Orders**

| id | buyer_id | amount |
|---|---|---|
| 001 | 007 | 120 |
| 002 | 007 | 150 |

Close the workbook and run the proposed commands.

```sh
onto init ./operations.xlsx
onto test
onto author
```

1. Discovery identifies both text keys, the integer amount and a possible identifier on `Customers.email`. The generated denial cases pass. No records appear in Author.
2. In [Author](visual-ontology-authoring.md), review the types and confirm that both IDs are permanent business identifiers. Add `Orders.buyer` via `buyer_id` to Customers. Keep the email tag and grant `local` only `Orders.id`, `Orders.buyer_id`, `Orders.amount`, `Customers.id` and `Customers.name`.
3. Review the access changes and download the YAML. Stop Author, replace the project configuration after review and update the policy cases for the new grants. Keep the email denial.

```sh
onto test
onto doctor --connect
onto get local Orders 001
onto serve --local
```

Order `001` shows Ana and amount `120`. Follow **buyer** to `007`, then **Incoming** back to both orders. Neither the email field nor its value appears. Repeat against a private Google spreadsheet in a fresh project using the same cells and grants.

## 2. Select worksheets

| Discovery command | Generated source for Orders |
|---|---|
| `onto init ./operations.xlsx` | `xlsx://./operations.xlsx#Orders` |
| `onto init sheets://sales` | `sheets://sales/42` where 42 is the numeric tab ID |

Accept repeated `--sheet NAME` selectors using exact tab titles, followed by existing `Object=key` overrides. For example, `onto init ./operations.xlsx --sheet Orders Orders=id` selects one worksheet. Without selectors, inspect visible grid worksheets in workbook order. Report skips. An invalid explicit selection or override, ambiguous object names ignoring case or no eligible worksheets fails the import. Never leave partial output or replace existing configuration or tests. Directory discovery remains unchanged.

Use one object per worksheet. For the first release require plain object and header names using the existing grammar. Explain how to rename unsupported titles or headers in a copy. Never silently sanitize or merge names. Require one rectangular table beginning at A1 with literal text headers in row one. Reject gaps in the header, duplicate names ignoring case, populated columns without headers and merged cells intersecting the table. Ignore trailing formatting and rows with no cell content anywhere in the table. A row with content only in an unpublished column still requires a key. Preserve internal blank cells and align short rows by column position.

Exclude hidden tabs even when explicitly selected. Include filtered and hidden rows and columns in a selected tab. Warn during discovery that hiding cells does not restrict access. Use grants for that. Never infer relationships from matching values. Operators declare links in Author or YAML, including links to existing file and database objects.

## 3. Preserve values and identity

Scan every populated row of a selected worksheet within the operation budget. Generate ordinary properties with a spreadsheet-only `type` declaration so offline review and later reads have the same contract.

```yaml
objects:
  Orders:
    source: xlsx://./operations.xlsx#Orders
    key: id
    properties:
      id: {type: text}
      buyer_id: {type: text}
      amount: {type: integer}
```

| Cell content | Contract |
|---|---|
| Literal text | `text`. Preserve whitespace, Unicode, empty strings and leading zeroes. Never parse numeric-looking text. |
| Whole numbers within ±9,007,199,254,740,991 | `integer`. A display mask such as `000` does not turn the number 7 into a text key. |
| Finite numbers including fractions | `real` when a fraction occurs. Accept whole numbers in a declared real column. Reject unsafe whole numbers and nonfinite values. |
| Boolean | `boolean`. Preserve false separately from zero. |
| Missing cell | Null. An entirely blank column has no inferred type. |

Omit columns with incompatible types, formulas, errors, date or time serials, unsupported values or no evidence of type. Report the column and reason. Never evaluate formulas, consume cached formula results or follow external references. Require literal text for dates, exact decimal strings and long identifiers. A declared column containing an incompatible cell fails the entire read. Operators can explicitly type an empty column in YAML or Author. Reject `format` on spreadsheet objects and spreadsheet type declarations on other sources.

For discovery, prefer a verified `id`, then a single verified `*_id`. These are suggestions. Only the operator can confirm that a unique value is a permanent identity before enabling corrections. Otherwise report candidates and require an explicit override. A key must be text or integer, unique and present on every record. Reject empty and whitespace-only keys. Compare text exactly. Never use a row number, formula or generated sequence. Skip unresolved tabs during unrestricted discovery. A header-only tab needs a manual declaration until it has data.

Recheck keys and declared columns on every connected read before applying edits. Bind columns by header name. Reordering rows or columns must preserve identity. Additional named columns remain unpublished. A missing declared header, duplicate key or incompatible type fails the affected read without partial output. Deleted records stay absent. Never reuse retired IDs. Onto cannot detect every reassignment of a business key between observations.

## 4. Open sources safely

### Excel

Accept existing project-relative `.xlsx` files only. Apply the [local database path checks](relational-sources.md) including opened-file identity, traversal, links and private storage exclusions. Reserve one literal `#` for the exact worksheet title. Reject encrypted, macro-enabled and malformed packages. Never extract entries to the project, resolve external XML entities or open linked files. Bound compressed and expanded bytes, entry counts and cell allocation before expanding untrusted dimensions. Reject changed inputs during reads. A renamed or missing worksheet requires explicit configuration review. Never fall back to its old position.

### Google Sheets

Resolve the existing alias grammar to `SALES_SPREADSHEET_ID` and `SALES_ACCESS_TOKEN` for `sheets://sales`. The operator supplies a short-lived OAuth token with the [Sheets read-only scope](https://developers.google.com/workspace/sheets/api/scopes) and an identity with viewer access to the intended document. Keep the alias bound to that document for the lifetime of the project. Changing documents requires a fresh project or an explicit identity and edit review.

Use only verified HTTPS requests to the fixed [Sheets API spreadsheets.get endpoint](https://developers.google.com/workspace/sheets/api/reference/rest/v4/spreadsheets/get). Validate the document ID as a single path segment. Send the token only in the Authorization header. Reject redirects and caller-supplied hosts, URLs and ranges. Resolve tab IDs, including zero, to current titles from metadata. Quote titles for range selection and verify the returned document, tab ID and visibility before accepting data. A rename preserves the binding. A replacement tab with the old title and a different ID must fail.

Request only the metadata and selected grids needed to decode [literal cells and number formats](https://developers.google.com/workspace/sheets/api/reference/rest/v4/spreadsheets/cells). Reuse one bounded data response per document per operation. Never combine pages from different revisions or promise consistency across documents. Reject incomplete or oversized responses. On expired credentials, explain how to refresh the environment and restart the process. Report permission, quota and availability failures without returning stale data. No interactive login, token persistence or background polling.

For both connectors, enforce existing memory and deadline budgets, cancel incomplete work and discard partial results. Diagnostics may name the object, field and cell coordinate. Keep values, formulas, document IDs, tokens, request URLs and raw provider errors out of diagnostics, generated files, logs and browser configuration responses.

## 5. Review, correct and replay

Reuse [relational discovery](relational-sources.md) defaults. Generate deterministic YAML, identifier suggestions, empty local reads, no actions and denial cases. Explain that identifier detection is incomplete. Author displays the declared types, supports key and type selection and warns about changes affecting existing edits. Keep Author, offline doctor, test, explain, compare and diff usable without the workbook or credentials. Only connected checks verify live data. Reject shared serving before opening either source.

Apply the existing purpose, identifier, justification and audit rules to CLI, explorer, local HTTP and stdio MCP, joins, derived objects, previews and actions. Reuse SQLite and PostgreSQL edit stores. Corrections never modify source cells. Changing a key or source binding requires operator review before reusing history. Never migrate edits automatically.

Support [snapshots](temporal-ontology.md) and [reconciliation](source-reconciliation.md) for otherwise eligible local Excel projects. Capture each distinct workbook once and replay every declared tab from those bytes. Warn before capture that the private copy includes **all tabs and cells**, including hidden and unselected content. Preserve existing snapshot permissions, integrity checks and earlier supported versions. Never consult the live workbook during replay.

Google Sheets supports live reads, corrections and edit history only. Reject snapshot capture for the entire project before copying any input if it contains a remote sheet. Explain that automated source-change review requires snapshots and is unavailable here. Operators who need replay can start a separate project from an Excel export.

## Release gates

1. Run the walkthrough with a real Excel workbook and a private Google spreadsheet. Verify deterministic discovery, explicit selection, overrides, denied email, offline Author export and safe reruns. Use recorded synthetic API fixtures in normal CI and a disposable viewer account for the live release check.
2. Exercise sparse rows, hidden data, duplicate headers, mixed types, merged ranges, formula caches, errors, dates, blanks, false, zero, unsafe integers and text `001`. Check that drift fails without leaking values or returning partial results. Reorder columns and rename a Google tab. Replace that tab and verify refusal.
3. Declare a local action setting only positive amounts. Correct `001` from 120 to 125, reverse the rows upstream and restart. Expect 275 in Onto and 270 upstream. Verify history, both edit stores, both connectors, duplicate-key rejection and deletion without resurrection.
4. Capture Excel before the correction. Capture the sorted workbook and verify that reordering alone opens no review. Then change the source amount to 130 and capture again. Expect one review for `001`. Accept the source and verify 280, then remove the live workbook and replay the original 270. Check that a mixed Google project publishes no snapshot.
5. Traverse both link directions by keyboard at desktop width and 390 CSS pixels and through MCP. Join to a CSV and a database object. Test masked joins, forged requests, justified email access and audit entries. Verify unchanged source bytes across Onto actions and no Google write requests.
6. Exercise path escapes, corrupt archives, excessive expansion, huge sparse dimensions, missing credentials, redirects, 401, 403, 429, timeouts and interrupted responses. Verify redaction, shared startup rejection and existing file, database, policy, temporal and browser suites. Smoke-test Excel on both packaged platforms.

Defer spreadsheet writes, formula evaluation, arbitrary ranges, multiple tables per tab, legacy Excel formats, continuous synchronization and remote snapshot capture.
