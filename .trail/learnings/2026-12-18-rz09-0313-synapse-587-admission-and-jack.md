---
title: RZ09-0313 Synapse 587 admission and evidence generation
author: Jack
date: 2026-12-18
branch: feat/rz09-0313-admission
cost: { minutes: 5, tokens: 10867 }
touches:
  - AGENTS.md
  - README.md
  - README.ru-RU.md
  - README.zh-CN.md
  - docs/experimental-blade-support.md
  - docs/fan-stop-model-coverage.md
  - docs/ru-RU/experimental-blade-support.md
  - docs/source-reviewed-blade-models.md
  - docs/source-reviewed-lighting.md
  - docs/source-reviewed-thermal-967.md
---

## Decided
- RZ09-0313 (1532:024B, Synapse 587) is admitted with the RZ09-0301 thermal flags (Balanced/Custom on AC, no turbo, silent, balancedDc or battery protection) but CPU levels 0-2 only: the 587 UI calls the performance page with isCpuGpuToggle and never sets isCPUBoost, so the max-3 AVAILABLE_CUSTOM_MODE table is unreachable.
- Lighting is the intent-only 03/0A path (as RZ09-0406), from 587s own catalog plus LED-matrix modules normalized-identical to 633. MCU 0F lighting stays with 0x0245 only: no RZ09-0313 keyboard MCU image exists.
- CustomGpuWattageLevels0To2 evidence now covers 0x0245 and 0x024B (same Wattage module).
- Evidence and ledger entries were generated with a node script that relocates 633 excerpts into 587 files and round-trips the ledgers with JSON.stringify(_, null, 2) plus CRLF; all ledgers round-trip byte-identically.

## Tried and ruled out
- Copying 581 features: 587 differs (edition [0], panel SHP14D4, Custom toggle UI, 7 matrix entries, no MCU image).
- OpenBladeNativeDevelopmentBuild=false builds pass but Protocol tests then fail by the hundreds with NativeComponentException category 107 when obj/native/Debug holds a stale payload.

## Watch out
- Native payload: build it from PowerShell (bash drops ProgramFiles(x86), so vswhere is not found) with RUSTUP_HOME/CARGO_HOME pointing at C:\tmp\openblade-rust-1.99.1 and its cargo\bin on PATH; then build the solution with OpenBladeNativeDevelopmentBuild=false.
- Git Bash sed -i strips CR from CRLF files; use sed -b or perl -pi.
- complete-lighting-pass proof hashes are of the CRLF working-copy bytes.
- IntentOnlyKeyboardEffectTests evidence-path regex was widened from 2026-12-0\d to 2026-12-\d{2}.
- DriverCatalogApplicability.json gained RZ09-0313 locally; the upstream blade-driver-catalog ledger still needs the same entries.
