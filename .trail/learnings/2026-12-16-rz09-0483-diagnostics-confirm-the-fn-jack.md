---
title: RZ09-0483 diagnostics confirm the Fn layer keyboard gate
author: Jack
date: 2026-12-16
branch: fix/default-fn-platform-keyboards
cost: { minutes: 30, tokens: 498670 }
touches:
  - CHANGELOG.md
  - docs/synapse-default-fn-layer.md
  - evidence/source-reviewed-blades/2026-12-13-synapse-default-fn-layer.json
  - src/OpenBlade.SessionAgent/Blade18DefaultFnInputState.cs
  - src/OpenBlade.SessionAgent/PlatformKeyboardDevice.cs
  - src/OpenBlade.SessionAgent/ServiceReactiveLightingLoop.cs
  - src/OpenBlade.SessionAgent/WindowsReactiveKeyboardSource.cs
  - src/OpenBlade.Tray.Core/ReactiveKeyboardInput.cs
  - tests/OpenBlade.SessionAgent.Tests/Blade18DefaultFnInputStateTests.cs
  - Directory.Build.props
---

## Decided
jaylee0212's 2026-12-16 diagnostics (RZ09-0483, 0.85.0-nightly.123) confirm the #593 root cause: every Fn press logs FnReportObserved Down/Up, then 'Default Fn layer interception paused: Another keyboard is present or a keyboard identity could not be verified.' Report 4 arrives through the registered Raw Input collections without Synapse on 029F (MI_01 Col04, 16 bytes, the only report-4 collection), so the Raw Input registration gap my earlier learning left open is closed for the 0483.

## Tried and ruled out
The 0.85 log line merges both gate reasons, and the diagnostics export does not list Raw Input keyboards, so it cannot name the device that failed the gate. PR #1080 logs the two reasons separately.

## Watch out
The broker install of a PR build fails with installed-process-state-rejected while the function-row driver helper runs with the one-shot explicit-retry argument (5 args); the enrolled 0.62.1 client allows 4. Toggle the function-row handling or exit OpenBlade, then rerun.
