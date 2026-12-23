# Upgrade from v0.29.0 to v1.0.0

Keep the v0.29.0 executable and a protected backup until you have verified
the upgrade. No project edits or manual database conversions are required.
For older projects, first rehearse a separate upgrade to v0.29.0 on a copy.
Snapshot readability alone does not establish a supported direct upgrade.

Check the [release status](release-1.0.0.md) before deploying. Rehearse
with synthetic data or an isolated copy, with provider traffic blocked.
Preserve project paths, source bindings, policy bytes and database roles.
Never run old and new writers together.

## Local project

1. Stop scheduled jobs, upstream writers and MCP clients. Stop each
   foreground server with Ctrl-C and wait for exit. From the project root
   run `onto test`, `onto snapshot list` and `onto events`. Save the last
   processed cursor and a known historical read privately. Resolve any
   unexpected failures before continuing.
2. Set `BACKUP` to a new absolute path outside the project. With writers
   stopped, copy the entire directory, including SQLite sidecars. Back up
   any external sources separately. For PostgreSQL, set `DATABASE_URL` to
   the edits database. Use a protected credential file for passwords.

   ```sh
   set -e
   umask 077
   mkdir "${BACKUP:?}"
   cp -Rp . "$BACKUP/project"
   if [ -n "${DATABASE_URL:-}" ]; then
     pg_dump -Fc -f "$BACKUP/edits.dump" "$DATABASE_URL"
     pg_restore -l "$BACKUP/edits.dump" >/dev/null
   fi
   ```

3. Rehearse the restore below before replacing the binary. After publication
   run `brew update && brew upgrade onto` and verify `brew list --versions onto`
   and `command -v onto`. For a pinned archive, verify its SHA-256 against
   the [release](https://github.com/datashaman/onto/releases) and extract
   into an empty directory. Set `NEW` to the verified executable's absolute
   path.
4. With the same source bindings, run the checks below. Substitute a known
   permitted record and snapshot. Skip historical or cursor checks only
   when the original project had none.

   ```sh
   "$NEW" doctor
   "$NEW" test
   "$NEW" snapshot list
   "$NEW" get "$PURPOSE" "$OBJECT" "$KEY" --at "$VERSION"
   "$NEW" history "$OBJECT" "$KEY"
   "$NEW" events --after "$CURSOR"
   ```

   Compare values, denied fields, decision IDs and the unprocessed event
   sequence with the saved baseline. Restart with the new binary and
   reconnect clients only after these match.

**Restore** with writers stopped. Preserve the upgraded directory separately.
Copy `"$BACKUP/project"` to the now vacant original path with `cp -Rp`.
Restore external sources to the same point. For PostgreSQL, create an empty
recovery database with matching roles, run
`pg_restore --exit-on-error -d "$RECOVERY_URL" "$BACKUP/edits.dump"`
and set `DATABASE_URL` to that database. Repeat step 4 with the saved
v0.29.0 binary. Account for every later write before reopening access.

## Shared service

1. Drain requests and disable new submissions and provider dispatch. Save
   the scoped approval lists, unsettled IDs, receipts and audit results.
   Run `docker compose stop proxy onto`. Follow the
   [deployment backup and restore commands](../deploy/README.md#reload-backup-and-upgrade)
   to save the policy, roles and **both** databases at the same stopped
   point. Restore both dumps into an isolated recovery stack. Verify the
   restored copies with v0.29.0 before starting v1.0.0 on a separate restore.
2. From the reviewed v1 checkout keep the same Compose project name,
   volumes, secrets and policy. Run `docker compose build onto`, then
   `docker compose up --wait --force-recreate --no-deps onto`. Keep the
   proxy stopped. Run
   `docker compose exec onto curl -fsS http://127.0.0.1:8080/readyz`.
   Check tenant-specific values for overlapping
   keys, pending and unsettled IDs, receipts and scoped audit. Require no
   new provider attempts. Run `docker compose up --wait --force-recreate --no-deps proxy`
   and reconnect clients with fresh sessions after verification.
3. On failure stop both services again. Preserve the upgraded stores.
   Restore the saved policy and both dumps into fresh databases with the
   original roles. Bind the v0.29.0 deployment to those copies and repeat
   the checks before admitting traffic. Reconcile later writes and
   [uncertain provider outcomes](specs/execution.md#operator-recovery)
   against the preserved ledger. Never resubmit a refund to test recovery.
