---
title: Default the Razer software confirmation to Stop
author: Jack
date: 2026-12-02
branch: fix/1031-controller-troubleshooting
touches:
  - src/OpenBlade.Tray/MainWindow.xaml.cs
  - tests/OpenBlade.Tray.Tests/WinUiShellContractTests.cs
---

## Decided
Use Stop Razer software as the default button in the competing-software confirmation. Keep running remains available as the dialog's close action.

## Tried and ruled out
The initial issue #1031 change defaulted to Keep running. The maintainer explicitly changed the default to Stop.

## Watch out
DefaultButton controls focus and the dialog's keyboard choice. Stopping services or processes still requires a primary dialog result. This preference applies to this confirmation.
