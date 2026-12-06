---
title: "RZ09-0406 full-feature review: effects admitted, BIOS adds nothing"
author: Jack
date: 2026-12-06
branch: feat/rz09-0406-full-feature-review
cost: { minutes: 22, tokens: 169002 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-blade-models.md
  - docs/source-reviewed-blades-issue-1048.md
  - docs/source-reviewed-lighting.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.Protocol/ExperimentalBladeModels.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.IntentOnlyLighting.cs
---

## Decided
- RZ09-0406 (1532:0279, Synapse 633) keyboard effects reuse the intent-only 03/0A path (IntentOnlyMatrixEffectEvidence) on product 633's own QUICK_EFFECTS catalog, WAVE_DIRECTION and lighting-engine manifest (claimInterface 2); its LED modules are normalized-identical to product 630.
- The BIOS 1.06 package (the only firmware Razer publishes for 0406) has an unused EC region and no keyboard MCU image; the ACPI EC fields (TMMD, MLBX mailbox) give no host command contract, so it admits nothing further. Sanitized record: evidence/source-reviewed-blades/2026-12-05-rz09-0406-bios-firmware.json.
- The full-feature table uses Available / Not established / Observed only, matching diagnostics; "Absent" was dropped because Fan Stop, Maximum Fans, HyperBoost and charge are NotEstablished in ExperimentalBladeModels diagnostics.

## Tried and ruled out
- Reading "Not in Synapse" from shared bundle strings: every product bundle contains HyperBoost, charge limiter and local-dimming code. Only the product's own config object near productId:633 says what is enabled.

## Watch out
- Git Bash sed -i rewrites CRLF evidence JSON to LF and silently changes the proof hash in 2026-11-13-complete-lighting-pass.json; edit with node and recheck CR counts before hashing.
- The earlier admission manifest 2026-12-05-rz09-0406.json still says writableEffects [] and quick effects are software-only; later admissions leave earlier records unchanged by precedent.
- CpuTuningRuntimeTests.CurveObservationDeadlineCancelsFreshPowerButRetainsAnUnfinishedRead flaked once under full-solution load and passed 6/6 alone.
