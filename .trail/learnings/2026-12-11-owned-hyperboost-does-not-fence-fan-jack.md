---
title: "Owned HyperBoost does not fence Fan Stop (#1052)"
author: Jack
date: 2026-12-11
branch: fix/fan-stop-power-block-fence
cost: { minutes: 26, tokens: 44190 }
touches:
  - src/OpenBlade.Service/ServiceControlRuntime.UnclassifiedExternalPower.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.GuardianPowerClassificationBlock.cs
---

## Decided
- `ownsHyperBoost && (WritesBlocked || IsUnclassifiedExternalContext)` stays in `HasNonPowerWriteBlockOwner`, so a block held while HyperBoost is owned is still not treated as power-only. It is no longer part of `HasWriteUncertaintyOwner`, so it does not fence Fan Stop. This corrects the earlier learning "Fan Stop fence: only write-uncertainty owners fence", which listed HyperBoost ownership as an owner.

## Tried and ruled out
- Keeping ownership as a fencing owner. A failed read or an unresolved adapter while HyperBoost was owned fenced Fan Stop until restart, and the fence then refused `SetHyperBoostAsync(false)` with "Guardian startup or transaction ownership is unresolved."

## Watch out
- Real HyperBoost write uncertainty has its own owners: `hyperBoostJournalSafetyBlock`, `hyperBoostRestorePending`, and the indeterminate entry and exit intents.
- Fan Stop entry is refused anyway while HyperBoost is active, because the profile is not Balanced.
- A deferred unexpected-exit recovery (`unexpectedExitRecoveryDeferredForUserConfiguration && WritesBlocked`) has the same shape. It still fences, which the deferral's manual-fan safety floor can justify, but the fence outlives the deferral. This is not fixed.
