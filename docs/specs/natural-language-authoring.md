# Onto v0.25.0 — Natural language ontology authoring

**Draft for review · 23 December 2026**

An operator should be able to describe a business rule, answer a question
about it and see exactly who gains access before accepting the change.
The result is an ordinary `ontology.yaml` that works without a model.

## 1. Walkthrough

Start in a disposable copy of the [listings project](../../examples/listings/ontology.yaml).
Configure a local or hosted model as described below and run the proposed command.

```sh
onto author --assist
```

Open the private Author URL and enter the operator token. Beside the graph,
choose **Describe a change**. Review the outgoing context and send this request.

> Give a new dispatch team access to listing IDs and the name of the agent
> handling each listing. They need to follow the agent link. Keep phone
> numbers private. Let them correct listing prices within a limit.

Onto should ask about the missing price limit and whether to reuse
`CorrectPrice`. Show its current limits and who can use it locally. No
proposal should be applied while these questions are open.

> Call the purpose dispatch. They can also read price. Give them their own
> SetDispatchPrice action. The new price must be positive and at most
> 500,000. Leave the existing action alone.

Expect the following additions under the existing mappings.

```yaml
purposes:
  dispatch:
    reads: [Listing.listing_id, Listing.agent_id, Listing.price, Agent.agent_id, Agent.name]
actions:
  SetDispatchPrice:
    on: Listing
    set: [price]
    rules: ["price > 0", "price <= 500000"]
    purposes: [dispatch]
```

1. Review the highlighted Listing → Agent link, both key grants needed for
   traversal, the price write and its two rules. Confirm `Agent.phone` is
   denied to dispatch, including with justification. Existing purposes,
   `CorrectPrice` and `StreetStats` must be unchanged.
2. Before accepting, say “Make that 450,000 inclusive.” Show one revised
   proposal against the same draft. Discard it and confirm the graph, YAML
   and access preview return to the opening state.
3. Repeat, approve the new access and accept the revised proposal. Use the
   visual editor to remove `Agent.name`. Ask “What can dispatch see now?”
   The answer must reflect that unsaved edit. Restore the name and download
   the reviewed YAML. The original project and running services stay intact.
4. In another disposable copy, install the download and run `onto doctor`,
   `onto compare dispatch listing-maintenance` and `onto test`. Exercise the
   link and try prices of 0, 450000 and 450001. Only 450000 should pass.
   Verify that listing maintenance still uses its original limits.

Run these checks only in the disposable copy. The two successful actions
write local edits.

```sh
onto get dispatch Listing 1
onto act dispatch SetDispatchPrice 1 '{"price":0}' "Reject zero"
onto act dispatch SetDispatchPrice 1 '{"price":450000}' "Accept the limit"
onto act dispatch SetDispatchPrice 1 '{"price":450001}' "Reject above the limit"
onto act listing-maintenance CorrectPrice 1 '{"price":450001}' "Check original limits"
```

Target under three minutes to the first reviewed proposal with a configured
model. Measure model wait time separately. Wording and grant order may vary.
Judge the resulting permissions and behavior.

## 2. Start with what the operator has

| Starting point | Proposed workflow |
|---|---|
| A description only | Run `onto author --assist --new` in an empty project. Build an in-memory draft through questions. |
| Discovered data | Run the existing `onto init` or guided setup, review and save the schema, then run `onto author --assist`. |
| An existing ontology | Run `onto author --assist` against the project, including uncommitted YAML changes. |

Honor `ONTO_DIR`. The existing-project command requires a valid supported
document. Never silently switch to a new project on a load error. Refuse
`--new` if `ontology.yaml` exists, including a dangling link. Recheck absence
at export. Start with empty objects, purposes and actions and no implied
owner. Keep incomplete ideas in the conversation. Require a complete valid
model with at least one source before the first download.

For example, “Customers place orders” is enough to start. Ask for the
sources, actual columns, stable keys and which order field references the
customer. Offer names for new concepts. Use local controls for source
bindings. Never claim a guessed column exists or that a candidate key is
unique. With a discovered schema, offer exact matches and ask the operator
to choose among plausible fields. Require explicit confirmation of any
additional physical column absent from the draft.

Keep ordinary `onto author` offline and usable without model configuration.
Leave discovery, guided rename review, Explorer and purpose-bound MCP
unchanged. Assistance is available only in the dedicated operator process.
No model access is needed to load, serve, test or edit the exported YAML.

## 3. What operators can express

