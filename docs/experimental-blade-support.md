<a id="experimental-blade-support"></a>

# Source-reviewed Blade support

English | [简体中文](zh-CN/experimental-blade-support.md) | [Русский](ru-RU/experimental-blade-support.md)

[User guide](README.md) · [Find your model](../README.md#supported-laptops) · [Available controls](#available-controls) · [If controls pause](#if-controls-pause)

These 38 laptops are officially supported using reviewed exact-model
Synapse and upstream sources. OpenBlade recognizes them automatically in both
stable and pre-release builds. Physical validation is tracked separately for each
model and feature; source-reviewed support does not claim complete hardware
testing. RZ09-0581 and RZ09-0528 retain their separately physically validated
support. The limits and remaining experimental features below still apply.

Stop/Auto supports eight model families in USB-C Balanced. See the
[model and EC version coverage](fan-stop-model-coverage.md) for the exact list.
The seven additions use separately reviewed firmware contracts and have not
been physically tested. They require the reviewed InpOut driver already
installed; PawnIO supplies CPU temperatures only.

## Lighting coverage

| Models | Lighting controls |
| --- | --- |
| RZ09-0287, RZ09-0314, RZ09-0330, RZ09-0508 | Keyboard brightness; logo Off, Static and Breathing |
| RZ09-0238 (black), RZ09-0288, RZ09-0313, RZ09-0329, RZ09-0367, RZ09-0368, RZ09-0370, RZ09-0406, RZ09-0409, RZ09-0582 | Brightness; keyboard Off, Static, Breathing, Spectrum and Wave; logo Off, Static and Breathing. The keyboard does not report its current effect, so a profile with an effect re-applies it on power, profile and resume changes. |
| RZ09-0238 (Mercury White), RZ09-03135, RZ09-0485 | The same keyboard effects and brightness, without logo controls |
| RZ09-0270, RZ09-0281, RZ09-0310, RZ09-03102, RZ09-0327, RZ09-0410 | Brightness; keyboard Off, Static, Breathing and Spectrum. Synapse has no Wave on these laptops. |
| RZ09-0300, RZ09-0351, RZ09-0369 | Keyboard brightness |
| RZ09-0301 | Brightness; keyboard Off, Static, Breathing, Spectrum, Wave, Fire, Wheel, Starlight, Tidal, Ambient Awareness and Audio Meter; logo controls |
| RZ09-0421 | Brightness; keyboard Off, Breathing, Spectrum, Wave, Fire, Wheel, Starlight, Tidal, Ambient Awareness and Audio Meter |
| RZ09-0423, RZ09-0427 | Brightness; keyboard Off, Static, Breathing, Spectrum, Wave, Fire, Wheel, Starlight, Tidal, Ambient Awareness and Audio Meter; logo controls |
| RZ09-0510 | Brightness; keyboard Off, Breathing and Wave; logo controls |
| RZ09-0509 | Brightness; keyboard Off, Static, Breathing and Wave; logo controls |
| RZ09-0529 | All twelve Synapse-listed keyboard effects, with host-rendered effects also on the vapor chamber; per-key editor and animation import; Off, brightness and logo; vapor chamber enabled and touchpad-status indicator ([details](rz09-0529-lighting-expansion.md)) |

The seven MCU-backed additions support random, single-color and dual-color
Breathing, and both Wave directions. RZ09-0301 also retains independent
brightness/logo editing and existing field-only profiles. On RZ09-0301,
RZ09-0421, RZ09-0423 and RZ09-0427, OpenBlade draws Fire, Wheel, Starlight and
Tidal across the keyboard, and Ambient Awareness and Audio Meter in one color.
If another app or the firmware changes the keyboard effect, OpenBlade stops
drawing; choose an effect to continue. If the lighting recovery record is
damaged, OpenBlade blocks every lighting change on these laptops until its
protected data storage is repaired. Reactive and Ripple need a reviewed key
map and remain unavailable. Host-drawn effects on RZ09-0509 and RZ09-0510 are
not established. The added controls
use exact-model source evidence; physical validation remains pending. Existing
lighting backends retain their own admission. See the
[lighting review](source-reviewed-lighting.md) for all profiles, MCU-first
and upstream evidence, frame/input mapping and remaining gaps.

## Available controls

Current fixed-speed and curve presets, ranges and power limits for every model
are listed in the [complete fan review](source-reviewed-thermal-967.md).

| Laptop | Model number | Controls |
| --- | --- | --- |
| Blade 14 (2025) | `RZ09-0530` | Balanced, Silent, Maximum Power, battery modes, Custom levels, fixed fans and curves, GPU core and memory clock offsets, keyboard and logo lighting, 50–100% charge limits, experimental temporary full charge, optional [THX audio](thx-audio.md) with a supported installed stack |
| Blade 16 (2023) | `RZ09-0483` | Performance and Custom levels with CPU Boost, HyperBoost with or without the cooling pad, fixed and maximum fans, host curves in Balanced/Silent/Performance/Custom on confirmed full-power AC, keyboard and logo lighting, 50–100% charge limits |
| Blade 14 (2023) | `RZ09-0482` | Balanced, Silent, Custom levels, HyperBoost with or without the cooling pad, fixed and maximum fans, host curves in Balanced/Silent/Custom on confirmed full-power AC, keyboard and logo lighting, 50–100% charge limits |
| Blade 18 (2023) | `RZ09-0484` | Performance and Custom levels, including every CPU Boost/GPU level combination and High/High, linked fixed fans in Balanced/Silent, fan curves in Balanced/Silent and Custom Maximum Fans, keyboard and logo lighting, 50–100% charge limits |
| Blade 15 Base (Early 2020) | `RZ09-0328` | Balanced, Silent, Performance (Gaming), Creator and Custom levels, fixed fans and curves, single-zone keyboard lighting |

On confirmed full-power AC, host curves cover Balanced/Silent/Custom on RZ09-0482
and Balanced/Silent/Performance/Custom on RZ09-0483. HyperBoost is excluded.
Their existing Fixed presets and battery fixed targets retain their scope;
curves are unavailable on battery or limited external power. Missing CPU
temperature holds 5000 RPM. Physical curve validation remains pending; see the
[range and source review](source-reviewed-thermal-967.md#static-target-backends).

### Additional 2024/2025 models

| Laptop | Model number | Controls |
| --- | --- | --- |
| Blade 18 (2025) | `RZ09-0529` | Balanced, Silent, Turbo, Maximum Power, Battery Saver, Custom CPU and GPU Low/Medium/High/Boost, Automatic, fixed fans and curves, GPU core and memory clock offsets, charge limits 50–80% in 5% steps or protection off, experimental temporary full charge |
| Blade 14 (2024) | `RZ09-0508` | Balanced, Silent, Turbo, Custom Low/Medium/High with CPU Boost, Automatic, fixed fans and curves, Maximum Fans, charge limits 50–80% in 5% steps or protection off, experimental temporary full charge |
| Blade 16 (2024) | `RZ09-0510` | Balanced, Silent, Turbo, Custom Low/Medium/High with CPU Boost, Automatic, fixed fans and curves, Maximum Fans, HyperBoost with or without the cooling pad, charge limits 50–80% in 5% steps or protection off, experimental temporary full charge |
| Blade 18 (2024) | `RZ09-0509` | Balanced, Silent, Turbo, Custom Low/Medium/High with CPU Boost, Automatic, fixed fans and curves, Maximum Fans, charge limits 50–80% in 5% steps or protection off, experimental temporary full charge |

All four offer Custom CPU/GPU Low, Medium and High. Blade 14 (2024),
Blade 16 (2024) and Blade 18 (2024) also offer CPU Boost. Blade 18 (2025) offers Boost for both the
CPU and the GPU; Synapse calls this level Max.

All four offer Balanced on battery. The other listed presets require confirmed
full-power AC, except Battery Saver on Blade 18 (2025), which is a battery mode.
Temporary full charge on all four works as it does on Blade 18 (2023): it needs an active
charge limit, and other Power Mode Control options, including Maximum Fans, must be off.
Fixed speeds and curves follow the [per-preset fan review](source-reviewed-thermal-967.md).
See the [exact-model admission guide](source-reviewed-blade-models.md) for the other controls and evidence.

### GPU clock offsets

RZ09-0529, RZ09-0530 and RZ09-0582 offer the GPU core and memory clock offsets on confirmed
external power, including limited adapters; the control is hidden and new offsets
are refused on battery. Synapse enables its NVIDIA overclock panel for products
711, 709 and 737 with core -1000 to 400 MHz and memory -1000 to 3000 MHz in 1 MHz
steps; the pinned Synapse files are listed in each model's diagnostics evidence.
OpenBlade writes through the NVIDIA driver, never through the laptop firmware,
and applies the intersection of that envelope and the range the driver reports.
Synapse also hides the panel when the adapter is below its recommended wattage;
OpenBlade keeps the same external-power rule it uses on RZ09-0581 and RZ09-0528,
so the offsets stay available on a limited adapter. Switching to battery stops
OpenBlade managing the offsets; it does not write them back to 0. After an
interrupted GPU write, a power-source change first reads the offsets from the
driver. If the driver cannot be read, OpenBlade writes no offsets and keeps
managing them. The power change clears the unconfirmed-change notice, and
OpenBlade reads the driver again when the GPU is next in use.

Synapse applies the envelope per product, with no GPU-name check, and so does
OpenBlade: the laptop's single NVIDIA GPU can be tuned whenever its driver
reports clock-offset ranges, within both the driver's range and this envelope.
The product 711 VBIOS update list (RTX 5070, 5080, 5090, matched by substring;
`main.1f8e0c604f19af3ea24c.js`, SHA-256
`C8C0C794D6D01867CD9C6020869808428B81CB98AE297E46EC700F3B935BFF7E`)
corroborates the RZ09-0529 configurations; product 709 lists no GPU. The same
applies to every GPU variant of RZ09-0581 and RZ09-0528. If the driver reports
that offsets are not supported, they are unavailable, and performance changes
and HyperBoost restores apply without them. Physical validation on RZ09-0581
and RZ09-0528 covers only their RTX 5090 Laptop GPU. The other GPUs, and
RZ09-0529, RZ09-0530 and RZ09-0582, are source-reviewed; physical validation is pending.

### Additional 2021/2022 models

| Laptop | Model number | Controls |
| --- | --- | --- |
| Blade 14 (2022) | `RZ09-0427` | Balanced, Silent, Custom CPU Low/Medium/High/Boost and GPU Low/Medium/High, Automatic, fixed fans and curves, charge limits 50–80% in 5% steps or protection off |
| Blade 15 (2022) | `RZ09-0421` | Balanced, Silent, Custom CPU Low/Medium/High/Boost and GPU Low/Medium/High, Automatic, fixed fans and curves, charge limits 50–80% in 5% steps or protection off |
| Blade 17 (2022) | `RZ09-0423` | Balanced, Silent, Custom CPU Low/Medium/High/Boost and GPU Low/Medium/High, Automatic, fixed fans and curves, charge limits 50–80% in 5% steps or protection off |
| Blade 14 (2021) | `RZ09-0370` | Balanced and Custom CPU Low/Medium/High/Boost and GPU Low/Medium/High on full-power AC, Automatic fans, fixed speeds of 3300–5400 RPM and curves in Balanced; no charge-limit controls |

Charge limits require the reviewed firmware updates for the 2022 models and a
successful fresh charge-state read before a change. See the linked review for Razer firmware
updates; OpenBlade does not update firmware automatically.

The three 2022 models also offer Balanced on battery; Silent and Custom require
confirmed full-power AC. The 2021 model's admitted thermal controls require AC.
Fixed speeds and curves follow the [per-preset fan review](source-reviewed-thermal-967.md).

Neither OpenBlade nor Synapse has a Maximum Fans switch for the Blade 14 (2021); Custom keeps Automatic fans.
The function-key choice (F1–F12 or multimedia keys first) is unavailable on this model. Synapse applies it by remapping keys in software; the reviewed sources show no firmware setting for it ([function-key review](../evidence/source-reviewed-blades/2026-12-09-rz09-0370-function-key-primary.json)).
See the [2021/2022 source review](source-reviewed-blades-2021-2022.md) for the other controls and firmware evidence.

### Additional 2019/2020 models

| Laptop | Model number | Controls |
| --- | --- | --- |
| [Blade 15 Advanced (Mid 2019)](source-reviewed-rz09-0301.md) | `RZ09-0301` | Balanced/Custom CPU/GPU levels; Balanced fixed fans and curves on full-power AC; brightness and logo |
| Blade 15 Base (2019) | `RZ09-0300` | Balanced, Gaming and Creator on full-power AC, Automatic, fixed fans and curves |
| Blade 15 Advanced (Early 2020) | `RZ09-0330` | Balanced and Custom CPU/GPU Low/Medium/High on full-power AC, Automatic, fixed fans and curves |
| Blade 15 Base (Late 2020) | `RZ09-0351` | Balanced, Gaming and Creator on full-power AC, Automatic, fixed fans and curves |

These three models offer Balanced with Automatic fans on battery. AC performance
changes require a fresh successful adapter-power read and agreement with Windows
power status. If fans are manual, explicitly select Automatic and confirm
handback before changing performance. Charge limits, Silent,
Maximum Fans, HyperBoost and driver/THX integrations remain unavailable.
The Advanced model's CPU Boost requires an EC prerequisite that OpenBlade cannot
yet verify, so its CPU choices stop at High. Gaming on the 2019 Base selects the
reviewed HID preset; it does not apply Synapse's additional native GPU overclock.
Physical validation remains pending. See the
[2019/2020 source review](source-reviewed-blades-2019-2020.md) for evidence and
reviewed candidates that still lack an exact Windows identity.

### Blade 15 Base Early 2021

| Laptop | Model | Available controls |
| --- | --- | --- |
| Blade 15 Base (Early 2021) | `RZ09-0369` | Balanced, Gaming and Creator on full-power AC; Automatic, fixed fans and curves at 4200–5400 RPM; keyboard brightness |

It follows the Blade 15 Base (2019) rules above: Balanced with Automatic fans on
battery, and the same adapter and fan checks before AC performance changes.
Synapse has no Silent or Custom mode for this model. Charge limits, Maximum
Fans, logo lighting, HyperBoost and driver/THX integrations are unavailable.
Physical validation is pending. See the
[RZ09-0369 source review](source-reviewed-blades-issue-1023.md).

### Blade 15 Advanced Mid 2021 and Blade Pro 17 2019

| Laptop | Model | Available controls |
| --- | --- | --- |
| Blade 15 Advanced (Mid 2021) | `RZ09-0409` | Balanced/Custom on full-power AC; CPU Low/Medium/High/Boost, GPU Low/Medium/High; Automatic, fixed fans and curves |
| Blade Pro 17 (2019) | `RZ09-0287` | Balanced/Custom on full-power AC; CPU/GPU Low/Medium/High; Automatic, fixed fans and curves |
| Blade Pro 17 (Late 2019) | `RZ09-0314` | Balanced/Custom on full-power AC; CPU/GPU Low/Medium/High; Automatic, fixed fans and curves |
| Blade 15 Advanced (Late 2019) | `RZ09-0313` | Balanced/Custom on full-power AC; CPU/GPU Low/Medium/High; Automatic, fixed fans and curves; Gaming Mode can block the Windows key and Alt+Tab |

Fixed fans and curves are available in Balanced. Preset changes from manual
control require Automatic handback to preserve range continuity.
Physical validation is pending. See the [exact-model review](source-reviewed-blades-issue-949.md)
for source pins and limits for RZ09-0409, RZ09-0287 and RZ09-0314, and the
[RZ09-0313 review](source-reviewed-rz09-0313.md) for RZ09-0313.

### Blade 17 Mid 2021

| Laptop | Model | Available controls |
| --- | --- | --- |
| Blade 17 (Mid 2021) | `RZ09-0406` | Balanced/Custom on full-power AC; CPU Low/Medium/High/Boost, GPU Low/Medium/High; Automatic, fixed fans and curves at 2300–4300 RPM in Balanced; keyboard brightness; keyboard Off, Static, Breathing, Spectrum and Wave; logo Off, Static and Breathing |

It follows the Blade 15 Advanced (Mid 2021) rules above, using its own fan
range. Charge limits, Maximum Fans, HyperBoost and
driver/THX integrations are unavailable. Physical validation is pending. See the
[RZ09-0406 source review](source-reviewed-blades-issue-1048.md).

<a id="december-2026-models"></a>

### Models added in 0.91.0

Physical validation is pending on all of these laptops.

| Laptop | Model number | Performance modes and manual fan ranges |
| --- | --- | --- |
| [Blade 18 (2026)](source-reviewed-rz09-0582.md) | `RZ09-0582` | Balanced 3400–5200, Silent 3400–3800, Turbo and Maximum Power 3300–5400 RPM; Custom CPU/GPU Low/Medium/High/Boost at 4000–5300 RPM; Balanced (3400–5200 RPM) and Battery Saver on battery; GPU core and memory clock offsets; charge limits 50–80% in 5% steps or protection off; experimental temporary full charge |
| [Blade 15 (2023)](source-reviewed-rz09-0485.md) | `RZ09-0485` | Balanced and Silent 3400–5200 RPM; Custom CPU Low/Medium/High/Boost and GPU Low/Medium/High; charge limits 50–80% in 5% steps or protection off |
| [Blade 15 Base (Mid 2021)](source-reviewed-rz09-0410.md) | `RZ09-0410` | Balanced 4200–5400, Gaming and Creator 4800–5400 RPM |
| [Blade 15 Advanced (Early 2021)](source-reviewed-rz09-0367.md) | `RZ09-0367` | Balanced 3700–5300 RPM; Custom CPU Low/Medium/High/Boost and GPU Low/Medium/High |
| [Blade Pro 17 (Early 2021)](source-reviewed-rz09-0368.md) | `RZ09-0368` | Balanced 2300–4300 RPM; Custom CPU Low/Medium/High/Boost and GPU Low/Medium/High |
| [Blade Pro 17 (Early 2020)](source-reviewed-rz09-0329.md) | `RZ09-0329` | Balanced 2300–4300 RPM; Custom CPU/GPU Low/Medium/High |
| [Blade Stealth 13 (Early 2020)](source-reviewed-rz09-0310-0252.md) | `RZ09-03102` | Balanced and Gaming 2500–5500 RPM |
| [Blade Stealth 13 (Late 2020)](source-reviewed-rz09-0327.md) | `RZ09-0327` | Balanced and Gaming 2500–5500 RPM |
| [Blade 15 Advanced (Early 2019)](source-reviewed-rz09-0288.md) | `RZ09-0288` | Balanced 3700–5300, Gaming and Creator 4000–5300 RPM |
| [Blade 15 Studio Edition (Late 2019)](source-reviewed-rz09-0313-024d.md) | `RZ09-03135` | Balanced 3700–5300 RPM; Custom CPU/GPU Low/Medium/High |
| [Blade Stealth 13 (Early 2019)](source-reviewed-rz09-0281.md) | `RZ09-0281` | Balanced and Gaming 2200–5300 RPM. Synapse calls Gaming "Creator". |
| [Blade Stealth 13 (Late 2019)](source-reviewed-rz09-0310-024a.md) | `RZ09-0310` | Balanced and Gaming 2500–5500 RPM |
| Blade 15 Advanced (2018): [black](source-reviewed-rz09-0238-0233.md), [Mercury White](source-reviewed-rz09-0238-0240.md) | `RZ09-0238` | Balanced 4000–5000, Gaming 4500–5000 RPM |
| [Blade 15 Base (2018)](source-reviewed-rz09-0270.md) | `RZ09-0270` | Balanced 3700–5300, Gaming 4000–5300 RPM |

All of them have Automatic fans, and fixed fans and curves in the modes with a
range above. Custom keeps Automatic fans, except on Blade 18 (2026). Performance and fan
changes need the charger, and the laptop runs Balanced on battery. Blade 18 (2026)
also offers Balanced with a fixed fan speed, and Battery Saver, on battery.
Return the fans to Automatic before you change the performance mode.

Gaming Mode can block the Windows key and Alt+Tab on every laptop in the table
except Blade 18 (2026). Razer's default Fn shortcuts are available on all of them except
RZ09-0238: its two versions share a model number, and OpenBlade cannot tell them
apart for this yet.

Gaming selects the laptop's built-in mode. Synapse also raises the GPU clocks on some of
these laptops; OpenBlade does not. Battery Saver is not available on the Blade
Stealth 13. Blade 15 (2023) has no Maximum Fans. OpenBlade doesn't show the GPU
mode or panel mode on these laptops.

The following detailed control notes apply to the earlier five models.

Close Synapse before using these controls, or use
[Synapse Blade Blocker](synapse-blade-blocker.md) after checking its model coverage
and applying the patch. OpenBlade checks the adapter's reported wattage before
external-power performance or fan changes. A confirmed limited adapter allows
Balanced and returning fans to Automatic; other external-power thermal changes
wait for confirmed full power. Battery fixed targets are available only on the models and presets listed in
the [fan review](source-reviewed-thermal-967.md). Blade 18 also offers linked fixed fans
in Silent on full power. Fixed speed on a limited adapter is not
yet supported for these models. If wattage cannot be confirmed,
the change is blocked. The Blade 14 (2025) also offers
Battery Saver and Battery Balanced on battery power.

- Fixed fan targets cover 2,000–5,000 RPM on the Blade 16 (2023), and
  2,200–5,000 RPM on the Blade 14 (2023). The Blade 18 (2023) offers one
  2,200–3,800 RPM control for both fans in Balanced, and 2,200–5,300 RPM in Silent; its firmware holds both at 3,800 RPM or less.
  Fan curves run in Balanced or Silent and preserve the separate fan target requests. Missing
  temperature readings hold the maximum target. [Source recovery](blade18-source-feature-recovery.md#temperature-source-recovery)
  has not established a standalone Blade 18 CPU-temperature provider; variable
  curves remain unverified where neither known Windows counter works.
- Maximum Fans is a separate Custom-mode switch on the Blade 14 (2023),
  Blade 16 (2023) and Blade 18 (2023). Select Automatic fans before turning it on. Maximum Fans cannot
  change while another
  Power Mode Control option is on, such as CPU Boost, local dimming or temporary full charge.
  Turn that option off in Synapse first. OpenBlade turns Maximum Fans off before leaving
  Custom or starting HyperBoost, and turns it back on when HyperBoost ends.
- Custom CPU/GPU levels are Low, Medium, and High. The Blade 16 (2023) also
  offers CPU Boost and High/High. Blade 18 (2023) offers all twelve CPU/GPU
  combinations, including Boost/Medium and High/High, using Synapse's independent
  level controls. On Blade 18, entering Custom returns fans to Automatic; the
  saved fan setting remains available when returning to an admitted preset.
  Blade 16 (2023) and Blade 14 (2023) preserve readable fixed fans when entering
  Custom or changing CPU/GPU levels. If CPU overclocking was left on in Synapse,
  entering Custom in OpenBlade replaces its CPU level with the one you choose.
  OpenBlade does not change Synapse's voltage and power settings here.
- RZ09-0328 uses single-zone RGB lighting; Wave and logo controls are not
  supported. The newer models offer brightness, built-in effects, and logo
  lighting. Static RGB on both Blade 14 models, Blade 16 (2023), and Blade 18 (2023) is one color
  across the keyboard. Blade 18 also accepts per-key colors and sequence playback
  from classic Keyboard .chroma imports.
  Firmware idle fade can restore the built-in effect; select Static again to repaint.
  Some firmware returns the Wave effect without its direction. OpenBlade keeps
  the complete lighting setting unavailable and can directly apply another
  built-in effect or logo setting. Wave writes include the requested direction;
  readback confirms only the effect and brightness when direction is omitted.
  Host-rendered effects require a complete, restorable baseline; select a
  readable built-in effect first. See [compact Wave readback](compact-wave-readback.md)
  for source evidence and model coverage.
  Both Blade 14 models, Blade 16 (2023), and Blade 18 (2023) offer whole-keyboard Ambient Awareness
  and Audio Meter.
  Both Blade 14 models and Blade 16 (2023) also offer single- and dual-color
  Breathing, leftward Wave, Fire, Wheel, Starlight and Tidal as
  [software grid effects](blade14-lighting-parity.md). Blade 14 (2025) also offers
  Reactive, Ripple and imported Keyboard .chroma sequences using its
  [firmware-derived key map](blade14-keymap.md). The keyboard's own edition
  selects the matching firmware map, including regional Enter, backslash, Alt,
  ISO and Japanese keys. Space is not part of these effects. If the edition
  cannot be read, keys whose addresses differ between firmware maps do not
  trigger these effects.
  RZ09-0328 offers random or single-color Breathing. Additional Synapse
  effects observed for the Blade 18 are recorded in diagnostics. Blade 18 also
  offers experimental Fire, clockwise or counterclockwise Wheel, and Starlight.
  Fire repeats a short recorded sample; Wheel plays a recorded cycle. Starlight
  uses the shared twinkle pattern over this model's RGB cells. Reactive, Ripple
  and Tidal use [recovered Synapse definitions](blade18-spatial-lighting.md).
  Blade 18 also offers single- and dual-color Breathing and leftward Wave as
  host-rendered patterns. See the same guide for timing and import limits.
  The physical keyboard region selects the matching Synapse map, including
  regional Enter, backslash, Alt, ISO and Japanese keys. If the region cannot be
  read, keys with conflicting regional bindings do not trigger these effects.
- Blade 18 startup animation is available experimentally after its state can be
  read. Each change is checked by a fresh readback.
- Blade 18 Gaming Mode can block the Windows key and Alt+Tab while
  OpenBlade is running. Blocking applies to all keyboards, as it does with
  Gaming Mode on Blade 15 Advanced (Late 2019). See the
  [source recovery notes](blade18-source-feature-recovery.md) for remaining gaps.
- Every laptop on this page except RZ09-0238 offers its own [default Synapse Fn shortcuts](synapse-default-fn-layer.md#per-product-shortcuts):
  F1–F12 and the arrows on all of them, Fn+Delete on many, and Fn+P
  (performance), Fn+R (refresh rate) and Fn+T (touchpad) on 2022 and later
  models. These are source-backed; behavior on each laptop still needs testing.
  With another keyboard connected, Fn+P, Fn+R and Fn+T still work but also
  type their letter, and the other Fn shortcuts are off.
- Blade 14 (2023), Blade 16 (2023) and Blade 16 (2024) offer HyperBoost on
  full-power AC, with or without the Razer Laptop Cooling Pad. They require MCU
  firmware 1.1.1.3 or later on the Blade 14, 1.5.0.0 or later on the Blade 16
  (2023), and 1.3.0.0 or later on the Blade 16 (2024). Like Synapse, OpenBlade
  doesn't start HyperBoost on Blade 16 configurations whose system SKU Synapse
  excludes; you can still turn it off there. On battery, HyperBoost ends in
  Balanced, and your plugged-in mode returns when you plug in again.
  Blade 18 (2023) remains observed-only: turn HyperBoost off in Synapse before
  changing performance.
- Charge limits use 1% steps; 100% turns protection off. The Blade 15 does not
  support charge limits. Blade 18, Blade 14 (2024 and 2025) and Blade 16 (2024) also offer
  experimental temporary full charge after valid state readback. Enabling it requires an active charge limit; other
  Power Mode Control options must be off. On Blade 18 (2025 and 2026) and Blade 14 (2025), Synapse can
  turn on local dimming, one of those options, to follow Windows HDR. If Synapse is running,
  turn off Windows HDR, close Synapse, then retry. On Blade 16 (2024) and Blade 18 (2024) with
  a mini-LED display, [turn off local dimming](#local-dimming-on-blade-16-2024-and-blade-18-2024)
  on the Display page first. Physical validation on the 2024 models is pending.

Battery changes on these profiles and the seven newer limiter profiles share a
bounded confirmation window: only GETs returning the exact pre-write raw byte
are retried, up to nine reads 250 ms apart, without repeating the SET. A different
value, invalid or failed read, cancellation or exhausted window pauses writes.
The older profiles retain their required echoed SET acknowledgment; the seven
newer profiles accept an optional returned-state byte. Independent requested-state
readback remains required. This software tolerance does not establish firmware
latency on every model.

## GPU mode and panel mode

The Display page shows these settings as the laptop reports them. The value can
differ from the mode in use, for example before a restart.

| Setting | Laptops | Values |
| --- | --- | --- |
| GPU mode | `RZ09-0330`, `RZ09-0421`, `RZ09-0423`, `RZ09-0427`, `RZ09-0484`, `RZ09-0508`, `RZ09-0509`, `RZ09-0510`, `RZ09-0529` | NVIDIA Optimus, Dedicated GPU only or Advanced Optimus |
| Panel mode | `RZ09-0484` and `RZ09-0510` when the laptop reports a mini-LED display | 3840 × 2400 at 120 Hz or 1920 × 1200 at 240 Hz |
| Panel mode | `RZ09-0529` | 3840 × 2400 at 240 Hz or 1920 × 1200 at 440 Hz |

OpenBlade reads each value once when it connects to the laptop and again after
sleep. **Unknown** means the laptop didn't return a value OpenBlade recognizes;
other controls keep working. The page names NVIDIA Control Panel when Synapse
sends owners of that laptop there to change the mode.

OpenBlade can't change either setting. Synapse's commands are known, but how to
recover if the display stays dark after a change is not. See the
[source review](../evidence/source-reviewed-blades/2026-12-22-gpu-and-panel-mode-readouts.json)
for the pinned Synapse files and open questions. Physical validation is pending.

## Synapse features shown without controls

OpenBlade reports these Synapse features in diagnostics. Synapse changes them
through its own native components, so OpenBlade doesn't change them. Use
Synapse for these settings.

| Feature | Laptops | What Synapse offers |
| --- | --- | --- |
| CPU power limit | `RZ09-0508`, `RZ09-0530` | 45–95 W in Custom |
| CPU power limits (PL1, PL2, time window) | `RZ09-0483`, `RZ09-0484`, `RZ09-0510`, `RZ09-0509`, `RZ09-0529`, `RZ09-0582` | PL1 1–190 W, PL2 1–200 W with an on/off switch, 0.125 W steps; time window 1–128 s; default PL2 160 W, PL1 120 W, 56 s |
| Gaming-mode GPU overclock | `RZ09-0300`, `RZ09-0351`, `RZ09-0369`, `RZ09-0328`, `RZ09-0238`, `RZ09-0270`, `RZ09-0281`, `RZ09-0288`, `RZ09-0310`, `RZ09-03102`, `RZ09-0327`, `RZ09-0410` | Gaming adds the laptop's stored GPU and memory overclock |
| Local dimming | `RZ09-0530`, `RZ09-0528`, `RZ09-0581`, `RZ09-0582` | Follows the Windows HDR setting |

The ranges listed for the Intel models come from the RZ09-0510, RZ09-0509,
RZ09-0529 and RZ09-0582 settings pages. RZ09-0483 and RZ09-0484 share the defaults, but their
own ranges weren't reviewed, so diagnostics report them as unknown rather than
assume them from other models. On RZ09-0482, Synapse's power-limit control
adjusts the CPU curve optimizer instead, so no power limit is listed.

### Local dimming on Blade 16 (2024) and Blade 18 (2024)

On `RZ09-0510` and `RZ09-0509`, the Display page shows **Local dimming** with a
**Turn off** button when the laptop reports a mini-LED display and local dimming
is on. OpenBlade can only turn local dimming off. It doesn't do so while Maximum
Fans or Synapse's own CPU boost setting is on (this is not OpenBlade's Custom CPU
Boost level). The card names the setting; turn it off in Synapse, then try again.
OpenBlade's own Maximum Fans and Balanced changes also wait while local dimming
is on, so with both on, change one of them in Synapse. Each change is checked by
a fresh readback. If the result can't be confirmed, laptop controls pause until
you check the display and select **Resume laptop controls**.

See the [source review](../evidence/source-reviewed-blades/2026-11-20-observed-features-and-local-dimming.json)
for the pinned Synapse files. Physical validation is pending.

## Windows Dynamic Lighting

On Blade 18 (2025), Blade 18 (2024), Blade 16 (2024), Blade 14 (2025) and
Blade 16 (2025), Windows Dynamic Lighting can override OpenBlade keyboard
lighting while it is on. OpenBlade then shows a notice on the Lighting page;
its lighting controls stay available. On Blade 18 (2025) this also covers the
Vapor chamber. If your OpenBlade lighting doesn't show, turn off **Use Dynamic
Lighting on my devices** in **Settings > Personalization > Dynamic Lighting**.
The notice has not yet been checked on these laptops. See the
[advisory review](source-reviewed-blade-models.md#windows-dynamic-lighting-advisory)
for the evidence.

## Send a useful test report

The earlier five models also offer [SnapTap](snap-tap.md#supported-driver-profiles) through
the Windows-hook backend or their own reviewed Razer keyboard filters and the
shared control driver. The Razer backend remains experimental on these models.
If the Razer stack is missing, use **Install driver**; OpenBlade checks Windows
Update first and can use the model's pinned package after an initial search finds
no suitable offers. Synapse is not required. SnapTap's physical validation is
separate from these models' firmware controls.

1. Install the complete [current release](https://github.com/OpenBladeProject/openblade-core/releases).
   Note the version and detected model in **About**.
2. Use **About → Export diagnostics** to save a baseline ZIP.
3. Try one setting. Record the power source, starting setting, requested setting,
   time, and visible result.
4. Return to the starting setting and check the result. Export diagnostics again.
5. Review the ZIPs and attach them with your observations to the
   [support testing issue](https://github.com/OpenBladeProject/openblade-core/issues/741).

Stay with the laptop during sleep/resume testing so you can resume it and check
the result. Reports stay local until you share them. You do not need to test every setting
or combination; report a specific problem if one appears.

## If controls pause

Export diagnostics, then choose **Resume laptop controls** in the notice.
OpenBlade checks the laptop and reads its current settings. After a successful
check, choose the setting again; the previous request is not replayed. For
lighting, select a lighting setting or change the active profile's lighting.
Failed checks keep controls paused.

A thermal-only pause does not require unrelated charge-limit or temporary full
charge readings. Only a temporary full charge change that may have been sent needs
a fresh reading of that setting. Pending battery operations still require their own
confirmed readback.

On RZ09-0529, RZ09-0530 and RZ09-0582, GPU clock offsets that were already applied stay in
place while controls are paused, and new offsets, including a reset to 0, wait
until controls resume. If the resume check cannot confirm the offsets of an
interrupted change, OpenBlade sends them again with your next GPU or performance
change.

The [implementation reference](experimental-blade-reference.md) contains protocol
limits, diagnostic fields, and upstream sources.
