# Blade 15 Advanced Early 2021 (RZ09-0367)

This review covers the exact Synapse product 621 files. Physical validation is
pending. The [admission manifest](../evidence/source-reviewed-blades/2026-12-22-rz09-0367.json)
records the file hashes, offsets and short excerpts, and the
[effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0367-keyboard-effects.json)
records the keyboard effects.

| Model | Exact system product | USB | Synapse | Custom levels |
| --- | --- | --- | --- | --- |
| RZ09-0367 | `Blade 15 Advanced Model (Early 2021) - RZ09-036` | `1532:026D` | 621 | CPU 0–3, GPU 0–2 |

## Identity

Two public system records give this product name with SKUs `RZ09-0367BGD3` and
`RZ09-0367BWC3`. The name is cut at 47 characters, so its last digit is missing.
OpenBlade matches it exactly as Windows reports it. Synapse product 621 uses the
`NormalDriver_PID026dDrv` driver package.

## Performance and fans

| Preset | Raw mode | Power | Fan range | Default |
| --- | --- | --- | --- | --- |
| Balanced | 0 | AC and battery | 3700–5300 RPM | 4500 RPM |
| Custom | 4 | AC | Automatic only | – |

Synapse writes presets with `0D/02` and reads them with `0D/82`, profile 1, for
the CPU and GPU fan zones. Custom levels use `0D/07` and `0D/87`. Fixed targets
use `0D/01` and `0D/81`. A fresh `0D/83` read gives the limits the firmware
reports, and OpenBlade uses the narrower range. Preset changes need external
power and a fresh `07/8C` read.

CPU Boost (level 3) is offered by the product's own performance page. Razer
documents an EC update for CPU Boost on RZ09-0330. That article does not
name this model, and the Synapse files name no such condition.

## Lighting and keys

Keyboard brightness uses `03/83` and `03/03`. The logo offers Off, Static and
Breathing. Off, Static, Breathing, Spectrum and Wave use the `03/0A` setter. No
effect getter exists, so the effect stays OpenBlade intent.

The default Fn layer is F1–F12, the four arrows, and Fn+Delete for Insert.
Gaming Mode is host-managed. The default profile declares it, the middleware
builds host key mappings for it, and every branch that would write Gaming Mode
to the firmware is closed for this product.

## Not admitted

Product 621 does not configure Gaming, Creator, Silent or Battery Saver, a charge
limit, HyperBoost, Maximum Fans, vapor-chamber lighting, local dimming, a startup
animation or THX. GPU mode switching is observed only. SnapTap and Function Key
Primary are declared, but no reviewed Razer keyboard driver profile exists for
`026D`.

## Gaps

No BIOS, EC or keyboard firmware image for this model was available. Fan Stop and
host-drawn keyboard frames are not established. Driver-catalog applicability is
`NotEstablished` for every artifact. Preset changes, fan handback, lighting, the
Fn layer, Gaming Mode and sleep behavior still need a test on this laptop.
