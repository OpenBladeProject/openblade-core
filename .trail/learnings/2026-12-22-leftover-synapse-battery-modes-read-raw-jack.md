---
title: "Leftover Synapse battery modes: read raw 3 and 6 on every source-reviewed model"
author: Jack
date: 2026-12-22
branch: fix/rz09-0313-custom-from-battery
---

## Decided
Every source-reviewed Synapse module defines raw 3 as BatterySaver_Ultrabook_LowPowerMode, and cleanUpDevice writes raw 6 when Synapse exits on battery. OpenBlade reads both on every source-reviewed model without offering them (029F/029D keep raw 6 as their own DC Balanced on battery). Custom enters straight from them on external power, because Synapse writes mode 4 per fan without reading or leaving the current mode. Battery still refuses Custom. PR #1102 did most models; PR #1105 did 024B, 0255, 02A0 and raw 3 on 029F/029D, and removed the per-model list.

## Tried and ruled out
Listing the unread models as changelog exceptions. A reviewer showed that 0255 and 02A0 were stuck in the same way, so reading the modes everywhere was both smaller and right.

## Watch out
Raw 3 or 6 with the manual-fan flag set, after Synapse was killed rather than closed, is still refused on some models; that was left as is. 029D needs an echoed 0D/02 acknowledgement, so a fake laptop must set EchoThermalAck or every setter fails with "did not match the command contract". Product 587's and 672's Synapse files are not in the fn-layer source folder; the evidence file lists each URL and hash.
