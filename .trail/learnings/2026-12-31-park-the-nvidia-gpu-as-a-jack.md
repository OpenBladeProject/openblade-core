---
title: Park the NVIDIA GPU as a second method next to the app block
author: Jack
date: 2026-12-31
branch: feat/gpu-park
cost: { minutes: 30, tokens: 286883 }
touches:
  - CHANGELOG.md
  - src/OpenBlade.GpuPark/GpuParkOperation.cs
  - src/OpenBlade.GpuPark/WindowsGpuParkPlatform.cs
  - tests/OpenBlade.Contracts.Tests/IpcWireShapeManifestTests.cs
  - src/OpenBlade.Tray.Core/Properties/Resources.ru-RU.resx
  - src/OpenBlade.Tray.Core/Properties/Resources.zh-CN.resx
  - src/OpenBlade.Tray/Strings/ru-RU/Resources.resw
  - src/OpenBlade.Tray/Strings/zh-CN/Resources.resw
  - tests/OpenBlade.Tray.Tests/CapabilityPresentationTests.cs
  - ".github/workflows/gpu-park-driver.yml"
---

## Decided
- Parking lives in its own elevated helper, OpenBlade.GpuPark.exe. The service only reads its record and lets go of the NVIDIA driver files; it never changes a driver.
- The driver package is built only by the gpu-park-driver workflow, committed unsigned with a source hash, and signed on each PC with a key that exists only in memory.
- Blocking apps stays the default method. Parking needs a passed trial on the same GPU and BIOS version.
- Without a record, restore takes the GPU's original service name from the helper's own setting, so there is one copy of it.

## Tried and ruled out
- A fixed second copy of the service name in the platform layer: right on NVIDIA GPUs, but the driver test's dummy device never counted as restored, and the helper then removed it.
- Reading the setupapi tail alone to find that failure: it shows successful installs. The helper's own trace with each device's state showed the cause.

## Watch out
- Removing a device and rescanning brings back a PCI device, but a root-enumerated dummy is gone for good.
- Changing the driver's C, INF, project or Build-Package.ps1 changes the source hash, so the package has to be rebuilt in CI and committed again.
- A push cancels a running gpu-park-driver run on the same branch.
