---
title: Cooling pad recovery pick applies the other saved mode
author: Jack
date: 2026-12-10
branch: fix/cooling-pad-recovery-selectors
cost: { minutes: 30, tokens: 276513 }
touches:
  - src/OpenBlade.Tray.Core/CoolingPadViewModel.cs
  - tests/OpenBlade.Tray.Tests/CoolingPadViewModelTests.cs
  - CHANGELOG.md
  - docs/cooling-pad.md
  - docs/source-reviewed-thermal-967.md
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.DynamicFanRanges.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.Fans.cs
  - Directory.Build.props
  - docs/experimental-blade-reference.md
  - docs/source-reviewed-blades-issue-949.md
---

## Decided
- In retained recovery (RecoveryRequired without Active) the pad page shows no fan or lighting mode. Once the user picks one mode, CoolingPadViewModel.TryBuildSettings fills the unselected mode from the saved request (editorRecoverySaved) instead of sending Keep, so the first pick re-applies the saved pair. Lighting the pad kept stays Keep, and an option change with no mode picked still writes nothing.
- After an accepted apply whose readback is Active, still-empty selectors show the submitted modes (??=, under suppressApply). Without this the filled mode stayed hidden and the next change sent Keep (review finding M1 on PR #1063).
- The post-apply editorShowsModes = Active || RecoveryRequired stays wider than ApplyStatus's Active-only rule on purpose: it makes the next status reload to no mode when ownership is revoked during a submission.

## Tried and ruled out
- Sending Keep for the unselected mode in recovery (the plain no-selection contract): the first pick overwrote the other saved mode, losing the user's intent.
- Retrying a refused recovery pick without the filled mode: that is a different request after a refusal. The user can pick the other mode or release instead (accepted limit L5).

## Watch out
- After Release, or with no retained state, an empty selector still means Keep. Only recovery fills.
- Tests must assert the selectors after the accepted pick and the request of a follow-up change; asserting only client.Submitted missed M1.
