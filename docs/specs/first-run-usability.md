# Onto v0.28.0 — First-run usability

**Draft for review · 23 December 2026**

A new operator can open their own CSV in Explorer, find a record and verify
that a private field is denied in under two minutes. They need no agent,
database server or hand-written YAML. Existing scripts keep working.

## 1. Walkthrough

Start with Onto installed, a terminal in an empty project directory and
`ONTO_DIR` and `DATABASE_URL` unset. Prepare this synthetic file before timing.

```sh
mkdir data
printf 'id,name,phone\n001,Ana,5550101\n002,Ion,5550102\n' > data/Customer.csv
```

Start the clock at the first command.

```sh
onto init --help
onto init --guided ./data
```

1. Select Customer. Confirm that `id` is permanent. Both names happen to
   be unique today. A name can change.
2. Select only `id` and `name`. Review the proposed local reads, denied
   `phone`, empty actions and destination files. Save and see policy tests pass.
3. Launch Explorer and connect using the printed private token file.
   Search for Ana, open **001** and return to the filtered list.
4. In another terminal in the project directory, run
   `onto explain local Customer.phone`. Stop the clock when it reports denial.
   Neither phone number should have appeared during setup or browsing.

Stop the server. Run `onto test` and `onto serve --local local` to reopen
the project. The key still has its leading zeroes. The old token fails.

## 2. Guided local files

Extend [guided setup](guided-onboarding.md) with one invocation,
`onto init --guided <directory>`. Keep `onto init <directory> [Object=key ...]`
non-interactive, including its existing key selection and skip behavior.

- List eligible immediate entries in stable filename order before reading
  rows. Use existing file discovery for CSV, newline-delimited JSON,
  supported compression, Parquet and part directories. Keep existing naming
  and exclusion rules. Escape terminal controls in labels and errors.
- Require a terminal on input and output. Reject extra arguments before
  scanning. Offer the scripted syntax when redirected. Let the operator
  select one or more entries by number. Read only selected datasets.
  A duplicate object name or unreadable selection blocks saving. Identify
  the affected entries and offer reselection without printing cell values.
- Reuse the full discovery scan for row counts, types and unique nonblank
  text or integer keys. Separate finding candidates from choosing one.
  Require explicit confirmation even for a single candidate. Explain why
  a permanent key must survive edits and never be reused. With no usable
  key, offer to deselect the dataset or add a stable key and retry.
  Do not synthesize IDs. Temporary spreadsheet preview stays unchanged.
- Follow the existing guide's field selection, plan review, save and launch
  contract. Start with no grants. Never implicitly grant keys or links.
  Preserve identifier warnings, tags and justification checks. Explain
  how a hidden key limits navigation. Allow saving with zero grants.
- Show the project destination, source references and exact policy before
  confirmation. Generate the same YAML and per-field tests as other guided
  projects. Never modify source files. Cancellation, EOF or refusal before
  save leaves the directory unchanged. Refuse existing outputs and symlinks.
  Preserve existing ignore rules. On policy test failure retain the saved
  project for inspection and skip launch.
- End with the next usable command. For a saved project show how to reopen
  it. For zero grants point to `onto author` and `onto test`. Keep local
  launch opt-in and retain the current loopback and token handling.

## 3. CLI help and recovery

Today `onto init --help` attempts to open a directory. Handle help before
command dispatch, project loading, authentication or source access.

| Input | Expected behavior |
|---|---|
| `onto`, `onto -h`, `onto --help` | Print a short starting path and all top-level commands grouped by task with one-line descriptions. |
| `onto <command> -h` or `onto <command> --help` | Show only that command's purpose, supported forms, relevant defaults or side effects and a concrete example. |
| Unknown command | Report the error on stderr and point to `onto --help`. |
| Invalid guided invocation | Give the relevant syntax and one corrective step on stderr. |

Help prints to stdout and exits zero, including outside a project. Match
only the exact help forms. A later positional value such as a record key
of `--help` remains data. Keep existing failure statuses, JSON output and
scripted success output. Never echo supplied credentials, URLs or payloads
in usage errors. Use one command inventory for both levels of help.

Put `demo`, guided files and scripted discovery near the top of init or
global help as appropriate. Distinguish temporary preview, saving a project
and starting a server. Include both history forms and explain the difference
between reviewing upstream corrections and matching identities across sources.

## 4. Explorer recovery

Polish the existing Records view. Keep the current search, sort, pagination,
permissions and query limits. Make each state explain what the user can do.

| Situation | Recovery |
|---|---|
| No visible fields | Explain that the current purpose has no readable fields. Point to grant review and policy tests without listing hidden objects. |
| First unfiltered page is empty | Say there are no records to display for this object. Offer a reload of the same read. |
| Search or filter has no matches on page one | Show **Clear filters** beside the message. Clear search and filter together, retain sort and return to page one. |
| Later page is empty after a source change | Offer **First page** with the same criteria. Avoid claiming that the whole dataset is empty. |
| Key is hidden or protected | Keep the table usable and explain why individual records cannot open. Never reveal key values or suggest bypassing policy. |
| Read failed | Clear stale results, show a safe error and offer retry for a repeatable read. Never retry an edit or replay a justification automatically. |

Opening a record and using **Back** restores object, search, filter, sort,
page and keyboard focus. If the row has disappeared, focus the results
heading. Discard obsolete responses after navigation. Keep navigation
state in the current connection only. Disconnect clears it. Preserve
existing token lifetime and storage rules.

Use existing controls and status announcements. Recovery must work by
keyboard at desktop and phone widths. Keep wide tables scrollable within
their container. Do not add a dashboard, global search, saved views, new
MCP tools or server endpoints.

## 5. Release gates

- Extend terminal tests with the walkthrough, multi-file selection, an
  unselected malformed file, duplicate names, missing and ambiguous keys,
  zero grants, cancellation, redirected input and output collisions.
  Exercise CSV, JSON, Parquet and a part directory. Assert unchanged source
  bytes and the exact allowed and denied fields after reopening.
- Exercise both help flags for every command from an empty directory with
  unusable connection settings. Assert success, no prompts, no files and
  no connection attempts. Check unknown commands, positional `--help`,
  both history forms and existing scripted discovery.
- Extend browser tests at 1200 and 390 CSS pixels. Use more than two pages,
  a hidden field with a unique sentinel, a disappearing row and a failed
  read. Verify search cannot find the sentinel, Back restores focus and
  criteria, and each recovery control works without a mouse.
- Run the existing guided spreadsheet, database, local Explorer and policy
  suites. Keep the standalone demo working from any directory.
- Put the guided local path first in the README and usage guide. Keep the
  scripted alternative alongside it. Update the CLI reference and Explorer
  guide. Have a first-time operator follow only the published steps.
  Record elapsed time, platform and any help needed. An automated run
  alone cannot establish the two-minute target.

Compatibility guarantees, native client revalidation and performance
baselines belong to the next milestone. No new connector, policy syntax,
storage format or migration is required here.
