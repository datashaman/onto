# Onto v0.16.0 — Visual ontology authoring

**Draft for review · 22 December 2026**

An operator should be able to add a dataset, connect it to an existing object and see who gains access before touching the running project. The result is an ordinary `ontology.yaml` that a colleague can review in Git.

## 1. Walkthrough

Start in a disposable copy of the [listings example](../../examples/listings/ontology.yaml). Add a small file and start the proposed local editor.

```sh
printf 'visit_id,listing_id,contact\nV1,1,visitor@example.test\n' > data/visits.csv
onto author
```

1. Open the printed loopback address and authenticate with the temporary operator token. Enter **Visit** and select **Add object**. Enter `data/visits.csv` and check the inferred CSV format. Add `visit_id`, `listing_id` and `contact` using the source column names. Select `visit_id` as the key.
2. Tag `contact` as an identifier. The access preview shows that `owner` already inherits all three fields through `*`. Reading the contact requires justification. Neither other purpose can read Visit yet.
3. Enter `listing` and select **Add relationship** on Visit. Choose `listing_id` and select Listing. Follow the arrow to Listing and see the same relationship under **Incoming**.
4. Grant `listing-maintenance` only `Visit.visit_id` and `Visit.listing_id`. Verify that this purpose can follow the link in both directions and cannot read the contact. Leave `agent-outreach` unchanged.
5. Review the YAML and access changes. Download `ontology.yaml`. The original file and any running explorer still show the old model.

Place the downloaded file in the disposable project after saving the original outside it. Run the existing checks from the project directory.

```sh
onto doctor
onto compare listing-maintenance owner
onto doctor --connect
onto serve --local listing-maintenance
```

Open Listing 1 and follow the incoming link to Visit V1. Confirm that the contact is absent. Review the Git diff before committing. For a new project, start with `onto init` or `onto init <directory>` to discover local columns and candidate keys.

## 2. Open a private draft

`onto author` reads the selected project's existing `ontology.yaml` once, honoring `ONTO_DIR`. Require a valid local ontology. Reject shared projects, missing files and unsupported documents before listening. Give a safe diagnostic and exit 2. Never start a partially loaded editor.

Reuse the local server's loopback binding, temporary token file permissions, shutdown cleanup, Host and Origin checks, request limits and bundled assets. Issue a fresh operator token for each process. Explain in the terminal that this token exposes the full configuration, including source locations, SQL and rules. Require it for every configuration request. Keep it in tab memory only. Serve private responses with `Cache-Control: no-store`.

Keep authoring separate from `onto serve`. No purpose token, OAuth session or MCP tool can open a draft. The author process exposes no record, query, action or MCP endpoint. Never open a source, resolve credentials, execute SQL, initialize storage or send telemetry. Treat browser input as untrusted, including paths and rendered labels. Accept no server file paths for opening or saving projects.

Each tab edits an independent in-memory draft. Mark unsaved changes, warn before leaving a dirty page and confirm **Discard changes**. Discard restores the opening document. Disconnect clears the token, draft and previews. Keep configuration and tokens out of URLs, logs, browser storage and external requests.

## 3. Edit the model

Reuse the [explorer graph and keyboard lists](ontology-exploration.md#4-navigate-the-graph-and-return). Selecting an object opens its form. Selecting an edge opens its relationship. Provide the same operations without dragging, including on narrow screens. Keep focus on the edited item when the graph redraws.

- **Objects and properties.** Create a source-backed object or edit its source, format, key and declared properties. Choose an existing source reference or enter a supported file, folder, S3 or PostgreSQL alias reference using current syntax. Map a column by declaring its exact name. Offer no aliases, inferred types or sample values. Edit tags without dropping unrelated tags.
- **Relationships.** Choose a named link, a declared source property and a target object. Display the target key automatically. Store one `links` entry with `via` and `to`. Support self-links and multiple named links between the same objects. Editing or removing an edge updates both lists. Never generate an inverse declaration.
- **Purposes.** Create a purpose with empty reads. Edit explicit field, object wildcard and global wildcard grants. Show which grants cover each field. If a wildcard still grants access, explain which grant must change. Never silently expand a wildcard into today's field list.
- **Existing configuration.** Preserve derived objects, SQL, actions, rules and other settings outside these controls. Show read-only dependencies where known. Keep existing object, property and purpose names fixed. Allow removing draft additions. Never cascade a deletion or rewrite SQL.

Flag changes to a source or key prominently. Existing edits and snapshots may refer to the previous record identity. Export performs no migration. Leave connector discovery, action and SQL authoring, shared policies, collaborative editing and deployment outside this release.

## 4. Validate and review access

After edits, validate the complete candidate through the same Rust loader and Cedar policy construction used by the CLI. Keep incomplete input editable. Associate errors with the affected control when possible and provide a focusable summary. Catch missing keys, invalid formats, dangling links, field collisions, unknown grants and broken action references. Reject duplicate keys and unknown fields before conversion can discard them.

For a valid draft, compare the opening and proposed model with the existing [policy diff](policy-safety.md) and [purpose comparison](ontology-exploration.md#5-compare-two-purposes-as-the-operator) logic. Show added and removed access by purpose, including wildcard effects, identifier protection, link visibility, forward and incoming traversal and action grants. Distinguish ordinary access, justification and denial in text. Highlight newly exposed fields and removal of identifier protection. Do not infer safety from an unchanged grant when the underlying source changes.

Label success **Configuration valid**. Show that source availability, column existence, key uniqueness, join coverage and SQL execution remain unchecked. Point to `onto doctor --connect` and project tests for connected checks. Never run them from the editor.

Invalidate the preview and disable download immediately after any edit. Apply only responses for the current draft. On failure retain the edits and offer retry. Never display a previous success as approval of a newer draft.

## 5. Export for Git review

Show the exact proposed YAML alongside a text diff against the opening file. Use stable ordering and deterministic output. Preserve the original bytes for an unchanged draft. For changed documents preserve all untouched configuration semantically, including string types, SQL whitespace and list order. If formatting or comments will be lost, warn before download and show the loss in the diff. Reject unsupported YAML constructs that cannot be faithfully interpreted.

Reparse the exact download bytes and verify that they represent the validated draft. Block export on any mismatch. If the project file has changed or disappeared since opening, block export and explain how to reopen and reconcile. Keep the draft visible. Never overwrite a project file, commit to Git, reload a service or apply a policy. The downloaded file contains the full operator configuration and should be handled like the original.

## Release gates

1. Complete the Visit walkthrough by keyboard on desktop and at 390 CSS pixels. Check visible focus, accessible errors, loading announcements, readable direction labels and no page-wide overflow. Prove the exported model works in a fresh explorer.
2. Run with sources offline and unusable database credentials. Verify zero source connections, external requests, edit stores, audit events and project writes. Reject cross-origin requests, wrong Host, missing or reused tokens from another process, forged requests and shared projects.
3. Exercise cycles, parallel links, invalid keys, duplicate names, conflicting grants and a key change that would invalidate an action. Verify invalid drafts remain editable. Delay a valid response across an invalid edit, discard and disconnect. No stale response enables export.
4. Compare the walkthrough's access preview with CLI decisions and actual traversal. Add and remove an identifier tag under a wildcard. Check for unexpected new grants on unrelated purposes.
5. Round-trip the starter, playground and listings example. Check byte-identical no-op export, deterministic repeated downloads, comments, quoted scalars, multiline SQL and preserved actions. Test concurrent file changes, missing files and independent tabs. Confirm the existing explorer and MCP clients gain no authoring capability.
