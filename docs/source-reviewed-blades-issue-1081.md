# Blade 15 Advanced Late 2019

Issue [#1081](https://github.com/OpenBladeProject/openblade-core/issues/1081)
requests the Blade 15 Advanced Model (Late 2019), RZ09-0313. It is officially
supported on reviewed sources; physical validation is pending. The
[admission manifest](../evidence/source-reviewed-blades/2026-12-17-rz09-0313.json)
records complete source hashes, UTF-16 and UTF-8 offset excerpts and identity pins.

| Model | Exact system product | USB | Synapse | Presets |
| --- | --- | --- | --- | --- |
| RZ09-0313, Blade 15 Advanced (Late 2019) | `Blade 15 Advanced Model - Late 2019` | `1532:024B` | 587 | Balanced raw 0, Custom raw 4 |

## Identity

The owner's OpenBlade identity report from the issue gives the exact BIOS
system product `Blade 15 Advanced Model - Late 2019` (BIOS 1.05, EC 1.00). No
public DMI report with this name was found; the different
`Blade 15 Studio Edition - Late 2019` product is not admitted. Synapse product
587 declares the `PID024bDrv` driver package, and Synapse product IDs equal the
decimal USB PID (0x024B is 587). A pinned OpenRazer header names `0x024B` as
the Blade 15 Advanced Late 2019 and corroborates the PID only. SKU and BIOS are
diagnostic only. The issue's Synapse Observer recording is HID traffic and was
not used as evidence.

## Controls and command boundaries

Product 587 (`Charlotte4`, edition 0 only) is its own Synapse build. After
replacing Sentry IDs, release IDs, the webpack chunk namespace and chunk
hashes, its `rzDevice25`, `rzDevice25LedMatrix` and Wattage modules match the
pinned product 633 (RZ09-0406) files exactly, and `rzDevice25LedMatrixBlade`
matches after also normalizing short minified names. Every thermal, fan,
battery, wattage and lighting line of its `6737` module matches 633's. The
middleware `main` and the UI bundle are reviewed through their own excerpts.

The exact middleware lists Balanced, shown on battery, at 3700–5300 RPM with a
4500 RPM default, and Custom at 4000–5300 RPM with a 4600 RPM default. Custom
defaults to CPU and GPU level 1. The UI renders Custom through the Low, Medium
and High CPU and GPU toggles and never enables the CPU Boost selector, so
OpenBlade offers CPU and GPU levels 0–2 only. The Wattage device class sends
the GPU level through the same `0D/07` selector bytes as RZ09-0301.

The commands, profile, transport and recovery match the reviewed RZ09-0301
path: thermal profile 1, interface 2, report ID 0, a 90-byte body in a 91-byte
feature report, and OpenBlade's shared transaction IDs 1–31. Fixed fans and
curves are available in Balanced, intersecting the 3700–5300 RPM envelope with
fresh `0D/83` metadata. Custom keeps Automatic fans. Ordinary controls also run
on unclassified external power.

Lighting is independent keyboard brightness plus logo Off, Static and
Breathing, from the exact `LOGO_EFFECTS` list and the shared LED getters and
setters. Keyboard effects Off, Static, Breathing (random, one or two colors),
Spectrum and Wave (left or right) use the `03/0A` matrix setter on interface
2, as on RZ09-0370, RZ09-0406 and RZ09-0409. Product 587's own effect catalog,
Wave directions and lighting-engine interface selection admit them; its
normalized-identical LED-matrix modules supply the payloads. No wired source
has an effect getter, so the selected effect stays OpenBlade intent and a
profile that sets one applies it again on full transitions. See the
[keyboard-effect review](../evidence/source-reviewed-blades/2026-12-17-rz09-0313-keyboard-effects.json).

The Mid 2019 model's MCU lighting, frames and host-drawn effects come from its
own keyboard MCU image. Razer publishes no keyboard MCU image for RZ09-0313,
so none of those carry over.

Where product 587 differs from product 581 (RZ09-0301): edition list `[0]`
instead of `[0,129]`, a different panel constant, no `active` field in the
default Custom profile, extra `hasColorProfiles` and `hasAdapterWattageLevel`
runtime flags, the Custom toggle UI, seven instead of eight lighting-engine
matrix entries, and its own `PID024bDrv` package. The Balanced and Custom fan
bounds, quick and logo effect lists and default Fn layer are the same.

## Full-feature review

Every OpenBlade feature was reviewed against the exact Synapse 587 sources.
The [BIOS and firmware review](../evidence/source-reviewed-blades/2026-12-17-rz09-0313-bios-firmware.json)
covers BIOS 1.05, the only firmware package Razer publishes for this model.
Razer publishes no separate EC or keyboard MCU updater, and the BIOS image
holds neither, so they could not be reviewed.

| Feature | Status | Source |
| --- | --- | --- |
| Balanced and Custom on full-power AC, CPU and GPU 0–2 | Available | Synapse 587 |
| CPU Boost (level 3) | Not established | The exact UI uses the Low/Medium/High toggle |
| Performance and fan control on battery | Not established | Synapse shows Balanced on battery; only the AC path is reviewed |
| Silent, Gaming or Turbo modes | Not established | Synapse 587 lists only Balanced and Custom |
| Automatic fans; fixed fans and curves in Balanced, 3700–5300 RPM | Available | Synapse 587 |
| Custom fixed fans and curves | Not established | Not admitted, as on RZ09-0301 |
| Maximum Fans | Not established | Not in Synapse 587's product configuration; no EC image |
| Fan Stop | Not established | No exact EC Stop contract; no EC image |
| HyperBoost | Not established | Not in Synapse 587's product configuration or BIOS |
| Charge limit, battery protection, temporary full charge, Battery Saver fans | Not established | Not in Synapse 587's product configuration; BIOS battery is standard ACPI with no charge control |
| Power Mode Control and local dimming | Not established | Not in Synapse 587's product configuration or BIOS |
| Keyboard brightness; logo Off, Static, Breathing | Available | Synapse 587 |
| Keyboard Off, Static, Breathing, Spectrum, Wave | Available | Synapse 587 |
| MCU lighting readback, per-key lighting, frames and host-drawn effects | Not established | No keyboard MCU image, reviewed geometry or key map |
| GPU mode switching | Observed only | Synapse declares a GPU mode; no reviewed host path |
| GPU clock offsets | Not established | Not in Synapse 587's product configuration |
| CPU voltage | Not established | Intel CPU; OpenBlade's voltage contracts are AMD-only |
| Default function row (Fn layer) | Available | Synapse 587 Hypershift list, the same as product 581's |
| Keyboard Driver mode, SnapTap | Not established | Synapse declares the `PID024bDrv` package; its driver stack needs its own review and a rule-6 amendment |
| THX audio | Not established | Product 587 declares no THX resource |
| Native brightness through a Razer driver | Not established | No reviewed driver stack |
| Charger wattage | Available | Synapse 587 Wattage module |

The driver-catalog ledger records a NotEstablished decision for every existing
artifact. Software tests cover failure and recovery. Physical setting changes,
restoration and lifecycle behavior remain untested.
