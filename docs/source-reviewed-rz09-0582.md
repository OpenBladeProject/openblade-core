# Blade 18 2026 (RZ09-0582)

This review covers the 2026 Blade 18. It uses the laptop's own Synapse files and
two public reports. Physical validation is pending. The
[evidence manifest](../evidence/source-reviewed-blades/2026-12-22-rz09-0582.json)
records the files, hashes and offsets.

| Model | Windows product name | USB | Synapse | Custom levels |
| --- | --- | --- | --- | --- |
| RZ09-0582, Blade 18 (2026) | `Blade 18 - RZ09-0582` | `1532:02E1` | 737 | CPU/GPU 0–3 |

## Identity

An owner tested `1532:02E1` on this laptop for
[OpenRazer](https://github.com/openrazer/openrazer/pull/2860) and named it
RZ09-0582. A separate public benchmark record gives the product name
`Blade 18 - RZ09-0582`. No single report shows both. A diagnostics export from
one owner would settle it.

## Performance and fans

| Preset | Raw mode | Fixed fan range |
| --- | --- | --- |
| Balanced | 0 | 3400–5200 RPM |
| Silent | 5 | 3400–3800 RPM |
| Turbo | 1 | 3300–5400 RPM |
| Maximum Power | 2 | 3300–5400 RPM |
| Custom | 4 | 4000–5300 RPM |
| Balanced on battery | 6 | 3400–5200 RPM |
| Battery Saver | 3 | Automatic |

Each range is the overlap of the two ranges in the Synapse files. The laptop's
own `0D/83` reply can narrow it further. The lower limits used for RZ09-0529
came from its EC firmware and don't apply here.

Synapse calls the fourth Custom level Max for the CPU and GPU. OpenBlade shows it
as Boost ([review](../evidence/source-reviewed-blades/2026-12-22-custom-stored-levels.json)).

## Battery

The charge limit runs from 50% to 80% in 5% steps, through `07/92` and
`07/12`. Temporary full charge is available. Its bit shares the `07/8F` and
`07/0F` value with the other Power Mode Control options, so OpenBlade changes it only
while those, including local dimming, are off.

## Lighting

Keyboard brightness uses `03/83` and `03/03` with profile 1. Off, Static,
Breathing, Spectrum and Wave use `03/0A`. The laptop can't report the current
effect, so OpenBlade shows the one it last set. See the
[effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0582-keyboard-effects.json).

The logo supports Off, Static and Breathing. Synapse stores it in profile 1 on this
laptop, and OpenBlade uses the same profile.

## Fn shortcuts

The defaults match RZ09-0529 in OpenBlade: F1–F12, arrows, Fn+P, Fn+R and Fn+T.
There is no Fn+Delete shortcut.

## Local dimming

While Synapse runs, local dimming follows the Windows HDR setting. Its display
page has no switch. OpenBlade reads the `07/8F` bit and leaves it alone. The
files don't show whether the panel is mini-LED.

## Other features

| Feature | Status |
| --- | --- |
| HyperBoost, Maximum Fans, vapor-chamber light | Absent |
| GPU core and memory clock offsets | Available: core −1000 to 400 MHz, memory −1000 to 3000 MHz |
| Intel power limits and core voltage | Observed only |
| GPU mode, THX | Observed only |
| Fan Stop | Not established |
| Keyboard Driver mode, SnapTap, per-key lighting | Not established |
| Function Key Primary, firmware Gaming Mode | Not established |
| Startup animation, native brightness | Not established |

## Missing sources

No BIOS, EC or keyboard firmware image was available. That leaves the EC fan
limits, Fan Stop and per-key lighting unreviewed. The Synapse lighting manifest
for product 737 was also unavailable.
