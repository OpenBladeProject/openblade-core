---
title: "RZ09-0370 issue 1038: Maximum fans and Fn primary are model limits"
author: Jack
date: 2026-12-09
branch: docs/rz09-0370-control-gaps
cost: { minutes: 8, tokens: 181227 }
touches:
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/zh-CN/experimental-blade-support.md
---

## Decided
- Issue #1038 (RZ09-0370, 1532:0270): "cannot set Max Fans" is not a bug. Synapse 624 has no Maximum Fans switch; its top is Manual 5400 RPM in Balanced, which OpenBlade already offers as Fixed 3300-5400 in Balanced on full-power AC. Custom stays Automatic because product 624 sets customManualFeatureExplicitlyEnabled false (issue-967 older-models evidence) and the exact map in ExperimentalBladePort.Fans.cs lists only Balanced.
- The Synapse "Function Key Primary" radio on 0370 is a host remap through Driver mode, with no firmware toggle. Recorded as not established in docs (PR #1056). Admitting it needs an exact-model keyboard driver, Fn grammar and install review like RZ09-0484, not 02/06.
- Display color profile is model-independent: OpenBlade lists the ICC profiles Windows associates with the panel.

## Tried and ruled out
- Reading the reporter's Synapse Observer ZIP for command semantics: not an evidence source. Use it only for identity (product name, PID, BIOS, SKU).

## Watch out
- docs/experimental-blade-support.md has two identical "Fixed speeds and curves follow the [per-preset fan review]" lines (2024/2025 section and 2021/2022 section). A regex insert after that line lands twice.
- trail check flags the 0370 table row on keyword matches (full power, Balanced curve limit). They are false positives for wording-only changes.
