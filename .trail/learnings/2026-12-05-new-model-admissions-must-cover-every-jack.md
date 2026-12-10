---
title: "New model admissions must cover every feature from Synapse, BIOS, EC and MCU sources"
author: Jack
date: 2026-12-05
branch: docs/agents-full-feature-admission
cost: { minutes: 25, tokens: 643328 }
touches:
  - AGENTS.md
  - docs/live-tray-patching.md
  - tests/OpenBlade.Protocol.Tests/SourceReviewedBladeModelTests.EarlyModels.cs
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-lighting.md
  - docs/zh-CN/experimental-blade-support.md
  - evidence/source-reviewed-blades/2026-12-03-rz09-0370-keyboard-effects.json
  - src/OpenBlade.Protocol/ExperimentalBladePort.IntentOnlyLighting.cs
  - tests/OpenBlade.Contracts.Tests/IpcMessageCodecTests.IndependentLighting.cs
---

## Decided
- On 2026-12-05 the maintainer ruled that every new model admission covers ALL OpenBlade features, reviewed against the exact model's Synapse files, BIOS, EC firmware and MCU firmware. AGENTS.md "Adding a model" now lists the feature areas and requires every feature to be either implemented or recorded with its reason and source (absent, ObservedOnly, or not established).
- EC firmware is now a named evidence source alongside Synapse, BIOS and MCU firmware. When a model has no separate image of a kind (EC inside the BIOS capsule), review it where it lives and say so; record any source that cannot be obtained in the evidence manifest and PR.
- The trigger was RZ09-0406 (PR #1050), which was admitted from Synapse 633 alone with only Balanced/Custom, fans and brightness/logo lighting; that partial admission is what the rule forbids going forward.

## Tried and ruled out
- Moving architecture rule 6's driver-integration detail out of AGENTS.md: rejected for now because those are binding safety constraints. Only the live tray patching procedure moved, to docs/live-tray-patching.md.

## Watch out
- Code comments cite "AGENTS.md rule 6" and "rule 9"; keep those numbers stable when editing the architecture rules.
- ReadmeHardwareSupport.Tests.ps1 needs each `RZ09-xxxx (`1532:yyyy`)` identity on one AGENTS.md line, and ChangelogReleases.Tests.ps1 needs the literal Validate-ChangelogReleases.ps1.
- Full coverage widens review, not write authority: every command still needs exact-model source review.
