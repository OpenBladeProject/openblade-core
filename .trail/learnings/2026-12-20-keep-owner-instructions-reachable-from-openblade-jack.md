---
title: Keep owner instructions reachable from OpenBlade and the website
author: Jack
date: 2026-12-20
branch: docs/blade-owner-guide
touches:
  - README.md
  - README.ru-RU.md
  - README.zh-CN.md
  - docs/README.md
  - docs/application-profiles.md
  - docs/build-install-and-nightly.md
  - docs/experimental-blade-support.md
  - docs/keyboard-lighting-file-format.md
  - docs/ru-RU/README.md
  - docs/ru-RU/build-install-and-nightly.md
---

## Decided
The owner guide lives in docs/README.md with mirrored six-topic anchors in docs/ru-RU/README.md and docs/zh-CN/README.md. Link directly to these files from the product README and website. Keep the exact UI labels and next steps in the guide and detailed references in topic files.
## Tried and ruled out
A link from the product README to the marketing homepage sends readers back to the download instead of instructions. A directory listing hides the guide under engineering notes.
## Watch out
Check labels against both WinUI Resources.resw and Tray.Core Resources.resx. The source-reviewed support table omits the two physically validated Blade 16 models. Some keyboards only allow brightness changes.
