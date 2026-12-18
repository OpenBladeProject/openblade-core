---
title: RZ09-0313 admission identity (issue 1081)
author: Jack
date: 2026-12-18
branch: feat/rz09-0313-admission
cost: { minutes: 3, tokens: 170391 }
---

## Decided
- Issue 1081 (Blade 15 Advanced Late 2019) is admitted as model RZ09-0313, USB 1532:024B, Synapse product 587 ("Charlotte4", editionId [0] only). The owner SKU RZ09-03137 is diagnostic only.
- The exact BIOS-registry SystemProductName from the owner identity report is "Blade 15 Advanced Model - Late 2019" (BIOS 1.05, EC 1.00, RTX 2070 Max-Q). It has no model-number suffix.
- The closest admitted sibling is RZ09-0301 (product 581 "Charlotte3", 1532:0245). Nothing carries over from 581 unless the 587 sources establish it.
- Work is split into two slices: the Synapse 587 review plus code, and a separate BIOS/EC/MCU record at evidence/source-reviewed-blades/2026-12-17-rz09-0313-bios-firmware.json.

## Tried and ruled out
- The issue's Synapse Observer ZIP is HID traffic, so it is not an evidence source. It was not used.

## Watch out
- Synapse product IDs equal the decimal USB PID (0x024B = 587).
- Identity report ZIPs from issues only show the expected/actual SystemProductName in hostIdentityFailure. That is enough for the literal product name.
