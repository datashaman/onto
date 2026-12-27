# Upgrade Onto

Read the [release notes](https://github.com/datashaman/onto/releases) between your installed version and the target. Check the [v1 compatibility guarantees](reference.md#compatibility-for-v1). For installations crossing the original v1 boundary, start with the [v0.29 to v1.0 migration](migration.md).

1. Record `onto --version`, the deployed image tags and the project revision. Keep the old executable or images and verify the new archive against its published checksum.
2. Rehearse on a private restore. Follow the [service backup procedure](../deploy/README.md#reload-backup-and-upgrade) for shared deployments. Include local project files, hidden state and any external edit database. For hosted Explorer preserve project storage, access assignments and the connection encryption key. Protect the key separately.
3. Pause scheduled builds and writers, drain active work and take a final consistent backup. Record pending approval and operation IDs privately.
4. Upgrade the binary and any matching service and worker images. Check the version, run `onto doctor` in the project and verify a known query. On a shared host check workspace access, pending IDs and a denied action with a test identity before resuming jobs.
5. If checks fail, keep writes paused. Restore the previous binaries, configuration and matching data backup together. Verify the same records and pending operations before reopening access. Investigate external side effects before retrying any action.

For release maintainers, the [validation checklist](validation.md#release-hardening) covers automated upgrades with disposable fixtures.
