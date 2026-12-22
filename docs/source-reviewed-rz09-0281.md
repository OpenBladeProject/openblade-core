# Blade Stealth 13 Early 2019 (RZ09-0281)

This review covers the exact Synapse product 569 files. Physical validation is
pending. The
[evidence manifest](../evidence/source-reviewed-blades/2026-12-22-rz09-0281.json)
records the file hashes, offsets and short excerpts, and the
[effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0281-keyboard-effects.json)
records the keyboard effects.

| Model | Exact system product | USB | Synapse | Presets in Synapse |
| --- | --- | --- | --- | --- |
| RZ09-0281 | `Blade Stealth` | `1532:0239` | 569 | Balanced, Creator, Low Power |

## Identity

Four public hardware reports pair the product name with USB `1532:0239`, for
example linuxhw/DMI report `1A059483BA61`. The BIOS 1.06 updater carries the
same name. Razer also used the plain name `Blade Stealth` on older laptops, so
the USB product must match too. Product 569's driver resource is
`NormalDriver_PID0239Drv`.

## Performance and fans

Product 569 offers Balanced (raw 0), Creator and Low Power (raw 3). Creator is
available on AC only.

Synapse turns Creator into Gaming just before the write, so its Creator is raw 1.
OpenBlade offers it as Gaming. In EC firmware 1.02 modes 0 and 1 are identical, so
Gaming may behave like Balanced; the files do not prove which EC mode each preset
selects.

Synapse writes raw 3 for Low Power on AC and on battery. OpenBlade could turn
it on while the laptop runs on battery but not turn it off again, so it is not offered.

Balanced and Creator declare 2200–5300 RPM and Low Power 2200–5500 RPM, all
with a default of 3800. The interface bundle lists 2200–5500 RPM for all three.
OpenBlade uses 2200–5300 RPM for Balanced and Gaming, which is also inside both
fan tables of EC 1.02. It always stays within the limits the firmware reports.

Preset and fan changes use profile 1 with `0D/02`, `0D/82`, `0D/01` and
`0D/81`. Synapse asks the firmware which fan zones exist, while OpenBlade
always uses the CPU and GPU zones. The zone list of this laptop was not read.
Changes need full-power AC, checked with a fresh `07/8C` read.

When Synapse exits on battery it writes raw 6 on any laptop. OpenBlade shows that
as Balanced, and changing the preset on AC leaves it.

## Lighting and keys

Keyboard brightness uses `03/83` and `03/03`. The keyboard is one lighting zone
and there is no logo control. Synapse offers Static, Breathing and Spectrum
through `03/0A`, and the encoder also has Off. It does not offer Wave,
so OpenBlade does not either. The laptop cannot report its effect, so OpenBlade
shows the one it last set.

The product's own Fn list is F1–F12, the four arrows and Fn+Delete for Insert,
the same layer as RZ09-0370. Gaming Mode is host-managed: the default profile
declares it, the middleware builds host key mappings for it, and every branch
that would write Gaming Mode to the firmware is closed.

## Not available

Synapse 569 does not configure Custom CPU and GPU levels, a charge limit,
HyperBoost, Maximum Fans, Silent, GPU mode, local dimming, a startup animation
or THX. Creator also triggers a native GPU overclock call in Synapse, which
OpenBlade does not make. SnapTap is declared, but no reviewed Razer
keyboard-driver profile exists for `0239`. Fan Stop is not established.

## Gaps

BIOS 1.06 and EC 1.02 have a [firmware record](../evidence/source-reviewed-blades/2026-12-22-rz09-0281-bios-firmware.json). Both
updaters carry extra bytes after the Razer signature, so they fail signature
checks as downloaded. No keyboard
MCU image was reviewed. Driver-catalog applicability is `NotEstablished` for
every artifact. Preset changes, fan handback, lighting, the Fn layer, Gaming
Mode and sleep behavior still need a test on this laptop.
