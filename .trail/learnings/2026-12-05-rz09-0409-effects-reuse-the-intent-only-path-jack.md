---
title: RZ09-0409 keyboard effects reuse the RZ09-0370 intent-only path
author: Jack
date: 2026-12-05
branch: fix/rz09-0409-compatibility-warning
touches:
  - src/OpenBlade.Protocol/ExperimentalBladePort.SourceReviewedLighting.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.IntentOnlyLighting.cs
  - src/OpenBlade.Protocol/ExperimentalBladeModels.cs
  - evidence/source-reviewed-blades/2026-11-13-complete-lighting-pass.json
  - evidence/source-reviewed-blades/2026-12-02-rz09-0409-keyboard-effects.json
  - tests/OpenBlade.Protocol.Tests/IntentOnlyKeyboardEffectTests.cs
---

## Decided
- Supersedes the 2026-12-02 RZ09-0409 write-only learning. RZ09-0409 (1532:0276) uses `UsesIntentOnlyMatrixEffects`, `SetIntentOnlyMatrixLightingAsync` and `DeviceCapabilities.KeyboardEffectReadbackUnavailable` (IPC 91) from PR #1045. The separate `KeyboardEffectsWriteOnly` flag, `IWriteOnlyKeyboardEffectPort`, `ExperimentalBladePort.WriteOnlyLighting.cs` and the Service/Tray/Session Agent write-only plumbing were removed.
- The Synapse 630 wired encoder and the Synapse 624 encoder produce identical 03/0A arguments and Wave LeftRight values (1/2). Each product is admitted separately: `IntentOnlyMatrixEffectEvidence` maps 0270 and 0276 to their own effect review, and the catalog basis differs (0370 adds pinned OpenRazer/OpenRGB; 0409 is Synapse-only).
- Profile behavior is shared: an effect a profile controls is saved and re-applied on full transitions for both models. The earlier 0409 exclusion from profiles and wake replay was a policy choice, not a firmware difference, so it was dropped.

## Watch out
- `complete-lighting-pass.json` pins each proof by the SHA-256 of its CRLF working-tree bytes, and each intent-only model's `effectReview` must appear in `proofs`.
