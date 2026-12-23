# Blade 15 Advanced Early 2019 (RZ09-0288)

This review covers the exact Synapse product 570 files. Physical validation is
pending. The
[review record](../evidence/source-reviewed-blades/2026-12-22-rz09-0288.json) lists the file hashes, offsets and short
excerpts, and the [effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0288-keyboard-effects.json) covers the
keyboard effects. BIOS 1.05 has a [firmware record](../evidence/source-reviewed-blades/2026-12-22-rz09-0288-bios-firmware.json).

| Model | Exact system product | USB | Synapse |
| --- | --- | --- | --- |
| RZ09-0288, Blade 15 Advanced (Early 2019) | `Blade` | `1532:023A` | 570 |

## Identity

Three public DMI reports give manufacturer `Razer`, product `Blade` and an
RZ09-0288 SKU together with USB `1532:023A`. Product 570 declares the
`NormalDriver_PID023aDrv` resource.

Windows reports the plain name `Blade` for this laptop and for several others,
including admitted [RZ09-0301](source-reviewed-rz09-0301.md) (`0245`). OpenBlade
therefore needs both the exact name and USB `1532:023A` before it selects a
model. The SKU is diagnostic only.

## Performance and fans

| Preset | Raw value | Power | Fixed fans and curves | Default |
| --- | --- | --- | --- | --- |
| Balanced | 0 | AC and battery | 3700–5300 RPM on AC | 4500 RPM |
| Creator | 2 | AC | 4000–5300 RPM | 4600 RPM |
| Gaming | 1 | AC | 4000–5300 RPM | 4600 RPM |

Synapse writes presets with `0D/02` and reads them with `0D/82`, profile 1, for
the CPU and GPU fan zones. Fixed targets use `0D/01` and `0D/81`. A fresh
`0D/83` read gives the limits the firmware reports for the current preset.
Reports are 90 bytes on interface 2. OpenBlade uses the range in the
table or the firmware's, whichever is narrower. Preset changes need external
power and a fresh `07/8C` read.

## Lighting and keys

Keyboard brightness uses `03/83` and `03/03`. The logo offers Static, Breathing
and Off. Synapse hides the logo control on the Mercury White edition, where a
logo change may have no visible effect. Off, Static, Breathing, Spectrum and
Wave are available through the `03/0A` setter. No effect getter exists, so the effect stays
OpenBlade intent.

The default Fn layer is F1–F12, the four arrows, and Fn+Delete for Insert.
Gaming Mode is host-managed. The default profile declares it, the middleware
builds host key mappings for it, and every branch that would write Gaming Mode
to the firmware is closed for this product.

## Not admitted

Product 570 does not configure Custom levels, CPU Boost, a charge limit, Battery
Saver, HyperBoost, Maximum Fans, Silent, Turbo, vapor-chamber
lighting, local dimming, a startup animation or THX. It has no GPU mode
control. In Gaming, Synapse also applies GPU and memory clock offsets through
its native library. OpenBlade does not repeat that, so Gaming may run at lower
clocks than under Synapse.

## Gaps

No keyboard MCU image was reviewed, so MCU lighting and keyboard frames stay
unadmitted. Fan Stop has no reviewed EC contract. SnapTap is declared in the
default profile, but no reviewed Razer keyboard-driver profile exists for
`023A`; Function Key Primary and Driver mode have the same gap. Driver-catalog
applicability is `NotEstablished` for every artifact. Preset
changes, fan handback, lighting, the Fn layer, Gaming Mode and sleep behavior
still need a test on this laptop.
