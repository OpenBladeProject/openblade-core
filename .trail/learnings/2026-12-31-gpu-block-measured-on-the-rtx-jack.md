---
title: "GPU block measured on the RTX 5090 laptop: when it saves power"
author: Jack
date: 2026-12-31
branch: feat/dgpu-battery-block
cost: { minutes: 30, tokens: 1250659 }
touches:
  - docs/gpu-battery-block.md
  - src/OpenBlade.Tray.Core/Properties/Resources.qps-ploc.resx
  - CHANGELOG.md
  - docs/synapse-adapter-wattage.md
  - src/OpenBlade.Service/ServiceControlRuntime.CoolingPad.cs
  - src/OpenBlade.Tray.Core/MainViewModel.CoolingPadProfile.cs
  - src/OpenBlade.Tray.Core/MainViewModel.IndependentLighting.cs
  - src/OpenBlade.Tray.Core/MainViewModel.cs
  - src/OpenBlade.Tray/MainWindow.xaml.cs
  - tests/OpenBlade.Service.Tests/ServiceControlRuntime.CoolingPadLifecycleTests.cs
---

## Decided
One full battery run on RZ09-0581 (2026-12-31): the block kept Direct3D 11/12, Vulkan, CUDA and OpenCL programs off the NVIDIA GPU and saved about 4.8 W while a program asked for the GPU every 45 s. At idle it saved nothing measurable. The setting stays off by default.

## Tried and ruled out
Listing DXGI adapters does not wake the GPU, so the GPU activity reader is not a wake source. nvidia-smi still gets the GPU during a block.

## Watch out
Normal idle varied by several watts between rounds, so compare each round with its own before and after. A custom fan curve goes to maximum speed when the NVIDIA adapter is absent, because only a confirmed D3 reading counts as powered down.
