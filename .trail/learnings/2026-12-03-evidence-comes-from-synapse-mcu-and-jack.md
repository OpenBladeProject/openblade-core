---
title: "Evidence comes from Synapse, MCU and BIOS files, not captures; #1038 RZ09-0370 triage"
author: Jack
date: 2026-12-03
branch: docs/evidence-sources-without-captures
cost: { minutes: 16, tokens: 231152 }
touches:
  - build/benchmarks/TelemetryProjection/README.md
  - docs/battery-saver-low-fan-validation.md
  - docs/blade16-amd-regional-lighting.md
  - docs/blade16-regional-lighting.md
  - docs/blade18-fn-decoder.md
  - docs/blade18-observer-evidence.md
  - docs/blade18-source-feature-recovery.md
  - docs/blade18-spatial-lighting.md
  - docs/cooling-pad.md
  - docs/cpu-validation-tools.md
---

## Decided
- From 2026-12-03 the maintainer ruled that hardware semantics come only from the exact model's Synapse files, MCU firmware and BIOS images. USB/HID traffic recordings (USBPcap, Synapse Observer bundles) are not evidence; PR #1042 rewrote AGENTS.md, the support form, READMEs and 74 guides accordingly. Code, the OpenBlade.Capture tool, evidence/legacy-captures and the lighting oracle were left for later PRs.
- #1038 (RZ09-0370, product 624) re-triaged from the pinned records: Synapse main.c661207b gives Fixed fans Balanced 3300-5400 step 100 on AC with hasAdapterWattageLevel; maximumFans=false, so "Max Fans" is not a 0370 control and 5400 is the top. Lighting class rzDevice25LedMatrixBladeWattage uses 03/0A plus 03/0B frames with no matrix getter, and the reviewed BIOS 1.08_v3 package holds no keyboard MCU, so Static/Breathing stay unadmitted.
## Tried and ruled out
- Basing 0370 frame lighting on the reporter's Observer recording (6x16 frames, ~17 fps): no longer admissible evidence. The route is a static review of the keyboard controller code inside the PI410 BIOS/EC image, like the RZ09-0330 bios-ec-lighting record.
## Watch out
- Help add support still opens the synapse-observer repo (UnsupportedLaptopReport.SupportGuideUri) and two tray strings still say "captured"; the issue form no longer accepts Observer ZIPs, so the app and form disagree until a code PR lands.
- Docs keep literal names that exist in code (evidence/legacy-captures, OpenBlade.Capture, Capture-LocalizationSnapshots.ps1, openblade-captures in provenance). Published CHANGELOG sections must not be reworded.
