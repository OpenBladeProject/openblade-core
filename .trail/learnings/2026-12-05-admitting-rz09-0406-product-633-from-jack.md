---
title: Admitting RZ09-0406 (product 633) from product 630 equivalence
author: Jack
date: 2026-12-05
branch: feat/rz09-0406-support
cost: { minutes: 30, tokens: 204664 }
touches:
  - AGENTS.md
  - CHANGELOG.md
  - Directory.Build.props
  - README.md
  - README.ru-RU.md
  - README.zh-CN.md
  - docs/experimental-blade-support.md
  - docs/fan-stop-model-coverage.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-blade-models.md
---

## Decided
- RZ09-0406 (Blade 17 Mid 2021) is USB 1532:0279 = Synapse product 633 (Dana17-7). Exact DMI product is "Blade 17 (Mid 2021) - RZ09-0406" (linuxhw has three reports). OpenRazer calls 0x0279 "Blade 17 Pro Mid 2021"; treat that as PID corroboration only.
- Product 633's rzDevice25, 6737, LedMatrix, LedMatrixBlade and Wattage modules are identical to product 630 (RZ09-0409) after normalizing UUIDs, 40-hex release IDs, the webpack namespace, chunk names and 20-hex chunk hashes. Admission mirrors 0409: Balanced raw 0 / Custom raw 4, CPU 0-3 incl Boost, GPU 0-2, Balanced-only dynamic fans (633's own 2300-4300), brightness + logo Off/Static/Breathing, ordinary thermal on unclassified external power.

## Tried and ruled out
- Relocating the 949 manifest's product-specific main excerpts (product binding, fan bounds, CPU Boost UI right-panel) into 633: they differ by design. Replace them with own-model deviceExcerpts instead.

## Watch out
- Relocation by regex must wildcard the webpack namespace (_anne_<codename>_mw) and $-prefixed minified names; \b does not match before $.
- Catalog order: commit+push the core RazerBladeModelCatalog.cs change first, pin that commit in blade-driver-catalog (fixture content is the LF git blob), then copy catalog/applicability.json back into OpenBlade.Tray.Tests as CRLF.
- Under full-solution parallel load, WindowsCpuTemperatureReaderTests and NamedPipeControlServerTests.Subscribe_RejectedClientDoesNotAcquireLease can fail on timing; they pass alone.
