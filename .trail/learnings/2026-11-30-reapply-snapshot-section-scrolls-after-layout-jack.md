---
title: Reapply snapshot section scrolls after layout before capture
author: Jack
date: 2026-11-30
branch: fix/translator-capture-scroll
cost: { minutes: 29, tokens: 366861 }
touches:
  - src/OpenBlade.Tray/App.DeveloperHarness.cs
  - src/OpenBlade.Tray/MainWindow.CoolingPadSnapshots.cs
  - src/OpenBlade.Tray/MainWindow.FeatureSnapshots.cs
  - src/OpenBlade.Tray/MainWindow.SnapTap.cs
  - src/OpenBlade.Tray/MainWindow.xaml.cs
  - tests/OpenBlade.Tray.Tests/WinUiShellContractTests.cs
  - CHANGELOG.md
---

## Decided
Nightly run 46324155631 failed the translator fresh-process archive check because main-telemetry-battery-report-details.png was captured unscrolled: the feature route expanded BatteryHistorySection and BatteryHistoryDetails and called StartBringIntoView in the same pass, so the request was resolved against the pre-expansion extent in some processes. Snapshot routes now record their target through BringLocalizationSnapshotSectionIntoView (profiles applications, battery report, cooling pad, SnapTap and one-shot keyboard). Before the main window capture the harness re-requests that scroll after layout, waits again, and VerifyLocalizationSnapshotScroll requires the section top within 1 DIP of the scrolling page top, or the page pinned at its end. A wrong frame now fails with the measured offset instead of producing different archive bytes. Shipped builds keep the original StartBringIntoView in #else branches.

## Tried and ruled out
Longer fixed delays before capture: the request itself was lost, and two-frame stabilization already passes on a consistently wrong frame. The same local fresh-process runs showed a separate flake in main-labs.png: four rounded-corner pixels of the selected Labs navigation item rendered 247 gray in one process and 255 white in the other. That is a rasterization difference for LocalizationSnapshotPixelCanonicalizer, not a scroll problem, and the Labs route has no scroll target.

## Watch out
The fresh-process contract needs the three CI restores first (solution, Tray with OpenBladeLocalizationPreview=true, Installer.UI.Tests); without them the installer 'install' snapshot render fails before any Tray page. Route a new snapshot scroll through the shared helper rather than calling StartBringIntoView directly; the shell contract test checks the known routes.
