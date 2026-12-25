# Spec: upstream sync

## Requirements

### Requirement: Rebase, not merge

The fork branch SHALL be rebased onto `upstream/master` (VlcekM) and
force-pushed. The script SHALL refuse a dirty tree and abort on
conflict, leaving the tree untouched.

- Scenario: conflict in a touched file
  - WHEN `scripts/sync-upstream.ps1` rebases
  - THEN it aborts and reports; no push happens.

### Requirement: Automation

The sync SHALL run weekly and on demand via
`.github/workflows/upstream-sync.yml`, using the `SYNC_TOKEN` secret
(PAT with write access to the fork).

### Requirement: Re-verify after sync

After every rebase the system SHALL re-run `cargo test` (with
`RUSTFLAGS=-C target-cpu=x86-64-v3` on x86-64) and
`dotnet build src/Meitou.Game/Meitou.Game.csproj` before publishing.

- Scenario: rebase succeeds
  - WHEN the sync finishes
  - THEN both checks pass with 0 warnings/errors.
