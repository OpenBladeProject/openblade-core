---
title: RZ09-0409 Fixed speed blocked by Automatic stored-target range check
author: Jack
date: 2026-12-09
branch: fix/rz09-0409-automatic-to-fixed-fans
cost: { minutes: 18, tokens: 271816 }
touches:
  - src/OpenBlade.Protocol/ExperimentalBladePort.Fans.cs
  - src/OpenBlade.Protocol/FirmwareQueryDiagnostics.cs
  - tests/OpenBlade.Protocol.Tests/ExperimentalThermalExpansionTests.cs
  - tests/OpenBlade.Protocol.Tests/FirmwareQueryDiagnosticsTests.cs
---

## Decided
Issue #1032 (RZ09-0409, 1532:0276): Fixed speed fails before any write with "Experimental fan targets cannot form a restorable baseline". SetExperimentalFansAsync reads the 0D/81 stored targets even from an Automatic baseline and requires them inside the model's reviewed range union; this EC holds out-of-range values in Automatic. 0D/83 metadata (3400/4100/5200) and 0D/82 (Balanced/Automatic) were fine. Keyboard effects and the false "Incompatible hardware" were already fixed by PR #1033. Diagnostics now record 0D/81 (FirmwareQueryDiagnostics.CanRecord) and attach both raw replies to the OutsideRepresentableTargets observation.
## Tried and ruled out
Relaxing the range check for Automatic baselines was prepared but not committed: the rule is deliberate (60c4b9a5, 2026-11-14 learning, tests DynamicFanRetainedTargets_RejectUnknownModelTargets... and Blade18FixedFans_RequireRestorableStoredTargetsBeforeAnyWrite). After both manual flags are set the EC runs at the stored target until the first SET; a failed SET pauses writes and can leave an unreviewed speed. That is a maintainer decision, not a bug fix.
## Watch out
Exports before this change never contain 0D/81 bytes, so the actual Automatic-state values on 0409 are still unknown. The same block hits every ExperimentalBladePort model whose EC stores out-of-range targets in Automatic. Local builds here lack rustup/vswhere: copy openblade_ffi.dll and its provenance from a worktree built at the same base and pass -p:OpenBladeNativeDevelopmentBuild=false.
