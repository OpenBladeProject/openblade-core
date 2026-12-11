---
title: "Unadmitted GPU kept writable tuning and stranded HyperBoost restores (#1069)"
author: Jack
date: 2026-12-11
branch: fix/gpu-tuning-unadmitted-gpu-restore
cost: { minutes: 30, tokens: 316388 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - docs/experimental-blade-support.md
  - src/OpenBlade.Service/NvidiaGpuClockOffsetController.cs
  - src/OpenBlade.Service/ServiceControlRuntime.cs
  - src/OpenBlade.Service/WindowsVerifiedBladeDeviceProvider.cs
  - tests/OpenBlade.Service.Tests/NvidiaGpuClockOffsetControllerTests.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.HyperBoostUnadmittedGpu.cs
  - tests/OpenBlade.Service.Tests/WindowsVerifiedBladeDeviceProviderProductionTests.cs
---

## Decided
- Published `GpuOverclock` came only from the model policy (ReadWrite for all RZ09-0528/0581), while `NvidiaGpuClockOffsetController` admits only the exact RTX 5090 Laptop GPU name there. On an RTX 5080 the tray saved GPU tuning, and every performance write carrying it (including the journaled HyperBoost restore) failed with "GPU clock tuning is unavailable".
- Fix (PR #1070): `IGpuClockOffsetController.ReadInstalledGpuAdmission()` gives the name verdict, probing NVML at most once per controller; `Query`/`Set` refresh it. `ReadBatteryCapabilitiesCoreAsync` publishes a rejected GPU's tuning as `ObservedOnly`, so the existing `FilterUnsupportedGpuClockTuning`/`DropUnsupportedGpuClockTuning` drop the GPU half. `IsSupportedHyperBoostRestoreIntent` no longer rejects an intent for its optional GPU tuning.
- Only a single readable GPU name is a verdict; no GPU, a second GPU or an NVML failure stays unknown and keeps the model policy.
- The RTX 5090 pin itself was not widened; admitting the 5080 for offsets is a separate admission decision.

## Tried and ruled out
- Withdrawing the capability alone: `IsSupportedHyperBoostRestoreIntent` then blocks HyperBoost entry and keeps an existing restore journal "preserved without a hardware write", so the user stays stuck.
- Probing NVML on every capability read: `ReadCapabilitiesAsync` has many callers, and repeated NVML sessions can wake an idle dGPU.

## Watch out
- This worktree has no rustup, only the pinned toolchain under `~/.rustup/toolchains/1.99.1-*`. `Build-NativeDevelopment.ps1` calls `rustc +1.99.1`, so a local build needs rustc/cargo shims that drop the `+toolchain` argument.
- `CpuVoltageHostStateTests.LiveHostStillRequiresExactImageSessionAndLifetime` always fails from a `subst` drive (ProcessPath `T:\` vs the real image path); that's environmental.
- Edit-tool edits put LF lines into these CRLF files; normalize the whole file before committing.
