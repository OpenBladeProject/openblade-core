---
title: Standard EDID detailed timings feed the refresh filter and target mode
author: Jack
date: 2026-12-03
branch: fix/edid-detailed-timing-descriptors
cost: { minutes: 8, tokens: 154383 }
touches:
  - CHANGELOG.md
  - Directory.Build.props
  - src/OpenBlade.Display/EdidDetailedTimingParser.cs
  - tests/OpenBlade.Display.Tests/EdidDetailedTimingParserTests.cs
  - src/OpenBlade.Display/WindowsDisplaySettingsController.cs
  - tests/OpenBlade.Display.Tests/WindowsDisplayRefreshMutationTests.cs
---

## Decided
PR #1044 (issue #1038, RZ09-0370): EdidDetailedTimingParser now reads base-block DTDs (offsets 54/72/90/108) and CTA-861 extension DTDs (from byte 2's offset, stopping at the first zero pixel clock). Zero pixel clock = display descriptor, skipped; interlaced (byte 17 bit 7) skipped; Hz uses the same rounding and 20-1000 range as Type 7. The visibility filter is unchanged, with no fallback to all driver rates.
DTD timings also feed FindFixedTargetMode and Dynamic selection, so refresh changes submit the exact descriptor timing. That follows the PR #886 rule: the RZ09-0581 rejected an omitted target mode with error 87.

## Tried and ruled out
Restricting explicit target timings to DisplayID Type 7 (a Source field on EdidDetailedTiming). Dropped because it contradicts the PR #886 decision and has no device reason; a DTD carries the same exact pixel clock and totals.

## Watch out
Driver DisplayFrequency is an integer from EnumDisplaySettings; a 59.94 Hz descriptor rounds to 60 and would not match a driver that lists only 59. Not seen yet; no reporter EDID was available. Git Bash `sed -i` rewrites CRLF files as LF here; normalize with perl and count CR/LF bytes, since grep -c on \r is unreliable.
