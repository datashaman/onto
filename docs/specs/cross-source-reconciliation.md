# Onto v0.27.0 — Cross-source record reconciliation

**Draft for review · 23 December 2026**

A customer has three IDs, two email addresses and a shared phone number.
Which records belong together? Which email should an agent use? Onto should
let a reviewer answer those questions separately, explain each answer and
reverse it without changing any upstream record.

[Relationship discovery](relationship-discovery.md) finds ways to join
objects. [Source reconciliation](source-reconciliation.md) handles upstream
changes under a correction. This release adds a read-only view of identities
confirmed across source objects. All syntax and commands below are proposed.

## 1. Walkthrough

In an empty directory, save these synthetic deliveries.

```sh
cat > crm.csv <<'CSV'
id,name,email,phone
C1,Jane Smith,jane@example.test,082 123 4567
C2,Sam Lee,sam@example.test,011 555 0000
CSV
cat > billing.json <<'JSON'
{"id":"B7","name":"J. Smith","email":"jane@old.test","phone":"0821234567","balance":120}
{"id":"B8","name":"Pat Jones","email":"pat@example.test","phone":"0211234567","balance":0}
JSON
cat > contacts.csv <<'CSV'
id,name,email,phone
S4,Jane Smith,JANE@example.test,0821234567
S5,Sam Lee,sam@example.test,0115550000
S6,Samuel Lee,other@example.test,0115550000
CSV
```

Save this proposed `ontology.yaml`.

```yaml
objects:
  CRM:
    source: crm.csv
    key: id
    properties: {id: {}, name: {}, email: {}, phone: {}}
  Billing:
    source: billing.json
    key: id
    properties: {id: {}, name: {}, email: {}, phone: {}, balance: {}}
  Contacts:
    source: contacts.csv
    key: id
    properties: {id: {}, name: {}, email: {}, phone: {}}
reconciliation:
  Customer:
    sources: [CRM, Billing, Contacts]
    match:
      - {fields: [email], normalize: [trim, lowercase]}
      - {fields: [phone], normalize: [digits]}
    fields: [name, email, phone, balance]
    prefer: {name: CRM, balance: Billing}
    reviewers: [steward]
purposes:
  steward:
    reads: [CRM.*, Billing.*, Contacts.*, Customer.*]
  support:
    reads: [CRM.*, Billing.id, Billing.email, Billing.phone, Billing.name, Contacts.*, Customer.id, Customer.name]
actions: {}
```

Run the scan. The two files in CSV format stand in for a CRM and a sheet.
Changing connectors should require only ordinary source configuration.

```sh
onto reconcile steward Customer
onto serve --local steward
```

Expect two anchor rows and one unattached billing row.

| Anchor | Candidates | Review |
|---|---|---|
| C1 | B7 by phone, S4 by email and phone | One proposal. Name and email differ |
| C2 | S5 by email and phone, S6 by phone | Ambiguous. Two contacts compete |
| None | B8 | Unmatched. No candidate |

1. Open **Reconcile records** in Explorer. Compare C1, B7 and S4. Check
   the original values and the reasons for each match. Before confirmation
   `SELECT * FROM customer` returns zero rows.
2. Confirm all three as one customer with a reason. Copy the generated
   customer ID. The preferred CRM name is Jane Smith. The balance is 120.
   Phone formatting differs but the normalized numbers agree. Email is
   unresolved and reads as null. The original addresses remain visible in review.
3. Choose CRM for email, preview the change and confirm with a reason.
   Inspect provenance for the resulting address. Restart Onto and verify
   that the identity and decision survive.
4. For C2, reject S6 and confirm S5 after checking the evidence. Rejecting
   S6 alone must never confirm S5. Leave B8 unmatched.
5. Run the following reads. Support sees two IDs and names. It cannot
   inspect billing balances, candidate lists or reviewer notes.

