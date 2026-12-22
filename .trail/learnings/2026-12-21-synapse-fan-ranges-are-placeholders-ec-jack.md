---
title: Synapse fan ranges are placeholders; EC limits set the minimum
author: Jack
date: 2026-12-21
branch: fix/firmware-fan-minimums
cost: { minutes: 17, tokens: 398048 }
touches:
  - Directory.Build.props
  - docs/blade18-observer-evidence.md
  - docs/blade18-source-feature-recovery.md
  - docs/experimental-blade-reference.md
  - docs/experimental-blade-support.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-thermal-967.md
  - docs/zh-CN/experimental-blade-support.md
  - src/OpenBlade.Protocol/ExperimentalBladePort.Fans.cs
  - tests/OpenBlade.Protocol.Tests/Blade18FixedFanTests.cs
---

## Decided
- A Blade 18 2025 (RZ09-0529) report of a 3400 RPM manual minimum came from OpenBlade, not firmware. The dynamic fan envelopes intersected Synapse's declared per-preset numbers with fresh 0D/83 metadata, but Synapse uses those numbers only as placeholders and replaces them with 0D/83 at startup.
- Envelopes now also cover the exact model's EC factory limits: minimum and maximum from the thermal table extension (+0x21/+0x26 on NDS32 images, +4/+9 on the RISC-V PI4110 and PI480 images), loaded to 80555/8055A and exposed at bank 0 DC/DE/DF. Changed: 0529, 0510, 0509, 0530, 0427 Silent, 0421 Silent and 0484 Silent. Offsets, hashes and values are in evidence/source-reviewed-blades/2026-12-21-ec-fan-limits.json.
- Existing maximums stay so saved settings remain valid. The shared 2000 RPM floor stays even though 0529 firmware reports 1600.
## Tried and ruled out
- Treating disagreement between Synapse middleware and UI ranges as a reason to intersect them. Both are placeholders, so the intersection is stricter than the laptop.
- Assuming one EC range per model family. 0421 and 0423 Balanced match Synapse exactly, while 0509 Balanced (2200-3800) barely overlapped the old 3700-5300.
- Applying the NDS32 table offsets to the RISC-V images. They gave plausible but wrong limits for 0530 (3000 instead of 2300) and 0427 Balanced (3000 instead of 3300); four agreeing table copies did not reveal it. Trace the loader in each image.
## Watch out
- 0287, 0314, 0313, 0301, 0300, 0351, 0369, 0370, 0409, 0406, 0328 and 0508 have no reviewed EC image, so their minimums may also be too high. A diagnostics export after a manual fan change records MinimumRpm/DefaultRpm/MaximumRpm from 0D/83 and settles it per model.
- The editor shows the reviewed envelope, not the observed firmware range, so 0509 Balanced offers up to 5300 while firmware stops at 3800.
- For local tests after a version bump, build with -p:OpenBladeVersion=<previous> to match the prebuilt FFI provenance instead of editing it.
- Widening a preset's envelope also changes startup. `SupportsPresetRangedManualFans` now accepts more fixed-speed and preset pairs, so 02A0 applies a stored Silent choice at startup instead of deferring it, as 028B already did.
