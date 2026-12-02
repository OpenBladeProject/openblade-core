---
title: Report remaining Razer software after the stop confirmation
author: Jack
date: 2026-12-02
branch: fix/1031-controller-troubleshooting
touches:
  - CHANGELOG.md
  - src/OpenBlade.Tray/MainWindow.xaml.cs
  - src/OpenBlade.Tray/RazerControllerProcessStopOperation.cs
  - src/OpenBlade.Tray/RazerServiceStopOperation.cs
  - src/OpenBlade.Tray/Strings/en-US/Resources.resw
  - src/OpenBlade.Tray/Strings/qps-ploc/Resources.resw
  - src/OpenBlade.Tray/Strings/ru-RU/Resources.resw
  - src/OpenBlade.Tray/Strings/zh-CN/Resources.resw
  - tests/OpenBlade.Tray.Tests/RazerServiceStopOperationTests.cs
---

## Decided
When a controller stop finishes, preserve the reported remaining software from the service, process and laptop checks independently. Tell users if OpenBlade could not recheck laptop access.

## Tried and ruled out
A service-only success path can hide a running controller when the local process action cannot positively identify it. A failed service inventory must not hide a known process that could not be confirmed stopped.

## Watch out
An SCM stop and a fresh OpenBlade device check answer different questions. Tests can supply synthetic service and process outcomes without stopping software or implying physical recovery.
