---
title: "Laptop page charge limit reverted to 80% after restart"
author: Jack
date: 2026-12-31
branch: fix/laptop-charge-limit-save
cost: { minutes: 14, tokens: 288498 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/README.md
  - src/OpenBlade.Tray.Core/ActiveProfileDraftState.cs
  - src/OpenBlade.Tray.Core/MainViewModel.cs
  - tests/OpenBlade.Tray.Tests/MainViewModelTests.cs
  - tests/OpenBlade.Tray.Tests/MainViewModelLaptopBatteryDraftTests.cs
---

## Decided
- A charge limit set on the Laptop page reverted to the saved 80% after a restart because that page's save action (ProfileDraftGroup.Laptop) ignored battery drafts. Only the Dashboard save included them. The Laptop group now covers battery protection and the shared charge limit for save, discard and the button's visibility.
- The tray recovers an unsaved limit once from the first Active-session status (BatteryPolicyOverride), so the save button returns after a tray restart.
- Changes still need an explicit save. The service override is temporary by design and existing tests pin that.
- Discard turns protection on before restoring the limit, or off after it, and stops at the first failure.

## Tried and ruled out
- The service store and startup reconciliation are not at fault: startup correctly applies the saved policy.
- Persisting the limit automatically from the slider was rejected: it contradicts the user guide and the service tests.

## Watch out
- On models whose limits include 100, SetBatteryPolicyAsync also turns protection on. On other models, a limit write needs protection already on.
- Do not recover the limit from an inactive session's status: it can belong to another Windows user.
- MainViewModel dependent properties need their own notifications in NotifyBatteryProfileDraft.
- State on 2026-12-31: Tray tests pass; uncommitted on fix/laptop-charge-limit-save; not checked in the running app or on hardware.
