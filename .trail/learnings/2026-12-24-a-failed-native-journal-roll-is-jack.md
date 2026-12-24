---
title: A failed native journal roll is finished at Stop
author: Jack
date: 2026-12-24
branch: fix/native-journal-roll-repair
touches:
  - docs/windows-native-package-epochs.md
  - docs/windows-rust-thermal-history.md
  - rust/crates/openblade-domain/src/thermal_history.rs
  - tests/OpenBlade.Deployment.Tests/NativeHandbackTests.cs
  - tools/openblade-windows-host/src/windows/scm/installed/owner_retirement.rs
  - tools/openblade-windows-host/src/windows/scm/installed/readiness.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_history_cost_tests.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_history_store.rs
  - tools/openblade-windows-host/src/windows/scm/installed/thermal_history_store_tests.rs
---

## Decided
- A roll that fails in a request is finished at the Stop of the same process (`Store::finish_roll`, called first in `retire_active`), in the time the last records share. Nothing starts after that time; a file another program holds is tried again until then. If it fails, the run stays open and the error names the cause.
- Only a Stop after a failed roll authenticates the whole history again.

## Tried and ruled out
- "The process finishes the roll at its next read": `Storage` quarantines itself when a reserve fails, so no later request reads the journal, and the next start was recovery-only. A test on `Store` alone does not show this; go through `Storage::record`.

## Watch out
- Sealed files stay held by the one handle that created them, and the kept head relies on it. Do not close and reopen them after the readback.
- `held_file::is_held` does not see a held owner record behind `verify_journal_custody`, which hides the cause; ask `owner_held`.
