---
title: Trace RZ09-0409 wired Chroma and the candidate active getter
author: Jack
date: 2026-12-02
branch: fix/rz09-0409-compatibility-warning
---

## Decided
RZ09-0409 (1532:0276) product 630 Synapse sources establish legacy 03/0A keyboard effect selection and 03/0B host frame rows. The current product middleware manifest matches SHA-256 E8D0C08305BA433112BB778C5D5D2833D26F5DBB1FB59A76C403AB8DE2FCC910. Rechecked all seven previously pinned JavaScript assets. Razer's lighting-engine DeviceManifest_630_0.json (SHA-256 BF643510DFD4EDAAAC505FDEB63A3588122F644045DA17D64F4DFE73D48CD808) selects interface 2 and rzDevice25LedMatrixSkipSetEffect for its wired engine path. The exact USB descriptor in the public OpenRazer issue 1574 trace establishes 0276. It contains eleven sequences of 03/0B rows 0 through 5 followed by 03/0A Custom activation, with no captured reply for those two operations. This establishes observed host frame traffic, while visible effect and restoration remain unverified by that capture.

## Tried and ruled out
The shared rzDevice25.7fc62fb8a269279f7b9e.js includes getChromaEffect and getChromaEffectCommon, implemented by Ht at UTF-16 offset 81185 and dispatched as 0F/82. In 6737.71d0d0b36aad77ffb446.js at offset 1625131 the only located caller is guarded by useBle; the branch used over USB derives settings from cached quickEffects. Product 630 DeviceInfo declares the wired system at interface 2 and no Bluetooth ID. The public trace contains no 0F/82 and no 03/82 data. The exact signed PID0276Drv v0.1.1.0 NSIS inventory declares Windows drivers and installation files, with no separately attributable keyboard firmware member. Shared signed BladeNative 1.0.10.1 has no keyboard-effect export in its 22-entry export table.

## Watch out
The adjacent CH580 RZ09-0421 (028A), DI780 RZ09-0423 (028B), PI480 RZ09-0427 (028C), and older RZ09-0301 (0245) firmware establish active-bank 0F/82; use these as comparators and do not assume their receiver implements the same request on 0276. The shared Synapse getter declares length 80 by default; the adjacent reviewed contracts use a 12-byte query, so citing the opcode alone does not establish the 0276 payload. VinaFix attachment 217936 is an 8 MiB CH570 RZ09-0409CEC3 repair lead, described by the poster as EC and by the site as SPI flash, posted SHA-256 25091FD9BFFEA815726092BCFC3EF4D40D9200204000084EA9C3BD7FA81A70F3. Direct public access returned HTTP 403. Neither its bytes nor its connection to the keyboard MCU was established. The exact OpenRazer author reported supported keyboard effect writes on one laptop; that observation supplies no independent active-state getter or restoration.
