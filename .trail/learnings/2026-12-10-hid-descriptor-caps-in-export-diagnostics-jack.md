---
title: HID descriptor caps in Export diagnostics
author: Jack
date: 2026-12-10
branch: feat/hid-descriptor-diagnostics
cost: { minutes: 18, tokens: 289219 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/developer-guide.md
  - src/OpenBlade.Protocol/HidDescriptorDiagnostics.cs
  - src/OpenBlade.Protocol/WindowsHidEnumerator.cs
  - src/OpenBlade.Protocol/WindowsHidNative.cs
  - src/OpenBlade.Service/DiagnosticArchiveProvider.cs
  - src/OpenBlade.Service/DiagnosticBundleExporter.cs
  - tests/OpenBlade.Protocol.Tests/HidDescriptorDiagnosticsTests.cs
  - tests/OpenBlade.Service.Tests/DiagnosticArchiveProviderTests.HidDescriptors.cs
---

## Decided
- The service collects hid-descriptors.json while it builds the diagnostic archive. It covers only the recognized catalog model's exact VID/PID, and nothing is collected when the model is unrecognized. No IPC or protocol bump is needed, because DiagnosticArchive is opaque ZIP bytes.
- The opens use zero DesiredAccess, and the only calls are HidD_GetAttributes, HidD_GetPreparsedData, HidP_GetCaps and HidP_Get{Button,Value}Caps. Windows skips share checks for zero-access opens, so they do not contend with the control handle, kbdhid or the Session Agent's raw input.
- Device paths are filtered on the hardware-ID segment (vid_/pid_/mi_/col) before any open, and only MI_xx/Colxx tokens are exported. The instance segment can carry serial-derived data and is never parsed into output.
- The entry skips substring token redaction (as firmware-queries.json does), because a short username token would corrupt hex usages.

## Tried and ruled out
- Reusing WindowsHidEnumerator.FindCollections was ruled out: it opens every HID device on the system and keeps only FeatureReportByteLength.
- Adding members to IHidCandidateNative was ruled out: every fake would break. Use the separate IHidDescriptorNative instead, which WindowsHidNative implements.

## Watch out
- HIDP_BUTTON_CAPS and HIDP_VALUE_CAPS are 72 bytes each, with the usage union at offset 56. A read-only smoke on RZ09-0581 confirmed the layout (modifiers 0x07:E0-E7, bit field 0x02).
- `new WindowsHidNative(` is architecture-test gated, so the Windows entry point lives in WindowsHidEnumerator.cs.
- On this host the native build needs RUSTUP_HOME/CARGO_HOME=C:\tmp\openblade-rust-1.99.1\{rustup,cargo} with cargo\bin on PATH.
