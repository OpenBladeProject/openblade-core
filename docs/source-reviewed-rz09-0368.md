# Blade Pro 17 Early 2021 (RZ09-0368)

This review covers the exact Synapse product 622 files. Physical validation is
pending. The [admission manifest](../evidence/source-reviewed-blades/2026-12-22-rz09-0368.json)
records the file hashes, offsets and short excerpts, and the
[effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0368-keyboard-effects.json)
records the keyboard effects.

| Model | Exact system product | USB | Synapse | Custom levels |
| --- | --- | --- | --- | --- |
| RZ09-0368 | `Blade Pro 17 (Early 2021) - RZ09-0368` | `1532:026E` | 622 | CPU 0–3, GPU 0–2 |

## Identity

One [public hardware report](https://linux-hardware.org/?probe=1411f4a86e) gives
the exact product name and USB `1532:026E` on the same machine. Product 622's
UI says `Razer Blade Pro 17` and its driver resource is
`NormalDriver_PID026eDrv`. Its guide link points at product 651 and its
middleware support link at a Blade 15, so neither link is identity evidence.

## Performance and fans

Product 622 offers Balanced (raw 0) and Custom (raw 4). Only Balanced is
offered on battery. Balanced declares 2300–4300 RPM (default 2900), and fixed
fans and curves are limited to that range and to the limits the firmware
reports. Custom declares 2300–4300 RPM (default 2900), but Synapse forces
Automatic fans there, so Custom has no manual fan targets.

CPU Boost (level 3) is offered. The performance page passes the 0–3 CPU table
to the Custom selector without a condition, and the slider then shows the Boost
tag. No EC version condition exists in these files. No EC image was reviewed,
so firmware support for level 3 rests on Synapse alone.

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

Synapse 622 does not configure a charge limit, Battery Saver, HyperBoost,
Maximum Fans, Silent, Turbo, Gaming or Creator presets, vapor-chamber
lighting, local dimming, a startup animation or THX. GPU mode is declared and
shown by Synapse, but switching stays `ObservedOnly`, as on RZ09-0301. The
Wattage module's native `SetGPUValue` call is not replicated. SnapTap is
declared, but no reviewed Razer keyboard-driver profile exists for `026E`.
Function Key Primary has the same gap.

## Gaps

No BIOS, EC or keyboard MCU image for this model was available to this review.
No keyboard MCU image was reviewed, so MCU lighting, keyboard frames and Fan
Stop stay unadmitted. Driver-catalog applicability is `NotEstablished` for
every artifact. Preset changes, fan handback, lighting, the Fn layer, Gaming
Mode and sleep behavior still need a test on this laptop.
