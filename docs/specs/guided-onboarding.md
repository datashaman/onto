# Onto v0.21.0 — Guided source onboarding

**Draft for review · 22 December 2026**

An operator with a Google login should be able to paste a spreadsheet link,
choose the fields to share and browse 39 rows in Explorer within one minute.
They should never have to promise that a priority or title will stay unique
just to see the data.

## 1. Walkthrough

Start in an empty directory after [Google sign-in](google-auth.md#1-walkthrough).
Use a private test workbook with 39 stories on the first tab and an unrelated
second tab. Quote the link so the shell preserves its parameters.

```sh
onto init 'https://docs.google.com/spreadsheets/d/<document-id>/edit?gid=0#gid=0'
```

```text
Sheet1 · 39 rows
User Story → User_Story
Work Artifacts → Work_Artifacts
Notes and Progress skipped (empty)

Unique and nonblank today
  1  Priority
  2  User_Story
  3  Work_Artifacts
  4  Preview without a key (default)

Choice [4] 4
Fields to show (none selected)
  1  Priority
  2  User_Story
  3  Work_Artifacts
Choose numbers 1,2
Preview Sheet1.Priority and Sheet1.User_Story for this session only.
Open local Explorer? [y/N] y
```

Connect with the existing local token flow. Search across pages, sort by
priority and reach the last nine stories on page four. Stop with Ctrl-C.
The worksheet and project directory are unchanged.

Now add a permanent text column called `Story Code` in a disposable copy.
Run the same command with the copy's link, confirm `Story_Code` as permanent,
grant it and `User_Story`, review the plan and save. Open Explorer, select
a record, then reorder the source and reopen the same record by code.
The grant excludes priority. A fresh shell can reopen the saved project
using the alias instructions below.

## 2. Invocation and source selection

| Invocation | Behavior |
|---|---|
| `onto init '<Google Sheets link>'` | Start the guide in a terminal. |
| `onto init --guided sheets://sales` or `onto init --guided ./operations.xlsx` | Choose one or more visible worksheets. |
| `onto init --guided sqlite://./shop.db` or `onto init --guided postgres://crm --schema sales` | Choose tables from the existing connector's eligible list. Support MySQL and MariaDB with the same schema syntax. |
| Existing file, alias, database, playground and REST commands | Keep existing commands non-interactive and preserve flags, output files and exit status. |

Require terminal input and output for the guide. Fail before network access
otherwise, with the equivalent scripted syntax. Never infer consent from EOF.
Keep explicit REST invocations with `--alias` on the REST path. Recognize
Sheets links before generic HTTPS discovery for bare links. Reject unsupported
guide options, including positional key overrides, before connecting.

Parse the link locally. Accept HTTPS on exactly `docs.google.com`, no
userinfo or nonstandard port, path `/spreadsheets/d/<id>` optionally ending
in `/edit`. Validate the ID with the Sheets connector. Accept a decimal
`gid` in query or fragment, including zero. Accept matching values across
both, reject duplicates within either, conflicts, invalid IDs and overflows.
Ignore unrelated parameters. Never fetch the pasted URL, follow redirects
from it, forward its parameters or echo it in diagnostics. Warn in usage
docs that the original command can remain in shell history.

Resolve the numeric ID against metadata before reading cells. A missing,
hidden or unsupported target fails without falling back to another tab.
Without a target, list eligible names first. Require an explicit selection
before loading data. Fetch only selected grids or tables, retain existing
size limits and warn that hidden rows and columns are included. Explain
any excluded items. Never silently drop a selected object.

Use `sheets` as the default alias for a pasted link. If its document binding
conflicts, require a fresh alias. Disclose any token override before use.
Honor [existing credential precedence](google-auth.md) and offer the login
command on missing credentials. Keep the document ID in process for the
guide and its local server. Save only `sheets://<alias>/<tab-id>` in YAML.
For restart, show the export template with a placeholder and explain where
to copy the ID. Never write a client file, token, link or document ID into
the project. Existing aliases keep their current bindings.

## 3. Keys and field grants

Reuse discovery, header normalization, type checks and identifier warnings.
Show names, types, available counts and skipped-column reasons without
printing cell values. Escape terminal control characters in source labels.
Use existing database primary-key rules and retain links only between
selected objects. Do not scan entire databases to find alternative keys.

For spreadsheets, separate column inspection from key selection. Show
verified text and integer candidates, including when there is only one.
Explain that a permanent key must survive edits and reordering and must
never be reused. Require explicit confirmation for each saved key.
No candidates still permits preview if there are readable columns.
A selection of multiple worksheets either previews them all or saves them
all with confirmed keys. Offer to revise the selection before continuing.

Start with no reads. Let the operator select fields per object by number,
review possible identifiers and revise the exact list. Keep identifier
tags and existing justification requirements. Exclude protected fields from
preview. Never auto-grant a key, foreign key or related field. Explain when
a hidden key disables navigation. Require at least one displayable field
per previewed object. A saved project may deliberately deny every read.

## 4. Preview without identity

Use Explorer's Records table with the existing local authentication, origin
checks and resource limits. Serve only the selected columns from the bounded
in-memory discovery result. Discard unselected values before serving.
Preserve duplicate rows. Label this view **Temporary preview** and explain
that rerunning discovery picks up source changes.

Expose only the authenticated listing and field metadata needed by that view.
Enforce the projection before filtering, sorting, counting or serializing.
Reject requests for other operations on the server, including raw SQL,
MCP, by-key lookup, relationships, actions, history and snapshots. No
synthetic key, row number, hash or new keyless ontology format. Do not load
an existing project's grants or edits. On exit discard the data and remove
the temporary token. To save later, rerun with a permanent key.

## 5. Save and launch

Show source references, selected objects, keys, links, exact `local` reads,
denied fields and files to create. Generate no actions. Require an explicit
save. Validate the proposed ontology and generate `onto.tests.yaml` cases
for every allowed and denied field using existing policy semantics.
Refuse existing output files, including symlinks. Use exclusive creation,
clean up only files created by this attempt on failure and preserve existing
ignore rules. Cancellation before confirmation writes nothing.

Run `onto test` before offering to launch. On a failed check, show the
failure and leave the saved files for review. Never launch on failure.
With consent, run the equivalent of `onto serve --local local` in the
foreground and open the printed Explorer URL. Both modes bind to loopback,
use a fresh private token file and keep tokens out of URLs and browser
arguments. If the browser cannot open, print manual connection steps.
Declining launch leaves a saved project usable from the CLI.

## 6. Release gates

- Time the walkthrough from Enter to the first authenticated page with a
  signed-in viewer. Record elapsed time and verify all 39 rows are reachable.
  Use synthetic fixtures in CI and a disposable private sheet manually.
- Test matching and conflicting GIDs, lookalike hosts, missing login,
  conflicting aliases and hidden tabs. Assert that unselected grids are
  never fetched and rejected links never receive credentials.
- Exercise blank and duplicate keys, normalized collisions, zero candidates,
  reordered rows, a hidden key and multiple tabs. Confirm preview retains
  duplicates and never creates project files or an edit store.
- Probe preview routes directly with missing and valid tokens. Check that
  denied columns cannot affect search or sort, and that the browser receives
  no denied values. Verify teardown and browser-launch fallback.
- Test cancellation, EOF, invalid choices, output collisions, failed writes,
  denied reads, policy test failure and reopening from a fresh shell.
  Verify table selection and omitted link targets on all relational adapters.
- Run existing scripted init, REST, spreadsheet, policy, MCP and Explorer
  suites. Update CLI help, usage and agent setup with both paths.

Keep file-directory and REST wizards, source writes, automatic relationship
inference and background synchronization out of this release.
