# Blade 15 Advanced Late 2019 (RZ09-0313)

Issue [#1081](https://github.com/OpenBladeProject/openblade-core/issues/1081)
requests RZ09-0313. This review admits it as officially supported on reviewed
sources; physical validation is pending. The
[admission manifest](../evidence/source-reviewed-blades/2026-12-17-rz09-0313.json)
records the source pins and identity evidence.

| Model | Exact system product | USB | Synapse | Custom levels |
| --- | --- | --- | --- | --- |
| RZ09-0313, Blade 15 Advanced (Late 2019) | `Blade 15 Advanced Model - Late 2019` | `1532:024B` | 587 | CPU/GPU 0–2 |

## Identity

The earlier [2019/2020 review](source-reviewed-blades-2019-2020.md) left
RZ09-0313 pending only for lacking a confirmed exact Windows product identity.
The owner's identity report in issue #1081 records the exact Windows BIOS
registry `SystemProductName`, and the Observer inventory pairs it with
`1532:024B`. Product 587's own manifest declares
`Razer Blade 15 Advanced Model` and the `NormalDriver_PID024bDrv` resource,
binding the Synapse product to this USB identity. Product 587's stale
middleware support link to the RZ09-0301 page was not used as identity
evidence, and no RZ09-0301 commands or results are inherited.

## Evidence and command boundaries

Product 587's pinned middleware exposes Balanced (raw 0) and Custom (raw 4)
with the ordinary 0–2 CPU/GPU selector, `hasCustomPerformance` and
`hasAdapterWattageLevel`, interface 2, report ID 0, a 90-byte protocol body
within a 91-byte native feature report, and transaction IDs 1–31. It uses
thermal query/write profile 1, CPU zone 1 and GPU zone 2, with typed commands
`0D/82`, `0D/02`, `0D/87` and `0D/07`; fresh `07/8C` reads establish adapter
wattage. Preset and level changes require full-power AC. Automatic fan
handback retains the confirmed current preset and levels, including battery
Balanced raw 0, with independent readback.

The product's own fan declarations are Balanced 3700–5300 RPM (default 4500)
and Custom 4000–5300 RPM (default 4600). As on RZ09-0314 and RZ09-0330, fixed
fans and curves are admitted in Balanced only, bounded by fresh dynamic
firmware metadata; Custom manual targets are not admitted.

The pinned `rzDevice25LedMatrixBlade` module is normalized-identical to
product 588's reviewed module apart from chunk identifiers, supporting
independent keyboard brightness and logo Off/Static/Breathing through the
same `03/83`/`03/03` path. Host-rendered per-key frames are not admitted.

Report 4 is `razerKeyReportID` and the category is SYSTEM, so the legacy
default Fn layer applies as on the other 2019 profiles.

No charge-limit, battery-protection, HyperBoost, Maximum Fans, SnapTap or THX
surface is declared in the pinned product 587 sources, so none is admitted.
Vendor native GPU overclocking through `BladeDLL` remains outside scope.
Driver-catalog applicability is NotEstablished for every catalog artifact; no
keyboard-driver or audio integration is admitted.

## Gaps

No exact-model BIOS/EC/MCU carrier was pinned in this review; the gap and its
effect are recorded in the manifest. Physical validation — preset change and
restoration, fan handback, lighting, Fn layer and lifecycle behavior — remains
pending on the owner's unit, which is available for attended testing.
