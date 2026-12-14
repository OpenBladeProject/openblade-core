---
title: Keep title-bar search in current WinUI README previews
author: Jack
date: 2026-12-14
branch: docs/readme-showcase
touches:
  - docs/images/openblade-dashboard.png
  - docs/images/openblade-lighting.png
  - docs/images/openblade-showcase.webp
---

## Decided
Keep the global search field and Ctrl+K hint visible in both README previews. Scale the corner treatment with the window: a 4 px radius on each 422 px-wide preview inside the 960 × 419 layout. The banner is a 2× WebP export.

## Tried and ruled out
The old screenshot crop removed the title bar; the 14 px corner radius exaggerated the window rounding. Use the current Tray localization preview on an isolated desktop instead of the installed app. The default home capture is empty; populate the dashboard and use a lighting status fixture.

## Watch out
For this artwork the temporary offline harness used dark mode, 864 px window width, heights 859/840, the dashboard reorder fixture, battery sample readings from the prior README, and rz0301-hybrid-lighting-static. Export unquantized pixels of the stable frame for artwork: the test palette collapses dark card borders. No harness or runtime changes ship. Example readings are not hardware evidence.