```sh
onto query support "SELECT id, name FROM customer ORDER BY name"
onto get steward Customer CUSTOMER_ID
onto reconcile steward Customer --history CUSTOMER_ID
```

Change only B7's balance to 160. A fresh read follows Billing. Now change
B7's phone to a different number. B7 has lost its only match. Withhold
Jane's unified row pending review, retain the decision history and leave
Sam visible. A reviewer can detach B7 and reconfirm C1 with S4. Jane keeps
her customer ID and her balance becomes null.

## 2. What a project declares

Add an optional top-level `reconciliation` mapping to local projects.
Each entry declares one virtual object with a generated text key `id`.
Validate names using ordinary object and property rules. Reject collisions
including SQL table names after case folding, duplicate definitions, empty
required lists, unknown options and unresolved references offline.

- `sources` lists at least two distinct existing source objects. The first
  anchors the identity. Its ordinary stable key identifies a review row.
  Other objects contribute at most one member each. Never infer the anchor
  from read order. Exclude derived objects, previews and other unified views.
- `match` lists alternatives. Every field within an alternative must match.
  Each input declares every matching field under the same name. Apply
  `normalize` in written order to each component. Omitting it means exact
  comparison. Reject unknown or repeated transforms and incompatible types.
- `fields` lists output properties, excluding the generated key. A property
  must exist on at least one source. Collect all declarations of that name.
  Require compatible types across contributors. Preserve tags and the most
  restrictive protection. Never publish an undeclared field on discovery.
- Optional `prefer` maps output names to contributing objects. One preferred
  source per field. No implicit fallback ranking.
- `reviewers` names existing purposes permitted to make decisions in the
  local operator interfaces. A read grant alone cannot authorize a decision.
  Require full review access as defined below.

Keep ordinary keys independent across systems. Never require identical
source IDs. Use existing local connectors and edit stores. No shared
service, fuzzy scoring, automatic identity merges, upstream writes,
background worker or external matching service in this release.

## 3. Candidate generation

Use complete current source reads with active Onto corrections applied,
as for ordinary local records. Bypass response caches for review and
confirmation. Group shared collections and workbooks. Honor connector,
memory, time and result limits. Check source keys before matching. Invalid
keys, missing columns, incompatible types, incomplete pagination or an
unavailable input make the scan incomplete. Fail the affected view closed
with a safe diagnostic. Never classify missing evidence as an unmatched
record or publish a partial scan. Independent source reads remain usable.

Compare text exactly or integers exactly within type. Text transforms
`trim`, `lowercase` and `digits` remove surrounding Unicode whitespace,
apply locale-independent Unicode lowercasing and retain ASCII digits
respectively. Preserve leading zeroes. Never guess a country code. Null,
blank or empty normalized components cannot match. Keep tuples typed and
separate so concatenated strings cannot collide. Normalization never edits
the original values.

Index each alternative and compare only anchor-to-member pairs. Deduplicate
a pair matching several alternatives and report every matching reason.
Do not follow matches transitively. A member that matches only another
member remains unattached. Bound candidate fan-out before materializing
pairs. If a limit is exceeded, explain which check to narrow and make no
decision from truncated evidence.

Classify each anchor once. Show `needs_review` for invalidated confirmations,
then `ambiguous` for competing eligible pairs, `proposed` for unreviewed
additions, `confirmed` for a settled group and `unmatched` otherwise.
Competition includes multiple members from one source or a member matching
multiple anchors. Never choose by row order, number of matching fields or
source preference. Show competing anchors together. Require an explicit
selection and acknowledge competing pairs in preview. A member already
assigned elsewhere requires a separate detach before reassignment.

Count unmatched non-anchor records separately. Show rejected pairs
separately from unmatched records. Count field conflicts independently
of identity states. A settled identity can still have unresolved fields.
Never sum overlapping counts into a total customer count.

## 4. Decisions and field resolution

