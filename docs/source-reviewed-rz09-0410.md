# Blade 15 Base Mid 2021 (RZ09-0410)

This review covers the exact Synapse product 634 files. Physical validation is
pending. The [admission manifest](../evidence/source-reviewed-blades/2026-12-22-rz09-0410.json)
records the file hashes, offsets and short excerpts, and the
[effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0410-keyboard-effects.json) records the keyboard effects.

| Model | Exact system product | USB | Synapse | Custom levels |
| --- | --- | --- | --- | --- |
| RZ09-0410 | `Blade 15 Base Model (Mid 2021) - RZ09-0410` | `1532:027A` | 634 | None |

## Identity

A public system record gives this product name with SKU `RZ09-0410AE22`. Razer
calls the model `Razer Blade 15" Base (2021) | RZ09-0410`. OpenRazer labels
`1532:027A` as a 2022 model; the Windows name and Razer both say 2021. Synapse
product 634 uses the `NormalDriver_PID027aDrv` driver package.

## Performance and fans

| Preset | Raw mode | Power | Fan range | Default |
| --- | --- | --- | --- | --- |
| Balanced | 0 | AC and battery | 4200–5400 RPM | 4800 RPM |
| Gaming | 1 | AC | 4800–5400 RPM | 5100 RPM |
| Creator | 2 | AC | 4800–5400 RPM | 5100 RPM |

Synapse writes presets with `0D/02` and reads them with `0D/82`, profile 1, for
the CPU and GPU fan zones. Fixed targets use `0D/01` and `0D/81`. A fresh
`0D/83` read gives the limits the firmware reports, and OpenBlade uses the
narrower range. Preset changes need external power and a fresh `07/8C` read.

In Gaming, Synapse also applies GPU and memory clock offsets through its native
library. OpenBlade does not repeat that, so Gaming may run at lower clocks than
under Synapse.

## Lighting and keys

Keyboard brightness uses `03/83` and `03/03`. This keyboard has single-zone
lighting. Off, Static, Breathing and Spectrum use `03/0A`; Synapse has no Wave
here. The laptop cannot report its effect, so OpenBlade shows the one it last set.
There is no logo control.

The default Fn layer is F1–F12 and the four arrows. Gaming Mode is host-managed.
The default profile declares it, the middleware builds host key mappings for it,
and every branch that would write Gaming Mode to the firmware is closed for this
product.

## Not admitted

Product 634 does not configure Custom levels, CPU Boost, Silent, Battery Saver, a
charge limit, HyperBoost, Maximum Fans, vapor-chamber lighting, local dimming, a
startup animation or THX. GPU mode switching is observed only. SnapTap and
Function Key Primary are declared, but no reviewed Razer keyboard driver profile
exists for `027A`.

## Gaps

BIOS 1.03 has a [firmware record](../evidence/source-reviewed-blades/2026-12-22-rz09-0410-bios-firmware.json). No separate EC or keyboard firmware image was
available, so Fan Stop is not established. Driver-catalog applicability is
`NotEstablished` for every artifact. Preset changes, fan handback, brightness, the
Fn layer, Gaming Mode and sleep behavior still need a test on this laptop.
