---
title: Ask before stopping competing Razer software
author: Jack
date: 2026-12-02
branch: fix/1031-controller-troubleshooting
touches:
  - src/OpenBlade.Tray.Core/MainViewModel.cs
  - src/OpenBlade.Tray/App.DeveloperHarness.cs
  - src/OpenBlade.Tray/MainWindow.xaml.cs
  - src/OpenBlade.Tray/Strings/en-US/Resources.resw
  - src/OpenBlade.Tray/Strings/qps-ploc/Resources.resw
  - src/OpenBlade.Tray/Strings/ru-RU/Resources.resw
  - src/OpenBlade.Tray/Strings/zh-CN/Resources.resw
  - tests/OpenBlade.Tray.Tests/MainViewModelControllerAvailabilityTests.cs
  - tests/OpenBlade.Tray.Tests/WinUiShellContractTests.cs
  - src/OpenBlade.Tray/RazerControllerProcessStopOperation.cs
---

## Decided
When a connected active-session window reports controller-blocked laptop verification and identifies competing Razer software, proactively ask once per window whether to stop it. Keep running is the default. Troubleshooting retains the manual action. Confirm the scope and unsaved-work effect before stopping software, then check the laptop state again.

## Tried and ruled out
The service helper has SCM authority for its existing allowlist, not process authority. Detection by process name is not sufficient for termination, and the GPU force-close path targets a tree. The tray limits process termination to the displayed, publisher-verified same-user/session instances on their retained Windows handles.

## Watch out
A controller alert is evidence of potential interference. It does not validate the laptop HID or prove a particular controller caused the blocked reading. Verify on a disconnected snapshot and use synthetic state for regression tests. No live stop follows from a review or test run.
