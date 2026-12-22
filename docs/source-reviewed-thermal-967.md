# Source-reviewed performance and fan coverage

The issue [#967](https://github.com/OpenBladeProject/openblade-core/issues/967)
review covers all supported profiles. It adds exact-model manual fan controls,
Creator on RZ09-0328 and Maximum Power on RZ09-0530. Source review and physical
validation remain separate.

## Dynamic fan ranges

These bounds start from each model's pinned Synapse middleware and UI definitions.
Where the exact EC image is reviewed, they also cover its
[factory fan limits](#factory-fan-limits).
Every target write on these dynamic-range backends also requires fresh
current-preset firmware metadata. All
ranges use 100-RPM steps. Fixed speed and host curves share the same typed targets
on the listed AC presets.

| Models | AC preset and RPM range |
| --- | --- |
| RZ09-0287, RZ09-0314 | Balanced 3700–5200 |
| RZ09-0301, RZ09-0313, RZ09-03135, RZ09-0330, RZ09-0367 | Balanced 3700–5300 |
| RZ09-0300 | Balanced 3500–5500; Gaming/Creator 3900–5500 |
| RZ09-0351 | Balanced/Gaming/Creator 3600–5200 |
| RZ09-0369 | Balanced/Gaming/Creator 4200–5400 |
| RZ09-0328 | Balanced 4300–5500; Performance/Creator 4900–5500 |
| RZ09-0370 | Balanced 3300–5400 |
| RZ09-0406, RZ09-0329, RZ09-0368 | Balanced 2300–4300 |
| RZ09-0409 | Balanced 3400–5200 |
| RZ09-0238 | Balanced 4000–5000; Gaming 4500–5000 ([EC limit](source-reviewed-rz09-0238-0233.md)) |
| RZ09-0270 | Balanced 3700–5300; Gaming 4000–5300 |
| RZ09-0288 | Balanced 3700–5300; Gaming/Creator 4000–5300 |
| RZ09-0281 | Balanced/Gaming 2200–5300 |
| RZ09-0310, RZ09-03102, RZ09-0327 | Balanced/Gaming 2500–5500 |
| RZ09-0410 | Balanced 4200–5400; Gaming/Creator 4800–5400 |
| RZ09-0485 | Balanced/Silent 3400–5200 |
| RZ09-0427 | Balanced 3300–5400; Silent 3000–5400 |
| RZ09-0421 | Balanced 3400–5200; Silent 2400–5200 |
| RZ09-0423 | Balanced/Silent 2200–3800 |
| RZ09-0508 | Balanced/Turbo 2000–5400; Silent 2200–3800 |
| RZ09-0510 | Balanced 2000–5200; Silent 2000–4800; Turbo 2000–5400 |
| RZ09-0509 | Balanced/Silent 2200–5300; Turbo 2900–5400 |
| RZ09-0530 | Balanced/Silent/Maximum Power/Custom 2300–5500 |
| RZ09-0529 | Balanced 2000–5200; Silent 2000–4600; Turbo/Maximum Power 2000–5400; Custom 2000–5300 |
| RZ09-0582 | Balanced 3400–5200; Silent 3400–3800; Turbo/Maximum Power 3300–5400; Custom 4000–5300 |

RZ09-0328 retains the existing
Performance name for its Gaming wire preset, preserving saved settings. Its
upstream-reviewed Silent and Custom performance controls retain their scope.

RZ09-0530, RZ09-0529 and RZ09-0582 additionally admit fixed targets in Battery Balanced,
using 2300–5500, 2000–5200 and 3400–5200 RPM respectively, intersected with fresh metadata. Battery Saver remains
Automatic; battery curves remain unavailable. The other table entries require
confirmed sufficient external power for manual targets.

### Factory fan limits

Synapse's per-preset numbers are placeholders. At startup every reviewed build
selects each preset, reads `0D/83`, and replaces the placeholder minimum, default
and maximum with the reply. The placeholders also disagree with each other: the
RZ09-0529 middleware and UI list different ranges. Before 0.87.1, OpenBlade
intersected both with the firmware range, so a placeholder could raise the
minimum above what the laptop accepts.

The EC loads these limits from the active thermal table, clamps manual targets to
them, and exposes them in bank 0 at `DC` (minimum), `DE` (default) and `DF`
(maximum). Factory tables give:

| Model / EC | Factory minimum–maximum RPM by preset |
| --- | --- |
| RZ09-0529 / KI8110 1.06 | All presets 1600–4600 |
| RZ09-0510 / SO6100 1.02 | Balanced/Silent/Turbo 2000–4800 |
| RZ09-0509 / KI8100 1.02 | Balanced/Silent 2200–3800; Turbo 2900–4500 |
| RZ09-0530 / PI4110 1.03 | All presets 2300–5700 |
| RZ09-0427 / PI480 1.03, 1.06 | Balanced 3300–5400; Silent 3000–5400 |
| RZ09-0421 / CH580 1.03 | Balanced 3400–5200; Silent 2400–5000 |
| RZ09-0423 / DI780 1.05 | Balanced/Silent 2200–3800 |
| RZ09-0484 / KI890 1.07 | Balanced/Silent 2200–3800 |
| RZ09-0330 / CH551 1.01 | Balanced 3700–5300 |
| RZ09-0238 / EC 1.03 | Selector 0: 3700–5000 or 4000–5000; selector 1: 4200–5000 or 4500–5000, by board |
| RZ09-0281 / EC 1.02 | Selectors 0 and 1: 2200–5300 or 2200–5400, by board |

OpenBlade keeps its shared 2,000–5,500 RPM bounds on RZ09-0529 and RZ09-0530.
The two RISC-V images (PI480 and PI4110) store the limits at different table
offsets from the others; the evidence record lists both layouts. Existing maximums stay
in the envelope so saved settings remain valid; fresh metadata sets the usable
maximum. On RZ09-0238 and RZ09-0281 the link from
preset to EC selector is not proven, so OpenBlade uses the range valid for either board.
The remaining dynamic-range models have no reviewed EC image and keep
their Synapse bounds. Exported diagnostics record the reported limits as
`MinimumRpm`, `DefaultRpm` and `MaximumRpm`. A laptop's active table can differ
from the factory table, and the keyboard controller's path from these registers
to `0D/83` was not disassembled. Physical validation is pending. Offsets and
hashes are in the [evidence record](../evidence/source-reviewed-blades/2026-12-21-ec-fan-limits.json).

## Static target backends

These host curves reuse each exact model's existing typed fixed-target backend.
They require confirmed full-power external AC and do not add a firmware-stored
curve or a dynamic `0D/83` range query.

| Model | Host-curve preset and RPM range | Range basis |
| --- | --- | --- |
| RZ09-0483 (`029F`) | Balanced/Silent/Performance/Custom 2000–5000 | Upstream owner-measured floor; retained exact-model range |
| RZ09-0482 (`029D`) | Balanced/Silent/Custom 2200–5000 | Separately reviewed upstream source extrapolation; floor not physically validated |
| RZ09-0484 | Balanced 2200–3800; Silent 2200–5300 | Exact-model Synapse and Observer evidence; KI890 EC limits both presets to 2200–3800 |

The new RZ09-0482/RZ09-0483 host curves reuse the
[pinned upstream commands and model definitions](https://github.com/sqmagellan/razer-ctl/tree/9c66e7055a0e31f5ec25c16185e66fde1f50cf4a/librazer/src)
and the exact Synapse 669/671 helper contracts recorded in the addendum. They
cover the same already admitted ordinary AC presets as Fixed: Balanced, Silent
and Custom on RZ09-0482; Balanced, Silent, Performance and Custom on RZ09-0483.
HyperBoost is not a curve preset. No Balanced reset or Automatic bridge is
required for these direct transitions.
Their existing Fixed preset scope, battery fixed targets and scalar ranges stay
unchanged. Limited external power still admits Automatic handback only; curves
remain unavailable on battery. Missing CPU temperature holds the admitted
5000-RPM maximum. The host curves have source and software evidence; physical
curve response and restoration remain unverified. RZ09-0483's upstream floor
measurement must not be attributed to RZ09-0482 or to OpenBlade curve validation.

RZ09-0484 retains Balanced fixed targets on battery. RZ09-0581 and RZ09-0528
retain their separately validated controls and bounds. The
[lighting review](source-reviewed-lighting.md) defines lighting coverage for all
models.

## State, power and recovery

Service IPC 82 carries the expanded 5500-RPM value range and separates reviewed
profile envelopes from observed firmware limits. Temporary limits never rewrite
saved settings; curve samples are projected into fresh limits at submission.
Well-formed saved thermal intent also survives temporarily unavailable capabilities
and unrelated profile edits. New or changed thermal settings, including resolved
application overrides, require current preset, range and power admission. Retained
intent grants no ownership or fallback write to Balanced or Automatic.
Read-only protocol 51 clients receive bounded display placeholders. Existing
legacy Maximum aliases retain their stored representation; applying Maximum
still requires the backend's advertised mode and admitted maximum. This requires
a coordinated full update.

Dynamic range discovery reads the current preset directly. Paired performance
and manual
flags must agree before and after metadata reads. Every target submission checks
the preset, power, controller and exact device, then independently reads both
targets. Cached per-preset metadata is presentation evidence, never write authority.

Curve entry and Fixed/Curve changes preserve the selected admitted preset.
Missing CPU temperature selects that preset's admitted maximum. On the dynamic-range
profiles, preset changes from manual control still require explicit Automatic
handback: the current range does not establish a restorable destination range.
The RZ09-0482/RZ09-0483 curve path confirms and preserves the requested admitted
preset; its existing Fixed transition rules stay unchanged. Saved fan intent is retained.
Dynamic-range Custom manual fans are limited to RZ09-0530, RZ09-0529 and RZ09-0582.
Custom Maximum Fans remains a separate switch. Ambiguous submissions pause writes;
recovery observes state without replaying a request.

## Manual entry from Automatic

Entry from Automatic reads both stored `0D/81` target registers once. When both
fit a range the model admits, entry is unchanged: the manual flags, then the
targets, as in Synapse's own manual entry.

In Automatic, the stored registers are not a restoration baseline: leaving
manual control is the Automatic flag handback, which writes no target. They can
also hold values outside every manual range, which the earlier entry always
rejected; [#1032](https://github.com/OpenBladeProject/openblade-core/issues/1032)
on RZ09-0409 is the likely case. Only for such values, entry writes and
confirms each requested target while both fan flags are still Automatic, then
sets the manual flags and requires both targets to read back unchanged. A
failure before the first target write changes nothing. Any failure after it
pauses writes until a read-only recovery succeeds, and nothing is retried: the
fans stay on Automatic until the first flag write and may be in manual control
after it. If a flag write left a target outside every admitted range, recovery
cannot confirm the state and writes stay paused.

The pinned Synapse middleware build of every source-reviewed profile (the
`SHA256=` pins in `src/OpenBlade.Protocol`, each re-downloaded and matched for
this review) calls `setThermalFanSpeed(1, 1, 45)` after returning the fans to
Automatic in `cleanUpDevice`; for product 630 that is
`6737.71d0d0b36aad77ffb446.js`, SHA-256
`80A872631CBD5E16F713467DA13B9B7D76889487E22A6CE3DB854A15E1631558`, bytes
~1,173,202–1,173,855. That call writes one zone, ignores errors and is never
read back, so it shows Synapse sends a target write in Automatic, not that
the controller accepts or keeps one. Retention is checked by readback on every such entry.
Changes between manual targets still require admitted stored targets, because
those are the restoration baseline.

## Issue 967 and firmware findings

The RZ09-0287 archive records 30 failed adapter queries alongside successful
performance and lighting queries. A complete transfer failed firmware status
validation, but the archive omits the numeric status. New diagnostic exports
retain that correlated status while rejecting the failed reply and its payload.

The exact Synapse bundle enables the adapter query; its error fallback does not
establish available wattage. BIOS 1.04 exposes AC presence through AC0._PSR,
without an established normal-controller wattage bridge. Unavailable adapter
classification still blocks thermal changes. Physical recovery of the reported
laptop has not been established.

RZ09-0330 EC 1.01 also supplies no admitted typed version floor for CPU Boost.
Its separate F003 USB handler returns a constant for 00/81, rather than attesting
the normal keyboard controller's EC version.

## Source records

- [Older models](../evidence/source-reviewed-blades/2026-11-13-issue-967-older-models.json)
- [2024/2025 models](../evidence/source-reviewed-blades/2026-11-13-issue-967-modern-models.json)
- [RZ09-0328 and RZ09-0530](../evidence/source-reviewed-blades/2026-11-13-issue-967-middle-models.json)
- [All-model firmware ledger](../evidence/source-reviewed-blades/2026-11-13-issue-967-firmware.json)
- [Sanitized diagnostics and proof verification](../evidence/source-reviewed-blades/2026-11-13-issue-967-diagnostics.json)
- [Separate RZ09-0482/RZ09-0483 host-curve addendum](../evidence/source-reviewed-blades/2026-11-14-legacy-curves.json)

The original issue-967 audit's 118 source records and 311 UTF-8 excerpts were
checked against downloaded bytes. Those historical records and counts remain
unchanged. The RZ09-0482/RZ09-0483 admission is recorded in the separate addendum,
which pins the existing upstream commit and exact Synapse helper bytes. Records
retain URLs, hashes and offsets, without vendor binaries or raw user logs.
The additions have software failure/recovery coverage; physical fan response,
restoration and lifecycle validation remain pending per model.
