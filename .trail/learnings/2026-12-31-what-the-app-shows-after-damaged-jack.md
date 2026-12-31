---
title: What the app shows after damaged data was set aside
author: Jack
date: 2026-12-31
branch: feat/set-aside-page
---

## Decided
- The set-aside hold is controlsOffReason 13 (RecordsSetAside). Only a managed Service sends it, and the user ends it with applySettingsAfterSetAside.
- The two actions exist once, inside the Dashboard's controls-off InfoBar. Every other place shows the shared reason text, which names the Dashboard.
- MainViewModel.SetAside.cs replaces the shared operation texts, because "OpenBlade saved the change" is wrong for these two requests.

## Watch out
- GetStatus() projects live values over the stored status, and PublishStatusUpdate compares against GetStatus(). A projected field that changes alone is not published unless `previous` reads it from the stored status (see ControlsOffReason and SetAside_ItsEndAloneIsPublished).
- HyperBoost is left by choosing a performance mode on the Laptop page. The Dashboard does not show Laptop performance by default.
- MainWindow command buttons in a horizontal StackPanel do not wrap at large text sizes. Use a Grid with a star column.