Only a confirmed anchor with at least one confirmed member produces a
unified row. Confirmation records the exact selected members. Omitted
candidates stay pending unless explicitly rejected. New candidates cannot
alter a confirmed group. Enforce one active assignment per source record
within a view and one member per source per group, including concurrent
confirmations.

Resolve each field over confirmed members only.

| Evidence | Published value |
|---|---|
| No populated value | Null, marked missing |
| One populated value or agreement | Original value from the first agreeing source in declaration order |
| Disagreement with a current reviewer choice | Chosen member's original value |
| Disagreement with a populated preferred source | Preferred member's original value |
| Other disagreement | Null, marked unresolved |

Treat blank text as missing. Compare nonmatching fields exactly. For a
matching field use its declared normalization for agreement and reject
conflicting normalization definitions for the same field. Empty normalized
values cannot establish agreement. Never publish a normalized substitute.
A reviewer may override a preference. Show disagreement even when a
preference resolves it. Offer only populated contributing records as
choices. Do not accept arbitrary replacement text.

Show each field's resolution, contributing source object and key, and
whether a local correction supplied the value. For agreement list the
agreeing contributors. For missing or unresolved values there is no
winning source. Keep provenance separate from ordinary SQL columns and
existing record JSON. Opening a contributor uses normal purpose-bound
record access. Never expose connector locations or credentials.

## 5. Review interfaces

```text
onto reconcile PURPOSE VIEW [--json] [--check]
onto reconcile PURPOSE VIEW --review
onto reconcile PURPOSE VIEW --history CUSTOMER_ID [--json]
onto reconcile PURPOSE VIEW --history-pair ANCHOR_KEY SOURCE MEMBER_KEY [--json]
```

The default command is read-only. Report counts, matching reasons, stable
source references, field differences and available decisions. Sort by
anchor key, declared source order and member key. JSON version 1 includes
`view`, `checked_at`, `counts`, `anchors` and `unattached`. Use explicit
states, UTC timestamps and typed keys. Refuse oversized output with advice
to narrow the project. Keep reports private. With `--check`, exit 1 for
unmatched records, ambiguity, pending review or unresolved fields. Reviewed
rejections alone do not fail. Exit 0 for a completed report otherwise and
2 for usage, authorization, incomplete scan or storage errors. Never emit
partial JSON on error.

`--review` requires a terminal. Use the same operations in Explorer and
CLI. Select a proposal, inspect evidence, confirm membership, reject a
pair, detach a member, choose a field source or reverse a decision.
Show the proposed before and after values, affected identities and
invalidated choices. Require a nonblank reason and explicit confirmation.
Cancelling changes nothing. Keep values and reasons out of shell arguments.

In Explorer, separate **Identity** from **Field conflicts**. Provide
keyboard-accessible side-by-side comparison with a stacked narrow-screen
layout. Show missing, hidden and unresolved states distinctly where
authorized. After a stale preview, require a fresh review without silently
replaying selections. Preserve unrelated filters. Display the recorded
decision ID after success. Offer history by customer and by candidate pair,
including rejected pairs without a customer ID.

## 6. Durable evidence and changes

Use the existing local SQLite or PostgreSQL edit store. Append decisions
separately from source edits. Bind them to the project, view definition,
source identities, typed source keys and observed evidence. Persist an
opaque generated ID on first confirmation. Keep it stable across restarts,
row reordering, field decisions and replacement of a non-anchor member.
A group losing its last member disappears from reads. Retain its history
and never recycle the ID for a different anchor.

- Bind confirmed and rejected pairs to their matching inputs. A changed
  normalized tuple or missing member requires fresh review. Suppress a
  stale confirmed group in full. A stale rejection no longer suppresses a
  candidate. A formatting-only change preserving the tuple keeps the match.
- Bind explicit field choices to the compared values and membership. On
  change, retire the choice and reopen any remaining disagreement before
  applying a preference again. Unreviewed preferences follow current
  source values. An unrelated field change leaves other decisions intact.
