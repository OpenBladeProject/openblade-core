---
title: "Admit fifteen source-reviewed laptops from Synapse, BIOS and EC files"
author: Jack
date: 2026-12-22
branch: feat/more-source-reviewed-models
---

## Decided
- PR 1102 admits 15 laptops missing compared with UnSynapsed. Razer Book 13 (026A) stays out because OpenBlade covers Blade laptops only.
- RZ09-0238 (0233, 0240) uses Balanced 4000-5000 and Gaming 4500-5000. Synapse lists 5700, but EC 1.03 clamps manual targets to 5000 in every record.
- The Mercury White 0240 belongs to RZ09-0238: Razer support answer 2572 lists it as a finish of RZ09-0238x. Admit 0233 and 0240 together, because they share the number.
- The Stealth models leave out Battery Saver (raw 3): OpenBlade could enter it on battery and not leave it.
- Product 569's "Creator" writes raw 1, so it is admitted as Gaming.
- Wave is a flag per row. One-zone keyboards list no Wave and are refused before the write.

## Tried and ruled out
- Fetching only the files named in a Synapse product's index: lazy webpack chunks are missing. Follow the JS chunk map; names that return 404 are not served by Razer.
- Taking a model name from the SMBIOS default in a BIOS image: on 0259 a DMI update writes the real name at boot.
- GPU mode and panel mode setters: the set commands are known, but nothing shows how to recover from a dark screen, so PR 1100 is read only.

## Watch out
- Service status carries only the model number, so a lookup by number returns nothing for RZ09-0238. A fix needs the USB product in status and an IPC bump.
- The two 0239 updaters have extra bytes after the signature and fail Authenticode as downloaded.
- blade-driver-catalog's applicability.json still needs these 15 profiles plus RZ09-0313.
- "Validate PR version" uses the base SHA stored in the event. After main moves, change the base away and back, then edit the PR body so a new event fires.
- A test that waits for a lighting state and then reads its observation at once is racy: the state is published before the observation is recorded.
