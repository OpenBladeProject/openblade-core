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
same `03/83`/`03/03` path. Built-in keyboard effects (Off, Static,
Breathing random/single/dual, Spectrum and Wave both directions) are
admitted through the intent-only `03/0A` matrix setter, as on RZ09-0370:
product 587's own effect encoder declares `WAVE_DIRECTION` LeftRight and
the same argument layouts, and pinned OpenRazer
(`d2ef6275b0a4b8accc30df10993dd0c2ed7f26dd`) puts `024B` in its
standard-matrix branch with a 6x16 matrix. OpenRGB's native Razer
controller has no `024B` entry and reaches this model only through
OpenRazer; Polychromatic and RazerGenie add no definitions. There is no
effect getter in any source, so the effect stays OpenBlade intent, as in
Synapse. See the
[effect review](../evidence/source-reviewed-blades/2026-12-17-rz09-0313-keyboard-effects.json).
Host-rendered per-key frames are not admitted: geometry and activation
are pinned upstream, but without an effect getter there is no baseline to
restore after host frames end.

Report 4 is `razerKeyReportID` and the category is SYSTEM, so the legacy
default Fn layer applies as on the other 2019 profiles.

Product 587's default profile declares `gamingMode` Windows-key, Alt+Tab and
Alt+F4 disable flags and the owner's Synapse CUSTOMIZE tab offers Gaming Mode,
but firmware `setGameModeState` requires `functionLighting.config.gamingMode`,
absent from 587 `runtimeData`. Gaming Mode is therefore host-managed only, as
on RZ09-0484, without claiming firmware readback. Function Key Primary is
likewise host-side in Synapse (`useFunctionKeySwap`/`functionLighting` absent)
and stays unadmitted: OpenBlade's host path needs the reviewed Razer-driver
keyboard profile, which 024B does not have.

No charge-limit, battery-protection, HyperBoost, Maximum Fans, SnapTap or THX
surface is declared in the pinned product 587 sources, so none is admitted.
Silent, Turbo, Gaming and Creator presets are absent from 587's mode list.
Custom manual fan targets stay unadmitted: 587 declares the 4000–5300 RPM
range, but Synapse forces Auto in Custom because the product does not enable
`customModeSupportsMoreThanAuto` (issue-967 audit). Host-rendered per-key
frames stay unadmitted for the restoration reason above, although the
owner's Observer bundle captured 6×16 `03/0B` row frames; recordings
corroborate but do not admit. The razer-laptop-control lineage was also
mined: the original, no-dkms, WebHID and razer-ctl projects do not list
`024B`, and the two successors that do (razer-control-revived,
sqmagellan/razer-ctl) transcribe it untested with charge limits gated off,
so they admit no charge limit, Maximum Fans, Creator/Silent preset or fan
tachometer for this model. Vendor native
GPU overclocking through `BladeDLL` remains outside scope and is unreachable
in current Synapse on this model (no Gaming preset, no NVIDIA-OC UI flag).
Driver-catalog applicability is NotEstablished for every catalog artifact; no
keyboard-driver or audio integration is admitted. Battery health, battery
power flow and CPU/GPU temperatures are model-agnostic Windows/PawnIO/NVML
reads; fan tachometer RPM remains unavailable for every source-reviewed
model, this one included.

## Gaps

No exact-model BIOS/EC/MCU carrier was pinned in this review; the gap and its
effect are recorded in the manifest. Physical validation — preset change and
restoration, fan handback, lighting, Fn layer and lifecycle behavior — remains
pending on the owner's unit, which is available for attended testing.
