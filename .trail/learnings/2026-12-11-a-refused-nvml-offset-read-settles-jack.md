---
title: A refused NVML offset read settles only an unknown GPU verdict
author: Jack
date: 2026-12-11
branch: fix/gpu-tuning-unadmitted-gpu-restore
cost: { minutes: 25, tokens: 62813 }
touches:
  - src/OpenBlade.Service/ServiceComposition.cs
  - tests/OpenBlade.Protocol.Tests/ExperimentalGpuClockOffsetCapabilityTests.cs
  - tests/OpenBlade.Service.Tests/ExperimentalBladeBatteryIntegrationTests.GpuClockOffsets.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntimeTests.HyperBoostUnwritableGpu.cs
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.Service/NvidiaGpuClockOffsetController.cs
  - tests/OpenBlade.Service.Tests/NvidiaGpuClockOffsetControllerTests.cs
---

## Decided
- After review (PR #1070), an NVML refusal (status 3, 13, or a missing nvmlDeviceGetClockOffsets entry point) settles only an UNKNOWN GPU clock-offset verdict. A GPU that already reported ranges keeps writable tuning; one refused read is not proof (architecture rule 4). This supersedes the line in 2026-12-11-gpu-clock-offsets-are-universal-validation-jack that said any 3/13 withdraws tuning.

## Watch out
- Unknown to Refused is still a service-lifetime latch in practice: once the capability is ObservedOnly, ControlCoordinator drops GPU tuning and nothing queries NVML again until restart.
