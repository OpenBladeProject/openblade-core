# Blade 15 Advanced Late 2019 (RZ09-0313)

Issue [#1081](https://github.com/OpenBladeProject/openblade-core/issues/1081)
requests RZ09-0313. This review admits it as officially supported on reviewed
sources; physical validation is pending. The
[admission manifest](../evidence/source-reviewed-blades/2026-12-17-rz09-0313.json)
records the source pins and identity evidence, and the
[BIOS review](../evidence/source-reviewed-blades/2026-12-17-rz09-0313-bios-firmware.json)
records the firmware review.

| Model | Exact system product | USB | Synapse | Custom levels |
| --- | --- | --- | --- | --- |
| RZ09-0313, Blade 15 Advanced (Late 2019) | `Blade 15 Advanced Model - Late 2019` | `1532:024B` | 587 | CPU/GPU 0–2 |

## Identity

The earlier [2019/2020 review](source-reviewed-blades-2019-2020.md) left
RZ09-0313 pending only for lacking a confirmed exact Windows product identity.
The owner's identity report in issue #1081 records the exact Windows BIOS
registry `SystemProductName`. The signed BIOS 1.05 carrier for RZ09-0313x
independently writes the same product name: its DMIUpdate board table maps
SSID `1A58:2007` to board CH543 and `Blade 15 Advanced Model - Late 2019`.
The Studio Edition shares that BIOS but reports a different product name, so
the exact-name gate keeps it out. Product 587's own manifest declares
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
wattage. Product 587 selects the `rzDevice25LedMatrixBladeWattage` class, whose
GPU selector forwards the same bounded `0D/07` levels, as on RZ09-0301. Its UI
renders Custom through the Low/Medium/High toggle, so CPU Boost (level 3) is
not admitted. Preset and level changes require full-power AC. Automatic fan
handback retains the confirmed current preset and levels, including battery
Balanced raw 0, with independent readback.

The product's own fan declarations are Balanced 3700–5300 RPM (default 4500)
and Custom 4000–5300 RPM (default 4600). As on RZ09-0314 and RZ09-0330, fixed
fans and curves are admitted in Balanced only, bounded by fresh dynamic
firmware metadata; Custom manual targets are not admitted.

Product 587's own LED fields and `LOGO_EFFECTS` list support independent
keyboard brightness and logo Off/Static/Breathing through the `03/83`/`03/03`
path; its command and LED modules are normalized-identical to reviewed
product 633 (RZ09-0406). Built-in keyboard effects (Off, Static,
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
Alt+F4 disable flags, its laptop customize view renders the Gaming Mode panel,
and its middleware has a host mapping generator, `getKeyMappingForGameMode`,
which sets the app-engine Gaming Mode flag and feeds the mapping engine. The
Gaming Mode task's three firmware writes are all closed for 587:
`setGameModeState` requires `functionLighting.config.gamingMode`, absent from
587 `runtimeData`; the Gaming Mode LED requires a `deviceUI` `gameMode` entry,
absent from 587's config; and the onboard-memory selection requires
`OBMSpecs`, which no 587 file declares. Gaming Mode is therefore host-managed
only, as on RZ09-0484, without claiming firmware readback. The manifest
records the exact source offsets. Function Key Primary is
likewise host-side in Synapse (`useFunctionKeySwap`/`functionLighting` absent)
and stays unadmitted: OpenBlade's host path needs the reviewed Razer-driver
keyboard profile, which 024B does not have.

No charge-limit, battery-protection, HyperBoost, Maximum Fans or THX surface
is declared in the pinned product 587 sources, so none is admitted. SnapTap is
declared by 587's default profile and UI but is not established: no reviewed
`024B` Razer keyboard-driver profile or installation recipe exists
(architecture rule 6).
Silent, Turbo, Gaming and Creator presets are absent from 587's mode list.
Custom manual fan targets stay unadmitted: 587 declares the 4000–5300 RPM
range, but Synapse forces Auto in Custom because the product does not enable
`customModeSupportsMoreThanAuto` (issue-967 audit). Host-rendered per-key
frames stay unadmitted for the restoration reason above. The
razer-laptop-control lineage was also mined: the original, no-dkms, WebHID and razer-ctl projects do not list
`024B`, and the two successors that do (razer-control-revived,
sqmagellan/razer-ctl) transcribe it untested with charge limits gated off,
so they admit no charge limit, Maximum Fans, Creator/Silent preset or fan
tachometer for this model. Product 587's Wattage module calls native
`BladeDLL` `SetGPUValue` with zeros on Balanced and, in Synapse's Electron
host, on Custom High/Extreme; nonzero values need the Gaming preset, which 587
does not offer. OpenBlade does not replicate this call, as for RZ09-0301.
Runtime data sets `hasGPUmode`, but GPU mode switching is not admitted and
stays `ObservedOnly`, as on RZ09-0301.
Driver-catalog applicability is NotEstablished for every catalog artifact; no
keyboard-driver or audio integration is admitted. Battery health, battery
power flow and CPU/GPU temperatures are model-agnostic Windows/PawnIO/NVML
reads; fan tachometer RPM remains unavailable for every source-reviewed
model, this one included.

## Gaps

BIOS 1.05 and its ACPI and EC-facing surface were reviewed statically. They
add no command contract or prerequisite and restrict none of the admitted
controls. Razer publishes no EC or keyboard MCU updater for this model, so the
MCU lighting path, Fan Stop and EC-only contracts stay unadmitted. Physical
validation — preset change and
restoration, fan handback, lighting, Fn layer, Gaming Mode and lifecycle
behavior — remains
pending on the owner's unit, which is available for attended testing.
