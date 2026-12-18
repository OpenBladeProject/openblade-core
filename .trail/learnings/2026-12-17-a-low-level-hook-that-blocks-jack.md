---
title: A low-level hook that blocks a key also blocks its Raw Input
author: Jack
date: 2026-12-17
branch: fix/default-fn-platform-keyboards
cost: { minutes: 21, tokens: 493257 }
touches:
  - CHANGELOG.md
  - docs/blade18-fn-decoder.md
  - docs/synapse-default-fn-layer.md
  - src/OpenBlade.SessionAgent/Blade18FnHookCorrelation.cs
  - src/OpenBlade.SessionAgent/ServiceReactiveLightingLoop.cs
  - src/OpenBlade.SessionAgent/WindowsReactiveKeyboardSource.cs
  - tests/OpenBlade.SessionAgent.Tests/Blade18FnHookConfirmationTests.cs
  - tests/OpenBlade.SessionAgent.Tests/Blade18KeyboardTopologyTests.cs
  - tests/OpenBlade.Tray.Tests/WinUiShellContractTests.cs
---

## Decided
Windows sends no WM_INPUT for a key a WH_KEYBOARD_LL hook blocks. Passed keys reach the hook first, then Raw Input, with the same message time. Proven 2026-12-17 on the RZ09-0581 with a standalone probe (block P, pass O, RIDEV_INPUTSINK). The default Fn layer waited for that packet (Blade18FnHookCorrelation) before acting, so every suppressed Fn shortcut was swallowed without acting on every model since 92f56265 (Oct 18). b7a7234d (PR #1080) acts on the suppressed edge from the hook. The fresh exclusive-keyboard and local-session check before suppression identifies the keyboard. Physically confirmed on the 0581: Fn+P changed the mode and typed no P.

## Tried and ruled out
Raw Input cannot identify the device of a key you are about to block from a low-level hook. Any design that blocks first and confirms the device later never confirms. Per-device suppression needs the topology guard, or a driver-level path.

## Watch out
The Razer Laptop Cooling Pad (1532:0F43) exposes a HID keyboard collection, so the gate treats it as a second keyboard and the layer falls back to pass-through (Fn+P acts, P is typed). With pass-through, Raw Input works because nothing blocked the key. Hook-routed F-row and navigation actions publish from inside the LL hook (300 ms timeout), like FunctionRowKeyboardHookProcessor already did.
