# Blade Pro 17 Early 2020 (RZ09-0329)

This review covers the exact Synapse product 598 files. Physical validation is
pending. The [admission manifest](../evidence/source-reviewed-blades/2026-12-22-rz09-0329.json)
records the file hashes, offsets and short excerpts, and the
[effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0329-keyboard-effects.json)
records the keyboard effects.

| Model | Exact system product | USB | Synapse | Custom levels |
| --- | --- | --- | --- | --- |
| RZ09-0329 | `Blade Pro 17 (Early 2020) - RZ09-0329` | `1532:0256` | 598 | CPU/GPU 0–2 |

## Identity

The [2019/2020 review](source-reviewed-blades-2019-2020.md) left this model out
because its Windows product name was not established. One
[public hardware report](https://linux-hardware.org/?probe=244b228a30) now gives
the exact name and USB `1532:0256` on the same machine.

Product 598's middleware still carries the name `Razer Blade 15 Advanced Model`.
Its UI says `Razer Blade Pro 17` and its driver resource is
`NormalDriver_PID0256Drv`, so the old middleware name is not identity evidence.

## Performance and fans

Product 598 offers Balanced (raw 0) and Custom (raw 4). Only Balanced is
offered on battery. Balanced declares 2300–4300 RPM (default 2900), and fixed
fans and curves are limited to that range and to the limits the firmware
reports. Custom declares 2300–4300 RPM (default 2900), but Synapse forces
Automatic fans there, so Custom has no manual fan targets.

CPU Boost (level 3) is not offered. The performance page gives the Custom
selector no level table, so its CPU slider stops at 2 and shows no Boost tag.
The files declare a 0–3 table but never read it. They also contain no EC
version condition: the middleware can read the EC version, but its only use is
a BIOS update prompt that this product does not enable. Razer's EC update
article for CPU Boost is for RZ09-0330, not this model.

Preset and level changes use `0D/02`, `0D/82`, `0D/07` and `0D/87` with
profile 1, CPU zone 1 and GPU zone 2. They need full-power AC, checked with a
fresh `07/8C` read.

## Lighting and keys

Keyboard brightness uses `03/83` and `03/03`. The logo offers Off, Static and
Breathing. Off, Static, Breathing, Spectrum and Wave use the `03/0A` setter
from this product's own encoder. No effect getter exists, so the effect stays
OpenBlade intent. No upstream project was pinned for this model.

The product's own Fn list is F1–F12 and the four arrows, which is the Legacy
default Fn layer. Gaming Mode is host-managed: the default profile declares
it, the middleware builds host key mappings for it, and every branch that
would write Gaming Mode to the firmware is closed.

## Not admitted

Synapse 598 does not configure a charge limit, Battery Saver, HyperBoost,
Maximum Fans, Silent, Turbo, Gaming or Creator presets, vapor-chamber
lighting, local dimming, a startup animation or THX. Synapse shows a GPU
mode control, but the BIOS has it only as a hidden setup option that is read before
Windows starts, so OpenBlade offers no control. The
Wattage module's native `SetGPUValue` call is not replicated. SnapTap is
declared, but no reviewed Razer keyboard-driver profile exists for `0256`.
Function Key Primary has the same gap.

## Gaps

BIOS 1.06 has a [firmware record](../evidence/source-reviewed-blades/2026-12-22-rz09-0329-bios-firmware.json). No keyboard MCU image
was reviewed, so MCU lighting, keyboard frames and Fan Stop stay unadmitted.
Driver-catalog applicability is `NotEstablished` for every artifact. Preset
changes, fan handback, lighting, the Fn layer, Gaming Mode and sleep behavior
still need a test on this laptop.
