# Blade 15 2023 (RZ09-0485)

This review covers the exact Synapse product 670 files. Physical validation is
pending. The [admission manifest](../evidence/source-reviewed-blades/2026-12-22-rz09-0485.json)
records the file hashes, offsets and short excerpts, and the
[effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0485-keyboard-effects.json)
records the keyboard effects.

| Model | Exact system product | USB | Synapse | Custom levels |
| --- | --- | --- | --- | --- |
| RZ09-0485 | `Blade 15 - RZ09-0485` | `1532:029E` | 670 | CPU 0–3, GPU 0–2 |

## Identity

One [public report](https://github.com/fastfetch-cli/fastfetch/issues/1337)
prints the laptop's own product name with SKU `RZ09-0485ZED3`. The name has no
year. A separate [hardware report](https://linux-hardware.org/?probe=422d9376c9)
lists this product and USB `1532:029E` on the same machine. Synapse product 670
uses the `NormalDriver_PID029eDrv` driver package.

## Performance and fans

| Preset | Raw mode | Power | Fan range | Default |
| --- | --- | --- | --- | --- |
| Balanced | 0 | AC | 3400–5200 RPM | 4100 RPM |
| Balanced | 6 | Battery | Automatic only | – |
| Silent | 5 | AC | 3400–5200 RPM | 4100 RPM |
| Custom | 4 | AC | Automatic only | – |

Synapse writes presets with `0D/02` and reads them with `0D/82`, profile 1, for
the CPU and GPU fan zones. Custom levels use `0D/07` and `0D/87`. Fixed targets
use `0D/01` and `0D/81`. A fresh `0D/83` read gives the limits the firmware
reports, and OpenBlade uses the narrower range. Preset changes need external
power and a fresh `07/8C` read.

CPU Boost (level 3) is offered. Synapse also has Maximum Fans in Custom, but only
with CPU Boost and GPU High. OpenBlade has no such check yet, so it leaves Maximum
Fans out.

## Battery

The charge limit is Off or 50–80 percent in steps of 5, through `07/92` and
`07/12`. Synapse has no temporary full charge for this model.

## Lighting and keys

Keyboard brightness uses `03/83` and `03/03`. Off, Static, Breathing, Spectrum
and Wave use the `03/0A` setter. No effect getter exists, so the effect stays
OpenBlade intent. Logo control is not established: the Synapse page lists Static,
Breathing and Off for the standard edition, but the product's middleware list is
empty.

The default Fn layer is F1–F12, the four arrows, Fn+Delete for Insert, and Fn+P,
Fn+R and Fn+T for performance, refresh rate and the touchpad. Gaming Mode is
host-managed. The default profile declares it, the middleware builds host key
mappings for it, and every branch that would write Gaming Mode to the firmware is
closed for this product.

## Not admitted

Product 670 does not configure Gaming, Creator or Battery Saver, vapor-chamber
lighting, local dimming, a startup animation or THX. It lists no HyperBoost
preset. GPU mode switching is observed only. SnapTap and Function Key Primary are
declared, but no reviewed Razer keyboard driver profile exists for `029E`.

## Gaps

No BIOS, EC or keyboard firmware image for this model was available. The
[firmware record](../evidence/source-reviewed-blades/2026-12-22-rz09-0485-bios-firmware.json) covers the USB-C and Thunderbolt
updaters. The fan range
comes from Synapse and has not been compared with an EC table. Fan Stop is not
established. Driver-catalog applicability is `NotEstablished` for every artifact.
On the 2022 Blade 15, the keyboard firmware can show a stored palette instead of
the Static color; whether this laptop does so is unknown. Preset changes, fan
handback, the charge limit, lighting, the Fn layer, Gaming Mode and sleep behavior
still need a test on this laptop.
