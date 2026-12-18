---
title: "RZ09-0313 admission on contributor PR 1082: gaming mode citations and studio SKU"
author: Jack
date: 2026-12-18
branch: rz09-0313-support
cost: { minutes: 4, tokens: 36781 }
touches:
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-lighting.md
  - docs/source-reviewed-rz09-0313.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.Protocol/ExperimentalBladePort.IntentOnlyLighting.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.cs
  - tests/OpenBlade.Protocol.Tests/Blade18FunctionRowCapabilityTests.cs
  - src/OpenBlade.Contracts/RazerBladeModelCatalog.cs
  - tests/OpenBlade.Contracts.Tests/RazerBladeModelCatalogTests.cs
---

## Decided
- RZ09-0313 (1532:024B, Synapse 587) is admitted through the outside contributor's PR #1082. The maintainer closed the parallel PR #1083 and folded its BIOS 1.05 review, gate tests and docs into #1082. Credit the contributor in the changelog.
- Host-managed Gaming Mode for 024B meets the RZ09-0484 bar on 587's own bytes:
  - profile defaults;
  - the host mapping generator getKeyMappingForGameMode, exported as Cp in 6737 and fed to mappingEngineSetLocalStorage;
  - all three firmware branches closed: functionLighting.config.gamingMode, hasGameModeLED and OBM gameModeSelection.
- RazerBladeModelCatalog.Find is a prefix match, so the Studio Edition SKU RZ09-03135 (same BIOS, product "Blade 15 Studio Edition - Late 2019") is excluded explicitly. RZ09-03137 and RZ09-03138 still resolve.

## Tried and ruled out
- Citing 6737 `(0,f.QY)({type:"GAME_MODE_INFO"})` as "publishes Gaming Mode to the host": QY is a UI REDUX_STORE_UPDATE broadcast.
- Citing the UI `DisabledKeys:{Windows:!0,...}` excerpt: it is a BigData telemetry payload, not a host key policy.
- Saying SnapTap is "not declared" in 587: 587 declares a snapTap default and renders the SnapTap widget. It is NotEstablished because no reviewed 024B keyboard-driver profile exists (rule 6).

## Watch out
- RZ09-0301 (0245) carries the same Gaming Mode declarations but was not reviewed for it. Widening it needs its own pinned-byte review.
- The blade-driver-catalog ledger still lacks RZ09-0313. The core fixture was hand-extended ahead of it.
- First-time-contributor fork PRs get action_required CI runs until a maintainer approves them.
