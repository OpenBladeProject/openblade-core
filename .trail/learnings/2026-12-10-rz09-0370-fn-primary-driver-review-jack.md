---
title: "RZ09-0370 Fn primary: driver review done, report geometry is the blocker"
author: Jack
date: 2026-12-10
branch: docs/rz09-0370-control-gaps
cost: { minutes: 6, tokens: 3527 }
touches:
  - evidence/source-reviewed-blades/2026-12-09-rz09-0370-function-key-primary.json
  - ".trail/learnings/2026-12-10-rz09-0370-fn-primary-pid0270-driver-jack.md"
  - docs/experimental-blade-support.md
---

Supersedes the Watch out section of 2026-12-10-rz09-0370-fn-primary-pid0270-driver-jack.md, which went stale when PR #1060 finished.

## Decided
The PID 0270 driver review is done, not pending. The Microsoft Update Catalog CAB was expanded with Windows expand.exe. RzDev_0270.sys 1.0.0.71 was read statically: it is the generic INF-configured .71 filter with no model-specific Razer key report parser or length. SignTool verify /o 2:10.0.26100.0 passes for each INF and the SYS. The manifest evidence/source-reviewed-blades/2026-12-09-rz09-0370-function-key-primary.json records all of this, and its reportGeometry.sourcesChecked now also lists the missing separate EC image (docs/fan-stop-blade14-missing-ec-evidence.md).

## Tried and ruled out
Extractor approval is no longer an open question. The user approved downloading vendor sources, and expand.exe was used for data-only decoding of the CAB into scratch outside Git. The PID0270Drv NSIS carrier was re-hashed but not decoded; the CAB supplies the current-policy filter set, so decoding the carrier would not change the geometry blocker.

## Watch out
The only remaining blocker for the Fn-primary choice on 0370 is the report-4 geometry: its length and which interface carries it. The next sources are an owner diagnostics export listing the PID 0270 HID collections (the hid-descriptors.json export in PR #1066), a trace of the 1.0.0.71 SnapTap callback ABI, and an RzCommon applicability review. The 6737 offset for the functionLighting.functionKey gate is 1714847; 1714727 is the useFunctionKeySwap primaryKey branch.
