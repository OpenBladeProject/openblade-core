# Blade 15 Mercury White 2018 (RZ09-0238, 0240)

This review covers the exact Synapse product 576 files. Physical validation is
pending. The [review record](../evidence/source-reviewed-blades/2026-12-22-rz09-0238-0240.json) lists the file hashes, offsets and short
excerpts, and the [effect review](../evidence/source-reviewed-blades/2026-12-22-rz09-0238-0240-keyboard-effects.json) covers the
keyboard effects. The [firmware record](../evidence/source-reviewed-blades/2026-12-22-rz09-0238-0233-bios-firmware.json) covers BIOS
1.08 and EC 1.03.

| Model | Exact system product | USB | Synapse |
| --- | --- | --- | --- |
| RZ09-0238, Blade 15 Mercury White (2018) | `Blade` | `1532:0240` | 576 |

## Identity

One public hardware report gives manufacturer `Razer` and product `Blade`
together with USB `1532:0240`. Product 576 declares the
`NormalDriver_PID0240Drv` resource.

The number comes from Razer's support page
[At a Glance: Razer Blade 15" Advanced (2018) | RZ09-0238x](https://mysupport.razer.com/app/answers/detail/a_id/2572)
(updated 13 May 2026). It names RZ09-02385 and RZ09-02386 and lists two finishes,
black and Mercury White, but not which part number is white. OpenRazer calls
`1532:0240` the Blade 15 Mercury (2018). The [black laptop](source-reviewed-rz09-0238-0233.md)
is `0233`.

Windows reports the plain name `Blade` for this laptop and for several others,
including admitted [RZ09-0301](source-reviewed-rz09-0301.md) (`0245`). OpenBlade
therefore needs both the exact name and USB `1532:0240` before it selects a
model. The SKU is diagnostic only.

## Performance and fans

| Preset | Raw value | Power | Fixed fans and curves | Synapse range |
| --- | --- | --- | --- | --- |
| Balanced | 0 | AC and battery | 4000–5000 RPM on AC | 3500–5700 RPM |
| Gaming | 1 | AC | 4500–5000 RPM | 4500–5700 RPM |

Razer's EC firmware 1.03 for RZ09-02385 and RZ09-02386 never runs manual fans above
5000 RPM. It also raises low targets, to 4000 RPM in one mode and 4500 RPM in
the next on some boards. OpenBlade uses the range that works in both the EC and
Synapse. The files do not show which EC mode each preset selects, so the
narrower limits apply. OpenBlade also stays inside the limits the laptop
returns from `0D/83`. No Razer firmware file names `0240` itself.

The two halves of the product disagree about the second preset. The UI and the
default profile call it Gaming (raw 1). The middleware list calls it Creator
(raw 2). A user can only pick Gaming, and the middleware converts that choice
to raw 1. It uses Creator when it reads the fan limits at startup. Creator is
therefore not offered.

Synapse writes presets with `0D/02` and reads them with `0D/82`, profile 1, for
the CPU and GPU fan zones. Fixed targets use `0D/01` and `0D/81`. A fresh
`0D/83` read gives the limits the firmware reports for the current preset.
Reports are 90 bytes on interface 2.

## Lighting and keys

Keyboard brightness uses `03/83` and `03/03`. There is no logo control:
the files list logo effects, but Synapse hides the control when the SKU selects
the Mercury White edition, and OpenRazer creates no logo control for `0240`. Off, Static, Breathing, Spectrum and Wave are
available through the `03/0A` setter. No effect getter exists, so the effect stays
OpenBlade intent.

The default Fn layer is F1–F12, the four arrows, and Fn+Delete for Insert.
Gaming Mode is host-managed. The default profile declares it, the middleware
builds host key mappings for it, and every branch that would write Gaming Mode
to the firmware is closed for this product.

## Not available

Product 576 does not configure Custom levels, CPU Boost, a charge limit, Battery
Saver, HyperBoost, Maximum Fans, Silent, Turbo, vapor-chamber
lighting, local dimming, a startup animation or THX. It has no GPU mode
control. In Gaming, Synapse also applies GPU and memory clock offsets through
its native library; OpenBlade does not repeat that, so Gaming may
run at lower clocks than under Synapse.

## Gaps

No keyboard MCU image was reviewed, so MCU lighting and keyboard frames stay
unadmitted. Fan Stop has no reviewed EC contract. SnapTap is declared in the
default profile, but no reviewed Razer keyboard-driver profile exists for
`0240`; Function Key Primary and Driver mode have the same gap. Driver-catalog
applicability is `NotEstablished` for every artifact. Preset changes,
fan handback, lighting, the Fn layer, Gaming Mode and sleep behavior still need a
test on this laptop.

This laptop and the other RZ09-0238 share a model number, and the app's status
carries only that number. The app therefore shows the laptop's name and number but
no USB identity, and the default Fn layer does not start here. The service knows
the USB product, so exported diagnostics name the exact laptop.
