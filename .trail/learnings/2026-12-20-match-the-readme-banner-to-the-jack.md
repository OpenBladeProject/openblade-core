---
title: Match the README banner to the website Spotlight gallery
author: Jack
date: 2026-12-20
branch: docs/readme-spotlight
touches:
  - README.md
  - README.ru-RU.md
  - README.zh-CN.md
  - docs/images/openblade-showcase.webp
---

## Decided
The shared README banner now links to the matching language at openblade.sh/#features. This is the static counterpart of the draggable gallery. Keep the existing download, releases and full screenshot links separate. Trail's keyword matches on the new image anchors do not indicate a change to those links.

## Tried and ruled out
Equal side-by-side windows gave the Dashboard less room. For this three-screen composition, show the Telemetry title and chart on the left and the Lighting controls on the right. Swapping sides obscured the colorful controls. The smaller lockup leaves the Dashboard search bar visible.

## Watch out
To reproduce, use openblade-docs 2bf887d7 site/assets (onyx.webp and dashboard, telemetry and lighting PNGs) and openblade-branding 41b33952 horizontal light SVG. On a 960 x 420 CSS stage, center the 352px lockup at y=7 and 471px windows at y=119. Use the site spotlight transform with perspective 860px, horizontal shift +/-62%, down 27px, Y rotation +/-23deg, Z rotation +/-2.6deg, scale .855 and brightness .83 for the side windows. Render at 3x and export 1920 x 840 WebP at quality 94. Check each localized link and the narrow layout.
