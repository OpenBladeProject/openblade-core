---
title: RZ09-0582 also has Synapse Max and level 4 stays invisible in the tray
author: Jack
date: 2026-12-22
branch: fix/custom-mode-stored-levels
cost: { minutes: 27, tokens: 143663 }
touches:
  - docs/source-reviewed-blade-models.md
  - evidence/source-reviewed-blades/2026-12-22-custom-stored-levels.json
  - src/OpenBlade.Protocol/ExperimentalBladePort.Fans.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.HyperBoost.cs
  - tests/OpenBlade.Protocol.Tests/ExperimentalBlade14HyperBoostTests.cs
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.CustomStoredLevels.cs
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.Contracts/IpcMessageCodec.cs
---

## Decided
RZ09-0582 (product 737) admits Custom level 3 for the CPU and the GPU in every pair, like RZ09-0529. Its page passes the same Max flags and lists. These two are the only models with GPU level 3, which corrects the earlier note that names RZ09-0529 alone.

Level 4 has a second cause on RZ09-0508 (product 694): Synapse stores it when its CPU power limit is active in Custom.

## Watch out
When Synapse stores level 4 while OpenBlade already has Custom active, the tray still shows the last chosen levels with no external-change notice. ConfirmedStateDriftTracker ignores a change from known levels to null. The validated backend can also return Custom with null levels, so check that path before changing the tracker.
