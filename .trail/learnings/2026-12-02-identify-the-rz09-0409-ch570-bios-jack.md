---
title: Identify the RZ09-0409 CH570 BIOS package payloads
author: Jack
date: 2026-12-02
branch: fix/rz09-0409-compatibility-warning
touches:
  - docs/source-reviewed-blades-issue-949.md
---

## Decided
For RZ09-0409 issue 1032, inspect the signed CH570 BIOS 2.02 carrier offline. Its manifest lists the three exact model SSIDs. The included script declares one host BIOS payload and one Intel ME update. Document the carrier and both payload hashes in docs/source-reviewed-blades-issue-949.md.

## Tried and ruled out
A PE overlay inspected with 7-Zip 26.06 resolves to NSIS. Each torden.ini case leaves the embedded-controller version and update fields blank. UEFIExtract A76 recognized the descriptor, ME and BIOS regions. HidKeyboardDxe is a host driver. The pinned Synapse product 630 manifest declares two Windows resources.

## Watch out
The inspection did not identify an independently attributable keyboard MCU or EC binary. Unidentified embedded content remains possible. The package evidence gives no live readback for a keyboard effect and does not locate the failed fan request.
