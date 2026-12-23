# Blade 15 Studio Edition Late 2019 (RZ09-03135)

This review covers the exact Synapse product 589 files. Physical validation is
pending. The [admission manifest](../evidence/source-reviewed-blades/2026-12-22-rz09-0313-024d.json)
records the file hashes, offsets and short excerpts, and the
[effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0313-024d-keyboard-effects.json)
records the keyboard effects.

| Model | Exact system product | USB | Synapse | Custom levels |
| --- | --- | --- | --- | --- |
| RZ09-03135 | `Blade 15 Studio Edition - Late 2019` | `1532:024D` | 589 | CPU/GPU 0–2 |

## Identity

One public DMI report gives this exact product name together with SKU
`RZ09-03135` and USB `1532:024D`. Razer's own BIOS 1.05 image confirms it: its
board table maps SSID `1A58:2008` to board CH541 and
`Blade 15 Studio Edition - Late 2019` (see the
[RZ09-0313 BIOS review](../evidence/source-reviewed-blades/2026-12-17-rz09-0313-bios-firmware.json)).

This laptop shares the model number RZ09-0313 with the
[Blade 15 Advanced](source-reviewed-rz09-0313.md) (`024B`, product 587). They
are separate products with separate Synapse files. The exact product name and
USB ID keep them apart.

## Performance and fans

Product 589 offers Balanced (raw 0) and Custom (raw 4). Only Balanced is
offered on battery. Balanced declares 3700–5300 RPM (default 4500), and fixed
fans and curves are limited to that range and to the limits the firmware
reports. Custom declares 4000–5300 RPM (default 4600), but Synapse forces
Automatic fans there, so Custom has no manual fan targets.

The performance page draws Custom with the Low/Medium/High toggle, so CPU
Boost (level 3) is not offered. No EC version condition exists in these files.

Preset and level changes use `0D/02`, `0D/82`, `0D/07` and `0D/87` with
profile 1, CPU zone 1 and GPU zone 2. They need full-power AC, checked with a
fresh `07/8C` read.

## Lighting and keys

Keyboard brightness uses `03/83` and `03/03`. The logo is not offered: this
product's logo effect list is empty in both the middleware and the UI, and the
UI hides the control when it is. Off, Static, Breathing, Spectrum and Wave use
the `03/0A` setter from this product's own encoder. No effect getter exists,
so the effect stays OpenBlade intent. No upstream project was pinned for this
model.

The product's own Fn list is F1–F12 and the four arrows, which is the Legacy
default Fn layer. Gaming Mode is host-managed: the default profile declares
it, the middleware builds host key mappings for it, and every branch that
would write Gaming Mode to the firmware is closed.

## Not admitted

Synapse 589 does not configure a charge limit, Battery Saver, HyperBoost,
Maximum Fans, Silent, Turbo, Gaming or Creator presets, vapor-chamber
lighting, local dimming, a startup animation or THX. It has no GPU mode
control. The Wattage module's native `SetGPUValue` call is not replicated.
SnapTap is declared, but no reviewed Razer keyboard-driver profile exists for
`024D`. Function Key Primary has the same gap.

## Gaps

BIOS 1.05 has a [firmware record](../evidence/source-reviewed-blades/2026-12-22-rz09-0313-024d-bios-firmware.json). No keyboard MCU
image was reviewed, so MCU lighting, keyboard frames and Fan Stop stay
unadmitted. Driver-catalog applicability is `NotEstablished` for every
artifact. Preset changes, fan handback, lighting, the Fn layer, Gaming Mode
and sleep behavior still need a test on this laptop.
