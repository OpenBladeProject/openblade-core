---
title: UnSynapsed compared with OpenBlade laptop controls
author: Jack
date: 2026-12-22
branch: claude/charming-rubin-7ed92a
cost: { minutes: 3, tokens: 270573 }
---

## Decided
- Compared remesis/UnSynapsed at commit 438ef52 (2026-12-22, release 0.1.0) with OpenBlade by reading source only. Nothing was run on hardware. No OpenBlade code changed and the user has not chosen a follow-up.
- UnSynapsed has a real Blade backend for 41 PIDs, in src/catalog/system/cooling.rs, system.rs and system/panel.rs, with tables in devices/cooling.tsv and devices/fan-curves.tsv.
- OpenBlade is ahead on fan curves, HyperBoost start, Max Fans on, CPU Boost, GPU offsets, undervolting and service-owned background control.
- Leads found there that OpenBlade lacks: GPU mode switch (0D/89 read, 0D/09 write, capability reads 0D/8A and 0D/8B), dual-mode panel switch (0D/8E, 0D/0E, capability 0D/8F), one-time full charge on 02B6, 02B7 and 02B8, and 16 extra PIDs. These are leads only; each needs exact-model vendor review.

## Tried and ruled out
- Reddit is blocked in the built-in browser, so the post itself was not read. The GitHub repo was used instead.
- Searching OpenBlade src for Optimus, MUX, dedicated GPU mode and native resolution found no implementation. Rz090528GpuModeMatrixCommand is about GPU offsets across performance modes, not graphics switching.
- Touchpad switching is not a gap; OpenBlade has WindowsTouchpadController.

## Watch out
- The UnSynapsed guide documents physical tests only for two Naga mice and a dock. PRs 8 and 9 were read-only checks on 029F. Do not treat its commands as hardware evidence.
- Its curves cover only 02C5, 02C6, 02C7, 02E0 and 02E1. Curves stopping after sleep, and manual speed persisting after a forced kill, are inferences from code, not observed.
- Only RZ09-0581 and RZ09-0528 are physically validated in OpenBlade, so avoid overclaiming in comparisons.
