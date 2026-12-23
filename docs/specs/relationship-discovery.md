# Onto v0.22.0 — Relationship discovery

**Draft for review · 23 December 2026**

An operator who has connected orders and buyers should be able to find a
likely relationship, see how often it holds and approve it in Author. The
operator decides whether the two fields have the same business meaning.
Matching every row can still be a coincidence.

## 1. Walkthrough

Start with a disposable local project containing the `orders` tab from
[operations.xlsx](../../tests/operations.xlsx) and a SQLite database in the
same directory. Prepare the database once.

```sh
sqlite3 shop.db "CREATE TABLE buyers (id TEXT PRIMARY KEY NOT NULL, name TEXT);
INSERT INTO buyers VALUES ('007','Ana'), ('008','Ion');"
```

Use this opening `ontology.yaml`. Both objects already have permanent keys.
The spreadsheet contains orders `001` and `002` for the same buyer.

```yaml
objects:
  orders:
    source: xlsx://./operations.xlsx#orders
    key: id
    properties:
      id: {type: text}
      buyer_id: {type: text}
  buyers:
    source: sqlite://./shop.db#buyers
    key: id
    properties:
      id: {}
      name: {}
purposes:
  local:
    reads: [orders.id, orders.buyer_id, buyers.id, buyers.name]
  support:
    reads: [orders.id, buyers.name]
actions: {}
```

Run the proposed command from the project directory.

```sh
onto discover --links local
```

```text
orders.buyer_id → buyers.id
  Name matches buyer + id · text → text
  2 of 2 references matched (100.0%) · 0 unmatched · 0 null
  1 distinct reference · 2 distinct target keys
  Review · only one distinct reference
Review suggestions in Author? [y/N]
```

1. Choose **Yes** and connect with the private operator token. Inspect the
   evidence and accept the proposed name `buyer`. Verify that the draft adds
   exactly one entry under `orders.links`, `buyer: {via: buyer_id, to: buyers}`.
2. Check that `local` gains forward and incoming navigation. The `support`
   purpose gains neither. Review the YAML, download it and replace the file
   in the disposable project. Keep the original for comparison.
3. Run `onto doctor --connect` and `onto serve --local local`. Open order
   `001`, follow **buyer** to Ana and return through **Incoming** to both orders.
   Run discovery again. The existing edge must disappear from suggestions.

Target under two minutes from starting discovery on this configured project
to following the link in Explorer. Include authentication and export time.

## 2. Command and trust boundary

`onto discover --links [purpose]` honors `ONTO_DIR`. Require a valid local
project. Infer a purpose only when exactly one exists. Reject ambiguous,
unknown or shared configurations before connecting. Explain that discovery
reads configured sources and may use credentials. Only run in trusted projects.

