---
title: Default Fn layer exclusive-keyboard gate blocks Intel Blades
author: Jack
date: 2026-12-16
cost: { minutes: 4, tokens: 186654 }
touches:
  - src/OpenBlade.SessionAgent/WindowsReactiveKeyboardSource.cs
---

## Decided
- Issue 593 follow-up (RZ09-0483 Fn+P/Fn+R still dead on 0.85.0-nightly.123): the likely cause is the exclusive-keyboard gate HasExclusiveBlade18Keyboard in src/OpenBlade.SessionAgent/WindowsReactiveKeyboardSource.cs. It rejects any Raw Input keyboard-type device that is not the exact Razer USB product, and the hook path then cancels every Fn action.
- Intel laptops expose built-in keyboard-type Raw Input devices. On the RZ09-0581 host, GetRawInputDeviceList returns INTC816&Col01 (Intel HID event filter) and ConvertedDevice&Col01 besides the Razer keyboard, so the gate can never pass there.
- Asked the reporter for an About > Export diagnostics ZIP; the Session Agent log should contain "Default Fn layer interception paused: Another keyboard is present". The fix approach (exact allowlist of platform hotkey IDs vs counting only USB/Bluetooth keyboards as foreign) awaits the owner.

## Tried and ruled out
- Raw Input registration (Generic Desktop + Consumer, page-only) was not checked against 0483 hardware; it remains a second possible gap if the gate fix alone does not help.

## Watch out
- Session Agent Fn diagnostics go through Trace.TraceInformation into PersistentTraceLog, which the export ZIP includes; the Service DiagnosticHistory does not carry them.
- The changelog wording "only keyboard connected" reads as external keyboards only; built-in platform devices also count today.
