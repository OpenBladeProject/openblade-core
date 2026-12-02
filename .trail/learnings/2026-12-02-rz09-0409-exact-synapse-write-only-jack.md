---
title: RZ09-0409 exact Synapse write-only keyboard effects
author: Jack
date: 2026-12-02
branch: fix/rz09-0409-compatibility-warning
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-blades-issue-949.md
  - docs/source-reviewed-lighting.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.Contracts/DeviceState.cs
  - src/OpenBlade.Contracts/IpcMessageCodec.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.IndependentLighting.cs
---

## Decided

For RZ09-0409, exact Synapse product 630 and its wired LED-matrix encoder establish the 03/0A built-in setter on USB 1532:0276. The maintainer approved explicit Off, Static, Breathing, Spectrum and Wave without keyboard-effect readback. Treat acknowledgement as an unverified submission. Report active effect as unknown; keyboard brightness and logo retain their own independent readback.

## Tried and ruled out

The signed CH570 BIOS carrier supplied host BIOS and Intel ME entries, without an attributable HID keyboard MCU image. Synapse uses cached wired settings; the shared 0F/82 caller is on its Bluetooth path. The exact-device Custom frame capture establishes wire shape but does not establish ownership or restoration for host-rendered effects.

## Watch out

Keep this typed setter manual and exact-device scoped. Do not put submitted effects in saved intent, automatic reconciliation, or wake replay. Keep fresh write admission on every native SET and stop on potentially submitted failures. Source-backed effect support leaves physical behavior, the active effect, and frame restoration pending.
