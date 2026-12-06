# Blade 17 Mid 2021

Issue [#1048](https://github.com/OpenBladeProject/openblade-core/issues/1048)
requests the Blade 17 (Mid 2021), RZ09-0406. It is officially supported on
reviewed sources; physical validation is pending. The
[admission manifest](../evidence/source-reviewed-blades/2026-12-05-rz09-0406.json)
records complete source hashes, UTF-16 and UTF-8 offset excerpts and identity pins.

| Model | Exact system product | USB | Synapse | Presets |
| --- | --- | --- | --- | --- |
| RZ09-0406, Blade 17 (Mid 2021) | `Blade 17 (Mid 2021) - RZ09-0406` | `1532:0279` | 633 | Balanced raw 0, Custom raw 4 |

## Identity

Three linuxhw DMI reports, pinned to one repository commit, give the exact
system product `Blade 17 (Mid 2021) - RZ09-0406`. One of them has the same SKU
as the issue report, RZ09-0406AGA3. Synapse product 633 declares the
`PID0279Drv` driver package, and Synapse product IDs equal the decimal USB PID
(0x0279 is 633). A pinned OpenRazer header names `0x0279` as the Blade 17 Pro
(Mid 2021); the exact Windows product name drops "Pro", so the header only
corroborates the PID. SKU and BIOS are diagnostic only.

## Controls and command boundaries

Product 633 (`Dana17-7`) is a separate build of the same code as product 630
(RZ09-0409). After replacing Sentry IDs, release IDs, the webpack chunk
namespace and chunk hashes, its `rzDevice25`, `6737`, `rzDevice25LedMatrix`,
`rzDevice25LedMatrixBlade` and Wattage modules match the pinned 630 files
exactly. The middleware `main` and the UI bundle are separate builds and are
reviewed through their own excerpts.

The exact middleware lists Balanced, shown on battery, and Custom, both with a
2300–4300 RPM fan range and a 2900 RPM default. The UI bundle repeats the same
bounds and enables the CPU Boost selector, as on RZ09-0409. Custom defaults to
CPU and GPU level 1.

The commands, profile, transport and recovery match the reviewed RZ09-0409
path: thermal profile 1, interface 2, report ID 0, a 90-byte body in a 91-byte
feature report, and OpenBlade's shared transaction IDs 1–31. Custom allows CPU
levels 0–3 including Boost and GPU levels 0–2. Fixed fans and curves are
available in Balanced, intersecting the 2300–4300 RPM envelope with fresh
`0D/83` metadata. As on RZ09-0409, Custom keeps Automatic fans. Ordinary
controls also run on unclassified external power, as on the other Mid 2021
model.

Lighting is independent keyboard brightness plus logo Off, Static and
Breathing, from the exact `LOGO_EFFECTS` list and the shared LED getters and
setters. Keyboard effects Off, Static, Breathing (random, one or two colors),
Spectrum and Wave (left or right) use the `03/0A` matrix setter on interface
2, as on RZ09-0370 and RZ09-0409. Product 633's own effect catalog, Wave
directions and lighting-engine interface selection admit them; its
normalized-identical LED-matrix modules supply the payloads. No wired source
has an effect getter, so the selected effect stays OpenBlade intent and a
profile that sets one applies it again on full transitions. The other quick
effects are Synapse software effects and are not admitted. See the
[keyboard-effect review](../evidence/source-reviewed-blades/2026-12-05-rz09-0406-keyboard-effects.json).

Charge limits, temporary full charge, Maximum Fans, keyboard frames,
HyperBoost, GPU mode switching, native GPU overclocking and Fan Stop are
unavailable. The
[companion catalog review](https://github.com/OpenBladeProject/blade-driver-catalog/pull/32)
records a NotEstablished decision for every existing artifact;
keyboard-driver, THX and other driver integrations are not admitted.
Software tests cover failure and recovery. Physical setting changes,
restoration and lifecycle behavior remain untested.

## Full-feature review

Every OpenBlade feature was reviewed against the exact Synapse 633 sources and
the only firmware Razer publishes for this model, BIOS 1.06
(`RazerUpdater_v1.1.1.3_DA770-BIOSv0106.exe`, SHA-256
`73dae54279f367d06226da7a21668b34e02e8c876a3a4338e53671824cbb2ed1`). The
updater was unpacked statically and nothing in it was run. Its 32 MiB SPI image
has an unused EC region and no keyboard MCU image, and Razer publishes no
separate EC or MCU updater, so neither could be reviewed. The BIOS exposes
EC fields through ACPI but no host command contract for any OpenBlade feature.
The [BIOS review](../evidence/source-reviewed-blades/2026-12-05-rz09-0406-bios-firmware.json)
records region, table and module hashes, offsets and per-feature notes.

| Feature | Status | Source |
| --- | --- | --- |
| Balanced and Custom on full-power AC, CPU 0–3 with Boost, GPU 0–2 | Available | Synapse 633 |
| Performance and fan control on battery | Not established | Synapse shows Balanced on battery; only the AC path is reviewed |
| Silent, Gaming or Turbo modes | Not established | Synapse 633 lists only Balanced and Custom; BIOS EC mode values have no host contract |
| Automatic fans; fixed fans and curves in Balanced, 2300–4300 RPM | Available | Synapse 633 |
| Maximum Fans | Not established | Not in Synapse 633's product configuration; no EC image |
| Fan Stop | Not established | No exact EC Stop contract; no EC image |
| HyperBoost | Not established | Not in Synapse 633's product configuration or BIOS |
| Charge limit, battery protection, temporary full charge, Battery Saver fans | Not established | Not in Synapse 633's product configuration; BIOS battery is standard ACPI with no charge control |
| Power Mode Control and local dimming | Not established | Not in Synapse 633's product configuration or BIOS |
| Keyboard brightness; logo Off, Static, Breathing | Available | Synapse 633 |
| Keyboard Off, Static, Breathing, Spectrum, Wave | Available | Synapse 633 |
| Per-key lighting and frames | Not established | No reviewed geometry or key map, and host-drawn frames have no restore baseline |
| GPU mode switching | Observed only | Synapse declares a GPU mode; BIOS offers only the muxless mode and no host path |
| GPU clock offsets | Not established | Not in Synapse 633's product configuration |
| CPU voltage | Not established | Intel CPU; OpenBlade's voltage contracts are AMD-only |
| Keyboard Driver mode, function row, SnapTap | Not established | Synapse declares the `PID0279Drv` package; its driver stack needs its own review and a rule-6 amendment |
| THX audio | Not established | No reviewed THX stack for this model |
| Native brightness through a Razer driver | Not established | BIOS has standard ACPI brightness only |
| Charger wattage | Available | Synapse 633 Wattage module |

The BIOS also writes a Setup "USB Charge Function" option to the EC at boot.
It has no Synapse or host command contract, so it is recorded as observed
only.
