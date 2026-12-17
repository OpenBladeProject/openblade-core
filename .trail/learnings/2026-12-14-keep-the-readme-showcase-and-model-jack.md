---
title: Keep the README showcase and model lookup aligned across languages
author: Jack
date: 2026-12-14
branch: docs/readme-showcase
touches:
  - README.md
  - README.ru-RU.md
  - README.zh-CN.md
  - docs/images/download.ru-RU.svg
  - docs/images/download.svg
  - docs/images/download.zh-CN.svg
  - docs/images/openblade-showcase.webp
---

## Decided
The English, Simplified Chinese and Russian READMEs share one banner and show everyday uses before the expandable model list. The banner places the branding repo's horizontal light lockup above the two docs/images screenshots at 1920 × 820. Keep full-size screenshot links in the prose and translated download labels with alt text.

## Tried and ruled out
Overlapping the windows hid the Lighting title. Side-by-side previews keep both recognizable. The direct latest/download/OpenBlade-Setup.exe link and the three openblade.sh guide URLs responded successfully; keep the release page in the installation steps too.

## Watch out
ReadmeHardwareSupport.Tests.ps1 expects one newest-first, two-column table with literal model numbers. Leave blank lines around the Markdown in details, check all three translations and update their summary counts when adding a model. Trail matches on feature descriptions and numbered setup steps here are prose, not changes to model capabilities, catalog order or build configuration.
