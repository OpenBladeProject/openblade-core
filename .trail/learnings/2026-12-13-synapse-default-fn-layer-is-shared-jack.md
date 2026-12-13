---
title: Synapse default Fn layer is shared by every admitted Blade
author: Jack
date: 2026-12-13
branch: feat/synapse-default-fn-layer
cost: { minutes: 55, tokens: 731467 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/blade18-fn-decoder.md
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/synapse-default-fn-layer.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.SessionAgent/Blade18DefaultFnInputState.cs
  - src/OpenBlade.SessionAgent/Blade18FnActionExecutor.cs
  - src/OpenBlade.SessionAgent/FunctionKeyObservation.cs
---

## Decided
- All 24 admitted Synapse products map report 4 to razerKeyReportID, category SYSTEM, and build defaults with the shared factory {KEYBOARD:[1],SYSTEM:[10,11]}; F-row and arrow defaults are identical everywhere. Products 650+ add Fn+P/R/T; 624, 630 and 650+ (except 711) add Fn+Delete->Insert; 694+ add Fn+B, 709/710/736 Fn+Left Shift, 711 Fn+V (not implemented).
- Report 4 is an unordered set of held Razer key IDs (pinned mapping_engine.dll). Decode Fn with SynapseRazerKeyReport.IsFunctionHeld, never report[1]==0x0A.
- SynapseDefaultFnLayerCatalog binds model, USB PID, Synapse product and shortcut subset; the Blade18 hook pipeline keys on the verified profile + exact PID. RZ09-0581 and RZ09-0528 are SeparatelyOwnedModels (Driver-mode function row). RZ09-0484 keeps ReportLength=16; others accept 2..64.
- Evidence: evidence/source-reviewed-blades/2026-12-13-synapse-default-fn-layer.json (PR #1077, issue #593).
## Tried and ruled out
- The live product 616 chunk 4551 is 404; its factory is in 517 and 2592. Product 672's factory is in the 7795 SDK chunk, not 6737.
- The explorer mapping 709=RZ09-0528 and 736=other was wrong: 709 is RZ09-0530, 710 is RZ09-0528, 736 is RZ09-0581, 597 is RZ09-0328.
## Watch out
- Blade18FnActionExecutor and IsBlade18FnInputAdmitted had their own RZ09-0484 string checks; a new Fn gate must go through the catalog.
- This host has no rustup: build the solution with -p:OpenBladeNativeDevelopmentBuild=false; Service/Capture tests then fail with NativeComponentException from the stale payload (environmental).
- WinUiShellContractTests asserts source strings in WindowsReactiveKeyboardSource; update it when report-length handling changes.
- Physical validation is pending on every newly profiled model; report 4 may not arrive on the registered Generic Desktop/Consumer collections.
