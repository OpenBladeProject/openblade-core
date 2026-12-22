# Blade Stealth 13 Late 2019 (RZ09-0310)

This review covers the exact Synapse product 586 files. Physical validation is
pending. The
[evidence manifest](../evidence/source-reviewed-blades/2026-12-22-rz09-0310-024a.json)
records the file hashes, offsets and short excerpts, and the
[effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0310-024a-keyboard-effects.json)
records the keyboard effects.

| Model | Exact system product | USB | Synapse | Presets in Synapse |
| --- | --- | --- | --- | --- |
| RZ09-0310 | `Razer Blade Stealth 13 Late 2019` | `1532:024A` | 586 | Balanced, Battery Saver, Gaming |

## Identity

Five public hardware reports pair the exact product name with USB `1532:024A`,
for example linuxhw/DMI report `12187748890F`. The RZ09-0310 model number also
covers the Early 2020 laptop with USB `1532:0252`, which has a different name
and its own [review](source-reviewed-rz09-0310-0252.md). Product 586's driver
resource is `NormalDriver_PID024aDrv`.

## Performance and fans

Product 586 offers Balanced (raw 0), Battery Saver (raw 3) and Gaming (raw 1).
Gaming is available on AC only. There is no Custom preset.

Synapse writes raw 3 for Battery Saver on AC and on battery. OpenBlade could turn
it on while the laptop runs on battery but not turn it off again, so Battery
Saver is not offered.

All three presets declare 2500–5500 RPM with a default of 4000. Fixed fans and
curves stay within the declared range and the limits the firmware reports.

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

Synapse 586 does not configure Custom CPU and GPU levels, a charge limit,
HyperBoost, Maximum Fans, Silent, GPU mode, local dimming, a startup animation
or THX. Gaming also triggers a native GPU overclock call in Synapse, which
OpenBlade does not make. SnapTap is declared, but no reviewed Razer
keyboard-driver profile exists for `024A`. Fan Stop is not established.

## Gaps

Razer publishes no BIOS or EC updater for this USB product, so no firmware was
reviewed. No keyboard MCU image was reviewed. Driver-catalog applicability is
`NotEstablished` for every artifact. Preset changes, fan handback, lighting,
the Fn layer, Gaming Mode and sleep behavior still need a test on this laptop.