Use the selected purpose's current read view, including corrections and row
filters. Require ordinary read access to the source key, source field and
target key, as for [incoming traversal](ontology-exploration.md#3-read-one-incoming-group).
Exclude denied and justification-only fields before matching. Never accept a
blanket justification or fall back to a broader purpose. In particular, an
identifier-tagged email cannot become a suggestion through this command.
Preserve existing audit behavior for any evaluated identifiers.

Report aggregate evidence only. Never print or persist example values,
unmatched IDs, source locations, connection strings or credentials. Do not
disclose excluded names, counts or reasons through a narrower purpose.
An unmatched reference means no visible target in this scan. It does not
prove that a row is missing upstream.

Print results in stable order. Prompt only with suggestions and terminal
input and output. Declining, EOF or redirected I/O ends after the report.
A complete scan with no suggestions succeeds. Invalid arguments, connection
failures, inconsistent reads or exceeded budgets exit nonzero with a safe
diagnostic and no partial report or Author launch.

## 3. Candidate selection

Use declared source-backed objects across existing file, spreadsheet,
relational and REST connectors. Require a declared single-column key on
each end. Exclude derived SQL objects and temporary previews. Keep existing
`init` hints, imported foreign keys and hand-authored links intact.

- Compare a non-key property with another object's key. Skip self-links
  and already declared `(source, via, target)` triples under any name.
  Never propose an inverse declaration or automatically replace a link.
- Consider text with text and integers with integers. Exclude floating
  point, decimal, boolean, temporal and mixed text/integer pairs. Compare
  exact values using the same lossless text representation as record
  navigation. Never trim, case-fold or parse data values. Preserve `007`,
  empty text, signed integers and integers beyond JavaScript's safe range.
- For names only, lowercase ASCII and treat hyphens as underscores. Match
  `<target>_<key>` or `<target>_id` using the object name or that name with
  one trailing `s` removed. Also match identical field and key names other
  than bare `id`. Show the actual rule that matched. Avoid fuzzy spelling,
  dictionaries and model calls.
- Consider compatible pairs without a name match only when the stronger
  value-only criteria below hold. If several targets qualify for a field,
  group them as alternatives. Include any existing destination for that
  field only if visible. Never select a winner automatically.

## 4. Evidence and ranking

Read each participating object once into a bounded projection for the run.
Reuse connector batching and page limits. Compare against indexed target
keys in memory. Never send a list of values from one source to another.
Read no sample rows as a substitute for a full comparison. The report
describes one observation across sources, with no atomic snapshot guarantee.

Require unique, nonblank visible keys on both objects. Exclude an object
with invalid identity and explain the problem for that visible object.
Fail the scan if a connector cannot supply a complete result. Count each
non-null source row once, including repeats. Count nulls separately. Empty
or whitespace-only references are non-null and unmatched. Show matched,
unmatched, null, distinct non-null references and distinct target keys.
Coverage is matched rows divided by non-null references. Omit pairs with
no matches. Apply thresholds before rounding percentages for display.

| Label | Required evidence |
|---|---|
| High | Name match, at least 10 distinct matching references, at least 99% coverage and no competing destination |
| Review | Name match and at least one match, with any shortfall or ambiguity explained |
| Review · values only | No name match, at least 10 distinct matching references and 100% coverage |

These are deterministic review priorities, not probabilities. Ambiguity
downgrades High to Review. Show all qualifying alternatives together.
Order groups by best priority, then source and field. Within a group order
by priority, descending coverage, then target name. For example, 1,247
matches out of 1,250 references yield 99.8% coverage and three unmatched
rows. Repeating a single matching ID 1,247 times cannot earn High.

Apply the existing local query timeout, memory and result limits to discovery.
Bound the candidate set before building indexes and the final report before
opening Author. Start with 1,000 compatible pairs per run. On overflow,
suggest a narrower purpose. Never truncate to the first page or silently
compare a subset. Release projected values and indexes before serving.

## 5. Review in Author

The connected CLI completes discovery before it starts the
[offline editor](visual-ontology-authoring.md#2-open-a-private-draft).
Pass the opening YAML and aggregate report in memory to that process.
If the file changed during discovery, require a rescan. Plain `onto author`
remains offline. No browser request can trigger a scan, supply a source
path or change the discovery purpose. Keep reports behind the existing
operator token and out of MCP, browser storage, telemetry and exported YAML.

Show a **Suggested relationships** list with the scan purpose, observation
time, evidence and warnings. Provide keyboard-accessible **Accept** and
**Dismiss** controls on desktop and mobile. Dismiss changes only this draft's
review list. Allow undo. Closing the session forgets decisions.

Propose the source field without a trailing `_id`, otherwise the target
object name. Require an editable, nonempty, valid link name. On a field or
link collision require a different name. Accept adds only the ordinary
`via` and `to` entry to the draft. Resolve competing suggestions for that
field together. Keep manual editing available for intentional multiple links.

Use existing validation, graph, incoming lists, policy diff and download
controls. Show traversal changes for **every purpose**, including wildcard
grants. Never add reads, remove identifier tags or change keys, filters,
actions or sources. A rejected or invalid edit leaves the draft intact.
Invalidate the evidence after changes to sources, keys, fields or access
rules. Recheck duplicate links and collisions after every link edit.
A rescan requires rerunning the CLI. Download remains explicit and never
writes the project or changes a running service.

## 6. Release gates

- Run the walkthrough on a fresh fixture. Check both directions, the
  restricted purpose, a second scan, a dismissed suggestion and a renamed
  link. Assert the original files remain byte-identical until replacement.
- Test exact ranking boundaries, all-null and empty inputs, duplicates,
  leading zeroes, large integers, incompatible types, repeated IDs,
  unrelated sequential IDs, ambiguous targets and stable ordering.
- Verify row filters and corrections affect coverage. Prove denied and
  protected columns cannot influence rankings or appear in reports.
  Exercise a hidden target, a visible unmatched reference and a tagged key.
- Exercise cross-source joins, batched worksheets, REST pagination and
  errors, partial responses, timeout, memory and candidate limits. Verify
  no repeated reads per pair and no source values in diagnostics.
- Test non-interactive output, token isolation, stale drafts, collisions,
  keyboard and narrow-screen review, access changes and export. Run existing
  CLI, connector, policy, Author, Explorer and MCP regression suites.

Leave automatic application, background rescans, composite keys, fuzzy
value matching, source repairs and persistent dismissal history out of v0.22.0.