Cover the existing ontology language in this release. Apply the same
restrictions as the [CLI](../reference.md#the-ontology) in each project mode.

| Request | What the operator reviews |
|---|---|
| Describe a source or change its shape | Source binding, format, HTTP settings, properties, supported types, tags and key. Warn about record identity, existing edits and snapshots. |
| Connect objects | Named link, referencing property, target key, incoming and outgoing traversal and any missing grants. |
| Define a calculation | Derived SQL, output properties, key, tags and grants. Explain that derived output has its own access rules and can disclose information from underlying rows. |
| Grant or revoke access | Named purposes, explicit reads, wildcards, identifier justification and effective access after every overlapping grant. |
| Allow a correction | Action name, target, writable fields, allowed purposes and exact SQL rules over the proposed record. Show boundary examples and any removed constraint. |
| Monitor updates | Timestamp property, maximum data age, check cadence and who can see status. Explain that a scheduler must run separately. |
| Describe shared access or approvals | Private tenant keys, subject filters, assignments, approval conditions, reviewer purpose, expiry and supported execution settings. Resolve private values locally. |

Allow additions, revisions and explicit removals. Show every dependent
change for a rename or removal. Never cascade silently, migrate data or
rewrite unrelated rules. Preserve settings the request leaves alone. Treat
new grants, wildcard inheritance, identifier tag removal, weaker rules,
changed SQL and broader action access as review items even when a purpose
name stays the same.

Shared authoring is an explicit extension of the current local editor.
Require the operator to choose shared mode locally for a new shared draft.
Preserve the opening mode for existing projects. Keep identity endpoints,
assignment values, private column bindings and execution choices in local
controls. The model may request a binding by role. Only the operator can
supply or select its value. Never contact an identity service, dispatch
an action or authorize a pending request. Enforce [shared security](security.md)
and [approval rules](approvals.md) on the complete document.

If asked to “show warehouse staff only undelivered orders,” explain that
local purposes cannot filter rows and shared subject filters cannot express
that predicate. Offer a separately reviewed derived object where appropriate.
Never grant all orders as a fallback. Likewise, “hide phone” means denial,
not an identifier grant that still permits justified reads. Surface conflicting
wildcards before proposing how to replace them.

## 4. Conversation and proposals

Use a keyboard-accessible panel alongside the [visual editor](visual-ontology-authoring.md).
On narrow screens let the operator switch between conversation, graph,
YAML and access changes without losing input or focus. Provide a text list
equivalent to graph highlights. Distinguish questions, proposed changes,
accepted edits and validation errors in text.

Use the current tab's draft as the source of truth. For questions about
effective permissions, display the local policy result. Never present a
model's prediction as a checked decision. Ask focused questions when a
request has multiple interpretations, lacks a binding or conflicts with
existing protections. Group related missing details in one turn. Allow
**Cancel**, **Revise**, **Discard proposal** and **Accept into draft**.

The provider returns one bounded JSON object. For a question or
explanation require only `kind` (`question` or `explanation`) and a plain
`text` string. For a proposal require only `kind` and a nonempty `changes`
array. For example, after the operator requests a
two-hour freshness limit and a fifteen-minute check interval on an existing
inventory feed, the model could return the following proposal.

```json
{
  "kind": "proposal",
  "changes": [
    {
      "op": "add",
      "path": "/objects/inventory/freshness",
      "value": {"field": "updated_at", "max_age": "2h", "check_every": "15m"}
    }
  ]
}
```

Use JSON Pointer paths into the presented ontology and only `add`, `replace`
and `remove`. Require an existing parent, an absent member for addition and
an existing member for replacement or removal. Replace a list as a unit.
Reject root replacement, overlapping paths, duplicate keys, unknown
operations, hidden values and changes to internal state. Check nested
values too. A parent replacement must never bypass a protected child.
Resolve approved local bindings server-side. Apply the entire set to a
copy or reject it. No free-form YAML imports, tool calls or command execution
from model responses.

Bind each request to the tab, current draft revision and pending proposal.
A follow-up can refine the pending candidate. Show the cumulative difference
from the accepted draft. A manual edit, discard, disconnect or newer request
invalidates earlier responses and approvals. Preserve manual changes and
let the operator resubmit. No automatic rebase or acceptance. Allow one
request in flight per tab and make cancellation effective even if the
provider responds later.

## 5. Review and export

1. Reconstruct the complete candidate locally. Reject invalid or lossy
   round trips, including dropped settings, duplicate definitions and
   invalid numeric fields. Use the Rust loader, Cedar policies and existing
   project-mode checks. Keep the last valid draft on every failure.
2. Show the graph and YAML diff for this proposal, plus cumulative access
   changes from the opening document. Reuse the [policy review](policy-safety.md)
   and [freshness](source-freshness.md) logic. Show denied, justified and
   ordinary access, links, actions, monitoring visibility and shared scope
   changes. Flag any effect the comparison cannot establish.
3. Require explicit acknowledgment of access expansions, changes to identity
   or execution, removals and changed SQL or rules. Bind review to the exact
   candidate. The server must reject forged acceptance or export requests
   that bypass these checks. Keep existing offline Author restrictions intact.
4. Accept only into the in-memory draft. Offer undo of the last accepted
   proposal without losing earlier work. Revalidate subsequent visual edits.
   A proposal awaiting review must never appear in a download.
5. Revalidate on download and check the opening file has not changed.
   Preserve original bytes on an untouched document. Explain normalization
   and possible comment loss for edited YAML. Download only `ontology.yaml`.
   Never write the project, commit, deploy or reload a service.

Label a passing preview **Configuration valid**. Source availability,
physical columns, key uniqueness, SQL results, rule behavior and live
credentials remain unverified. Show the applicable CLI checks separately.
Never run generated SQL or make a connected check in Author.

## 6. Model connection and privacy

Use one OpenAI-compatible chat completions interface for local and hosted
providers. Configure the operator process outside the project. For example,
a local server might use the following settings.

```sh
export ONTO_AUTHOR_BASE_URL=http://127.0.0.1:8080/v1
export ONTO_AUTHOR_MODEL=local-model
onto author --assist
```

Append `/chat/completions` once. Support an optional `ONTO_AUTHOR_API_KEY`
as a server-side bearer credential. Require an explicit model and base URL.
Allow HTTPS and literal loopback HTTP only. Reject userinfo, query strings,
fragments and redirects. Never let a project, browser or model choose the
endpoint, override headers or trigger provider discovery. Invalid setup
exits 2 before listening. Never fall back to another provider.

Preserve Author's loopback, temporary operator token, Host, Origin and
no-store protections. Send requests from Rust. Display the destination
and model before sending. Opening a draft, typing, accepting or exporting
must make zero model requests. One explicit **Send** permits one bounded
request. Show the exact outgoing messages for inspection, including prior
turns and selected context. Let the operator remove context or cancel.
Warn that typed text and schema names may be sensitive and that hosted
providers may retain them.

Build context from an allowlist of schema names, types, tags, links,
purpose grants, action shapes and freshness settings. Use opaque references
for source locations and private bindings. Keep SQL and rule text local
unless the operator explicitly includes selected expressions. Do not attach
raw YAML, comments, records, sample values, edit history, credentials,
environment contents, private identities or raw diagnostics. A model must
never be able to request additional context on its own.

Treat every schema label, pasted instruction and response as untrusted
text. Render without executable markup, external links or remote images.
Keep conversation state in tab memory only. **Clear conversation** removes
turns and pending proposals while retaining accepted edits. Disconnect
clears all state. Exclude payloads, secrets and provider bodies from logs,
browser storage, telemetry, snapshots and exports.

Bound request and response bytes, history and validation work with existing
Author limits. Show when context exceeds the budget and let the operator
narrow it. Never silently truncate permissions. Enforce a deadline and
cancel on disconnect. For authentication errors, throttling, timeouts,
malformed output or invalid changes, show a safe reason, preserve the draft
and offer explicit retry. No automatic repair calls, retries or background
requests. Visual editing and download remain available during outages.

## 7. Release gates

1. Exercise the walkthrough with a scripted provider in CI. Compare the
   exported model semantically, run the access and price checks and verify
   that rejection, revision and undo preserve unrelated configuration.
2. Start from an empty directory and from a discovered schema. Cover
   ambiguous keys, missing references, guessed columns, duplicate names,
   an unsupported row restriction and a wildcard that defeats a revocation.
   Verify the editor never opens a source.
3. Round-trip the supported local and shared vocabulary, including typed
   REST settings, derived SQL, approval expiry, subject filters, identifiers
   and freshness. Reject shared-only settings in local mode and vice versa.
   Cover numeric scalars and changes hidden inside parent replacements.
4. Capture the provider's requests with synthetic secrets and hostile
   schema labels. Verify context selection, credential isolation, no implicit
   network calls, redirect refusal, bounded failures and safe rendering.
   Test forged requests, stale replies, two independent tabs, concurrent file
   changes and a file appearing during a new draft.
5. Run keyboard and browser tests at desktop width and 390 CSS pixels.
   Check focus, text alternatives, manual edits between turns, cancellation,
   disconnect, failed validation and recovery without losing the draft.
6. Run the existing Author, discovery, drift, policy, freshness, shared and
   snapshot suites. Verify ordinary Author works offline with invalid provider
   settings. Before release, repeat the walkthrough with one local and one
   hosted model using synthetic data. Record elapsed time, turns and any
   incorrect grants. CI requires no model, API key or live account.
