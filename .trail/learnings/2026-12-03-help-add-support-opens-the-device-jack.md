---
title: Help add support opens the device-support form; capture wording removed from tray
author: Jack
date: 2026-12-03
branch: fix/tray-support-request-form
cost: { minutes: 10, tokens: 150202 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - src/OpenBlade.Tray.Core/MainViewModel.cs
  - src/OpenBlade.Tray.Core/Properties/Resources.qps-ploc.resx
  - src/OpenBlade.Tray.Core/Properties/Resources.resx
  - src/OpenBlade.Tray.Core/Properties/Resources.ru-RU.resx
  - src/OpenBlade.Tray.Core/Properties/Resources.zh-CN.resx
  - src/OpenBlade.Tray.Core/ThxAudioViewModel.Profiles.cs
  - src/OpenBlade.Tray.Core/UnsupportedLaptopReport.cs
  - src/OpenBlade.Tray/MainWindow.xaml.cs
---

## Decided
- PR #1043: UnsupportedLaptopReport.SupportGuideUri now opens issues/new?template=device-support.yml. The three unsupported-laptop messages say to attach the saved identity report.
- THX button "Capture current audio settings" became "Load current audio settings", not "Save": CaptureAudioProfileAsync only reads current settings into the profile draft, and the follow-up message already says "Save the profile to keep them". Its three Tray.Core messages moved to "load" so button and instructions agree. ru/zh labels (Считать / 获取) already meant read/get, so only keys changed.
- Code identifiers (CaptureAudioProfileAsync, MainWindow_ThxAudioCaptureProfile) and the developer Capture CLI text were kept.

## Watch out
- Git Bash `sed -i` rewrites CRLF files as LF; use `sed -b -i` or run unix2dos afterwards, then check `git ls-files --eol`.
- Tray.Core resx keys are the English sentence, so a wording change renames the key in en, ru-RU and zh-CN; run build/Update-LocalizationResources.ps1 for qps-ploc.
