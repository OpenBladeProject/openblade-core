---
title: GPU clock offsets are universal; validation-unit component pins are not admission
author: Jack
date: 2026-12-11
branch: fix/gpu-tuning-unadmitted-gpu-restore
cost: { minutes: 17, tokens: 231736 }
touches:
  - Directory.Build.props
  - CHANGELOG.md
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.Protocol/ExperimentalBladeFactory.cs
  - src/OpenBlade.Protocol/ExperimentalBladePort.cs
  - src/OpenBlade.Service/NvidiaGpuClockOffsetController.cs
  - src/OpenBlade.Service/ServiceComposition.cs
  - src/OpenBlade.Service/WindowsVerifiedBladeDeviceProvider.cs
---

## Decided
- The owner ruled on 2026-12-10 (issue #1069, PR #1070) that NVIDIA GPU clock offsets are universal: if NVML reports offset ranges for the laptop's single NVIDIA GPU, OpenBlade tunes it. The GPU model is not an admission input.
- The exact "NVIDIA GeForce RTX 5090 Laptop GPU" pin (since 5f4d4280, 2026-07-23) was the maintainer's validation unit, not a vendor rule. Synapse products 709/711 enable the overclock panel per product with no GPU-name check. The experimental laptop-name regex was the same kind of OpenBlade-only guard. Both are removed.
- `ReadInstalledGpuClockOffsetSupport()` withdraws writable tuning (ObservedOnly) only on NVML's own NOT_SUPPORTED (3) or FUNCTION_NOT_FOUND (13) from nvmlDeviceGetClockOffsets. Every other failure stays unknown and keeps the model's ReadWrite policy.

## Tried and ruled out
- Keeping the 5090 pin and only withdrawing tuning on other GPUs (the first version of PR #1070). The owner rejected it: it hid a working feature on RTX 5080/5070 Ti units.

## Watch out
- A component pin copied from the validation unit can look like exact-device admission. Exact-device admission is product name + HID identity; a GPU, panel or SKU string from one unit is provenance.
- The same-shaped pin still exists on the RZ09-0528 CPU live-curve path: `evidence.Sku == "RZ09-05289EN4"` in `CpuPmSessionIdentity.HostMatches` and `WindowsRz090528CpuQueryAdapter.ReadFreshAdmission` (since f0efbaca/bc1d26ca). That SKU likely encodes the GPU configuration, so other 0528 variants lose the CPU path. It needs its own PR and a hardware-write review.
- The one-NVIDIA-GPU requirement remains; with an eGPU attached there is no tuning target.