- Changed source bindings, key definitions or reconciliation semantics
  invalidate affected evidence. A grant change immediately changes access.
  Never transfer decisions to a replacement source by name alone. Document
  that reuse of a stable key with identical evidence may be undetectable.

Bind each short-lived preview to the reviewer, purpose, session, project,
configuration, current decision revision and observed inputs including
competitors. Reauthorize and reread before confirmation. Reject changed
evidence, expiry or competing writes without partial changes. Commit
membership, field decisions and audit entries in one transaction. Serialize
conflicting assignments in both stores. Retrying the same confirmation
returns the recorded result without a second write. Different requests
cannot reuse a consumed preview. Independent sources cannot guarantee a
single transaction across systems. Revalidate on subsequent reads.

Record actor, purpose, UTC time, reason, decision ID, affected references,
prior and resulting choices and evidence fingerprints. Avoid storing full
rows or raw normalized match tokens. Protect the store and backups as
sensitive. Use a compensating decision for reversal. Recheck permissions,
evidence and membership constraints. Block a reversal that would overwrite
later dependent decisions and show what must be reviewed first. Keep all
prior entries. History must identify past choices even when the referenced
records are gone.

## 7. Access and integration

Require unrestricted rows and unconditional read access to all source
keys and matching fields before exposing a unified identity. Require
a grant naming the generated object and its key, such as `Customer.id` or
`Customer.*`. An existing global wildcard alone cannot opt into the view.
For each output field also require readable access to every potential
contributor's field, regardless of the current winner. Never let a unified field bypass
a source justification requirement. Never use a protected
identifier as a matching input. Reject invalid reviewer grants offline.
Reviewers must have unconditional access to the full view and all keys,
matching fields and contributing fields. Exclude protected output fields
from a view if no reviewer can inspect them unconditionally.

Apply checks before candidate counts, provenance, query planning and MCP
discovery. Omit ineligible views and metadata. Use ordinary denied-column
behavior for SQL and record reads. Never reveal hidden differences through
counts, alternatives, winner labels, filters or errors. A reviewer's
private reasons and candidate evidence stay out of consumer responses.

Expose confirmed views through local SQL, `get`, Explorer and existing MCP
read tools. Provide field provenance in Explorer and a read-only
`reconcile_provenance` MCP tool taking view, customer ID and field. Return
only evidence authorized for that field. Keep review and mutation outside
MCP. Reuse local operator authentication and session protections. Reject
actions targeting unified objects, derived SQL over them, historical
`--at` reads and snapshots of virtual rows in this release. Preserve existing
source actions, quality checks, freshness and history behavior.

Include reconciliation dependencies in drift reports. Require manual
review for affected renames. Show changes to membership rules, preferred
sources, reviewer rights and effective output access in policy review.
Preserve definitions through Author round trips. Keep candidate records,
evidence and decisions out of assisted authoring. Projects without the
mapping retain existing behavior and require no new configuration.

## 8. Release checks

- Automate the walkthrough with both edit stores. Assert exact counts,
  zero rows before confirmation, stable IDs, field provenance, selective
  invalidation and recovery after restart. Verify input files stay unchanged.
- Exercise leading zeroes, blanks, compound tuples, duplicate keys,
  shared phones, multiple anchors, conflicting alternatives, nontransitive
  matches and reordered inputs. Force a candidate limit and a failed second
  HTTP page. Neither may publish a partial result.
- Race two reviewers for the same member. Change a source, correction,
  permission and competitor between preview and confirmation. Test lost
  replies, replay, stale reversals, rejections and last-member removal.
- Compare steward, support and denied purposes across SQL, CLI, Explorer
  and MCP. Test hidden losing contributors, justification, filters and
  inaccessible history. Verify no candidate data reaches an authoring model.
- Cover desktop and mobile keyboard review, CLI cancellation, JSON exits,
  drift dependencies, policy expansion and existing local projects without
  reconciliation. Update usage, reference and validation guides.
