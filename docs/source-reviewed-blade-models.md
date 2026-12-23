# Source-reviewed additional Blade models

The later [CPU undervolting review](cpu-undervolting.md) adds live Voltage Optimizer control for the exact 2023 and 2024 Blade 14 profiles through their reviewed, already running AMD stack.

The later [performance and fan review](source-reviewed-thermal-967.md) expands manual fan admission and adds exact presets. Fan exclusions below describe the original admission.

The later [lighting review](source-reviewed-lighting.md) adds bounded lighting controls to these profiles. Lighting exclusions below describe the original admission.

The later [GPU mode and panel mode review](experimental-blade-support.md#gpu-mode-and-panel-mode) adds read-only GPU mode on eight of these profiles and read-only panel mode on RZ09-0510 and RZ09-0529.

OpenBlade officially supports the additional exact-model profiles below using reviewed
Synapse definitions. Physical validation is a separate evidence status and remains
pending for these implementations. Source review does not establish measured fan
behavior, successful restoration on a laptop, or another model's capabilities.
The [support guide](experimental-blade-support.md) lists the earlier five
source-reviewed models and their different feature sets.

## 2024/2025 exact identity and initial controls

| Laptop | Exact Windows product name | USB identity | Synapse product | Initial controls |
| --- | --- | --- | --- | --- |
| Blade 18 (2025), RZ09-0529 | `Blade 18 - RZ09-0529` | `1532:02C7` | 711 | Balanced, Silent, Turbo, Maximum Power, Battery Saver, Custom CPU and GPU Low/Medium/High/Boost, Automatic fans, GPU core and memory clock offsets, bounded charge limits, experimental temporary full charge; no Maximum Fans |
| Blade 14 (2024), RZ09-0508 | `Blade 14 - RZ09-0508` | `1532:02B6` | 694 | Balanced, Silent, Turbo, Custom Low/Medium/High with CPU Boost, Automatic fans, Maximum Fans, bounded charge limits, experimental temporary full charge |
| Blade 16 (2024), RZ09-0510 | `Blade 16 - RZ09-0510` | `1532:02B7` | 695 | Balanced, Silent, Turbo, Custom Low/Medium/High with CPU Boost, Automatic fans, Maximum Fans, [HyperBoost](experimental-hyperboost-evidence.md#blade-16-2024-exact-synapse-definitions), bounded charge limits, experimental temporary full charge |
| Blade 18 (2024), RZ09-0509 | `Blade 18 - RZ09-0509` | `1532:02B8` | 696 | Balanced, Silent, Turbo, Custom Low/Medium/High with CPU Boost, Automatic fans, Maximum Fans, bounded charge limits, experimental temporary full charge |

All four offer battery Balanced. Other listed presets require confirmed full-power
AC, except Battery Saver on Blade 18 (2025), which is a battery mode. Turbo is
firmware mode 1; Maximum Power on product 711 is mode 2. Those modes remain
distinct. Battery Balanced uses mode 6. Custom CPU and GPU levels include Low (0), Medium (1) and High (2).
Blade 14 (2024), Blade 16 (2024) and Blade 18 (2024) additionally support CPU Boost
(3), established by their exact-model CPU selector and direct thermal setter path. Blade 18 (2025)
and Blade 18 (2026) support level 3 for the CPU and the GPU in every combination:
their own performance pages list Max as value 3 for both and send it through the
same level setter.

CPU level 4 is Synapse's overclocking level. On RZ09-0508, Synapse also stores it
for a CPU power limit in Custom. OpenBlade never writes it. When Synapse left it
active, the app shows "Unknown level" for the CPU and GPU, and the next level you
set replaces it, as Synapse's own CPU level setter does. Reapply restores your saved
levels. With the "Restore them" setting, OpenBlade does this once by itself after
Synapse is closed
([review](../evidence/source-reviewed-blades/2026-12-22-custom-stored-levels.json)).
The same applies to any stored pair that OpenBlade does not offer on a model, such as
Boost on RZ09-0330 ([comparison](../evidence/source-reviewed-blades/2026-12-22-custom-levels-by-model.json)).

Charge protection offers 50, 55, 60, 65, 70, 75 and 80 percent. The application's
100% selection disables protection; it does not admit enabled thresholds from
81% through 100% or intermediate one-percent values. Readback and restoration
retain the actual saved threshold and protection flag separately.

A successful charge-policy acknowledgment may be empty or contain one returned
state byte; it need not echo the request. Only an independent GET of the exact
requested raw byte confirms the change. If the exact pre-write byte persists,
OpenBlade allows up to nine reads, 250 ms apart, without repeating the SET.
Other mismatches or failed, invalid or canceled reads pause writes. The same
confirmation policy applies to the three 2022 limiter profiles below; firmware
latency on these models remains physically unverified.

Maximum Fans is available only on products 694, 695 and 696, in Custom. Its
whole-byte Power Mode Control write requires all other settings to be clear.
Leaving Custom clears an owned Maximum Fans setting through the guarded cleanup
path. Disable-only cleanup is also admitted on battery when Windows and firmware
agree on the power source; enabling Maximum Fans still requires full-power AC.
Automatic handback is supported; arbitrary fixed targets and fan curves
are not admitted. The vendor reads mode-specific fan ranges at runtime, and its
UI and middleware definitions need further reconciliation before those writes
can be implemented safely. If the current fan mode is manual, preset and Custom
changes are blocked until an explicit Automatic handback is confirmed. This is
a software admission boundary: the backend cannot yet confirm and restore the
mode-specific manual targets, rather than evidence of a firmware prerequisite.

## 2021/2022 exact identity and initial controls

| Laptop | Exact Windows product name | USB identity | Synapse product | Initial controls |
| --- | --- | --- | --- | --- |
| Blade 14 (2022), RZ09-0427 | `Blade 14 (2022) - RZ09-0427` | `1532:028C` | 652 | Balanced on AC/battery, Silent and Custom on full-power AC, CPU 0–3 including Boost, GPU 0–2, Automatic fans, bounded charge limits |
| Blade 15 (2022), RZ09-0421 | `Blade 15 (2022) - RZ09-0421` | `1532:028A` | 650 | Balanced on AC/battery, Silent and Custom on full-power AC, CPU 0–3 including Boost, GPU 0–2, Automatic fans, bounded charge limits |
| Blade 17 (2022), RZ09-0423 | `Blade 17 (2022) - RZ09-0423` | `1532:028B` | 651 | Balanced on AC/battery, Silent and Custom on full-power AC, CPU 0–3 including Boost, GPU 0–2, Automatic fans, bounded charge limits |
| Blade 14 (2021), RZ09-0370 | `Blade 14 - RZ09-0370` | `1532:0270` | 624 | Balanced and Custom on full-power AC only, CPU 0–3 including Boost, GPU 0–2, Automatic fans; no battery or charge-limit controls |

These four profiles retain independent exact host, HID and command admission.
The three 2022 profiles use firmware modes 0 (AC Balanced), 5 (Silent), 4
(Custom) and 6 (battery Balanced). The 2021 profile admits only modes 0 and 4
on AC. All four admit CPU Low/Medium/High/Boost (0–3) independently of GPU
Low/Medium/High (0–2). They admit no Turbo or Maximum Fans command.

Charge protection on the three 2022 profiles depends on the reviewed updated
firmware. The exact-model Razer update pages and signed carrier evidence are
recorded in the [2021/2022 review](source-reviewed-blades-2021-2022.md). A fresh
charge-state GET must succeed before each SET; unsupported or failed readback
blocks the write. Firmware version strings remain provenance, not a static BIOS
allowlist. OpenBlade does not update firmware automatically.

The three 2022 profiles offer charge limits 50–80% in 5% steps or protection
off, preserving the saved threshold and protection flag independently. RZ09-0370
has no admitted charge-limit contract. Fixed fan targets and curves remain
unavailable; an existing manual fan state requires explicit, confirmed Automatic
handback before performance changes because manual target restoration is not
established. None of these profiles admits lighting, HyperBoost or driver/THX
integration. Physical validation remains pending for each model and feature.

See the [2021/2022 source review](source-reviewed-blades-2021-2022.md) and its
[admission manifest](../evidence/source-reviewed-blades/2026-11-07-models-2021-2022.json)
for exact primary sources, full hashes and per-feature decisions. Those sources
were inspected as inert data; package presence does not establish API or setup
compatibility.

## 2019/2020 exact identity and initial controls

| Laptop | Exact Windows product name | USB identity | Synapse product | Initial controls |
| --- | --- | --- | --- | --- |
| Blade 15 Base (2019), RZ09-0300 | `Blade 15 Mid 2019-Base` | `1532:0246` | 582 | Full-power AC Balanced/Gaming/Creator, Automatic fans; battery Balanced |
| Blade 15 Advanced (Early 2020), RZ09-0330 | `Blade 15 Advanced Model (Early 2020) - RZ09-033` | `1532:0253` | 595 | Full-power AC Balanced/Custom, CPU/GPU 0–2, Automatic fans; battery Balanced |
| Blade 15 Base (Late 2020), RZ09-0351 | `Blade 15 Base Model (Late 2020)` | `1532:0268` | 616 | Full-power AC Balanced/Gaming/Creator, Automatic fans; battery Balanced |
| Blade 15 Base (Early 2021), RZ09-0369 | `Blade 15 Base Model (Early 2021) - RZ09-0369` | `1532:026F` | 623 | Full-power AC Balanced/Gaming/Creator, Automatic fans; battery Balanced ([review](source-reviewed-blades-issue-1023.md)) |

All four use query/write profile 1. Balanced is raw 0 on both AC and battery;
there is no raw-6 DC Balanced authority. The Base models use Gaming raw 1 and
Creator raw 2, without Custom or Silent. The Advanced model uses Custom raw 4,
CPU and GPU levels 0–2. CPU Boost raw 3 is observed in its source menu but remains
unavailable until an exact readable EC prerequisite can be established. The
vendor's EC update documentation does not supply that runtime read contract.

Each AC preset/level write requires a fresh valid firmware `07/8C` power response
and native Windows AC agreement. DC permits only Balanced raw 0 and Automatic
handback. Unsupported, unknown or failed power reads cannot grant writes. An
existing manual fan state needs explicit confirmed Automatic handback because
manual target restoration is unestablished. The 2019 Base's HID Gaming preset
does not grant the vendor native-library GPU overclock side effect.

Fixed fans, curves, charge limits, Maximum Fans, HyperBoost, lighting and driver
integration are not admitted. Physical validation remains pending. RZ09-0329
was reviewed as a candidate but lacks a pinned exact Windows product name and
was left out here. RZ09-0313 and RZ09-0329 were admitted later in their
own reviews ([RZ09-0313](source-reviewed-rz09-0313.md), [RZ09-0329](source-reviewed-rz09-0329.md)). No sibling or Studio identity is
inferred.
See the [2019/2020 source review](source-reviewed-blades-2019-2020.md) and its
[admission manifest](../evidence/source-reviewed-blades/2026-11-07-models-2019-2020.json).

## Issue 949 and the 2019 Blade Pro 17

| Laptop | Exact Windows product name | USB identity | Synapse product | Initial controls |
| --- | --- | --- | --- | --- |
| Blade 15 Advanced (Mid 2021), RZ09-0409 | `Blade 15 Advanced Model (Mid 2021) - RZ09-0409` | `1532:0276` | 630 | Full-power AC Balanced/Custom, CPU 0–3 including Boost, GPU 0–2, Automatic fans |
| Blade Pro 17 (2019), RZ09-0287 | `Blade Pro 17 (2019)` | `1532:0234` | 564 | Full-power AC Balanced/Custom, CPU/GPU 0–2, Automatic fans |
| Blade Pro 17 (Late 2019), RZ09-0314 | `Blade Pro 17 (Fall 2019)` | `1532:024C` | 588 | Full-power AC Balanced/Custom, CPU/GPU 0–2, Automatic fans |
| Blade 15 Advanced (Late 2019), RZ09-0313 | `Blade 15 Advanced Model - Late 2019` | `1532:024B` | 587 | Full-power AC Balanced/Custom, CPU/GPU 0–2, Automatic fans |

All three use thermal query/write profile 1 and raw modes 0 (Balanced) and 4
(Custom). Battery Automatic handback preserves Balanced raw 0. Their initial
controls do not include charge limits, manual fan targets, lighting, Maximum
Fans, HyperBoost or driver/audio integration. Physical validation is pending.
See the [exact-model review](source-reviewed-blades-issue-949.md) for source pins,
identity evidence, including the primary report for the late-2019 variant.

## Issue 1048: Blade 17 Mid 2021

| Laptop | Exact Windows product name | USB identity | Synapse product | Controls |
| --- | --- | --- | --- | --- |
| Blade 17 (Mid 2021), RZ09-0406 | `Blade 17 (Mid 2021) - RZ09-0406` | `1532:0279` | 633 | Full-power AC Balanced/Custom, CPU 0–3 including Boost, GPU 0–2, Automatic fans; Balanced fixed fans and curves at 2300–4300 RPM; keyboard brightness, logo and keyboard Off/Static/Breathing/Spectrum/Wave |

Product 633 runs the same command, policy and LED modules as product 630
(RZ09-0409) once build identifiers are normalized. Its own sources set the fan
range. See the [RZ09-0406 source review](source-reviewed-blades-issue-1048.md).

## December 2026: fifteen more laptops

| Laptop | Exact Windows product name | USB identity | Synapse product and review | Performance controls |
| --- | --- | --- | --- | --- |
| Blade 15 Advanced (2018), RZ09-0238 | `Blade` | `1532:0233` | [563](source-reviewed-rz09-0238-0233.md) | Balanced, Gaming; no Custom |
| Blade 15 Mercury White (2018), RZ09-0238 | `Blade` | `1532:0240` | [576](source-reviewed-rz09-0238-0240.md) | Balanced, Gaming; no Custom |
| Blade 15 Base (2018), RZ09-0270 | `Blade` | `1532:023B` | [571](source-reviewed-rz09-0270.md) | Balanced, Gaming; no Custom |
| Blade Stealth 13 (Early 2019), RZ09-0281 | `Blade Stealth` | `1532:0239` | [569](source-reviewed-rz09-0281.md) | Balanced, Gaming; no Custom |
| Blade 15 Advanced (Early 2019), RZ09-0288 | `Blade` | `1532:023A` | [570](source-reviewed-rz09-0288.md) | Balanced, Gaming, Creator; no Custom |
| Blade Stealth 13 (Late 2019), RZ09-0310 | `Razer Blade Stealth 13 Late 2019` | `1532:024A` | [586](source-reviewed-rz09-0310-024a.md) | Balanced, Gaming; no Custom |
| Blade 15 Studio Edition (Late 2019), RZ09-03135 | `Blade 15 Studio Edition - Late 2019` | `1532:024D` | [589](source-reviewed-rz09-0313-024d.md) | Balanced; Custom CPU/GPU 0–2 |
| Blade Stealth 13 (Early 2020), RZ09-03102 | `Blade Stealth 13 (Early 2020) - RZ09-0310` | `1532:0252` | [594](source-reviewed-rz09-0310-0252.md) | Balanced, Gaming; no Custom |
| Blade Pro 17 (Early 2020), RZ09-0329 | `Blade Pro 17 (Early 2020) - RZ09-0329` | `1532:0256` | [598](source-reviewed-rz09-0329.md) | Balanced; Custom CPU/GPU 0–2 |
| Blade Stealth 13 (Late 2020), RZ09-0327 | `Blade Stealth 13 (Late 2020) - RZ09-0327` | `1532:0259` | [601](source-reviewed-rz09-0327.md) | Balanced, Gaming; no Custom |
| Blade 15 Advanced (Early 2021), RZ09-0367 | `Blade 15 Advanced Model (Early 2021) - RZ09-036` | `1532:026D` | [621](source-reviewed-rz09-0367.md) | Balanced; Custom CPU 0–3, GPU 0–2 |
| Blade Pro 17 (Early 2021), RZ09-0368 | `Blade Pro 17 (Early 2021) - RZ09-0368` | `1532:026E` | [622](source-reviewed-rz09-0368.md) | Balanced; Custom CPU 0–3, GPU 0–2 |
| Blade 15 Base (Mid 2021), RZ09-0410 | `Blade 15 Base Model (Mid 2021) - RZ09-0410` | `1532:027A` | [634](source-reviewed-rz09-0410.md) | Balanced, Gaming, Creator; no Custom |
| Blade 15 (2023), RZ09-0485 | `Blade 15 - RZ09-0485` | `1532:029E` | [670](source-reviewed-rz09-0485.md) | Balanced, Silent; Custom CPU 0–3, GPU 0–2; battery Balanced raw 6; charge limits |
| Blade 18 (2026), RZ09-0582 | `Blade 18 - RZ09-0582` | `1532:02E1` | [737](source-reviewed-rz09-0582.md) | Balanced, Silent, Turbo, Maximum Power; Custom CPU/GPU 0–3; battery Balanced raw 6 and Battery Saver raw 3; charge limits, temporary full charge, clock offsets |

All use write profile 1. AC presets need external power; DC keeps Balanced
unless the table names a battery preset. Several of these laptops report the plain
name `Blade`, and some model numbers start with another laptop's number
(RZ09-0310 and RZ09-03102, RZ09-0313 and RZ09-03135). Selection therefore always
needs the exact Windows name and the exact USB product together.

RZ09-0238 covers two USB products. The service picks the laptop by its USB product
and names it in exported diagnostics. Service status carries only the model number,
so the app shows the name and number without a USB identity, and features that look
the laptop up by number, such as the default Fn layer, stay off for these two.

Four Blade Stealth 13 models also have Battery Saver (raw 3) in Synapse. It stays
observed only: OpenBlade could enter it on battery and not leave it. The Razer Book 13
(RZ09-0357, `1532:026A`) is not a Blade and is not admitted. Physical validation is
pending for all fifteen.

## Admission and recovery

Close Synapse before changing controls. Running Razer software does not stop
OpenBlade from recognizing the laptop or reading its state: these models use the
same advisory controller policy as the physically validated models, and the
service's own write gates decide which changes wait. Exact Razer manufacturer and product name
checks in both Windows registry sources, exact USB identity, responding interface,
and model-specific report geometry remain required. The reviewed vendor transport
uses 91-byte HID feature reports including the report ID and 90 protocol bytes.
Matching that geometry alone does not admit another model.

Every mutation retains the service's fresh controller, power, session and ownership checks,
independent readback where supported, durable restoration and stop-on-ambiguity
handling. Failed or uncertain submission pauses controls; recovery reads the
current state without replaying the request. See
[recovery instructions](experimental-blade-support.md#if-controls-pause).
BIOS and EC versions are provenance unless a reviewed command-specific restriction
requires otherwise; update listings alone do not establish a thermal-control
firmware floor.

The legacy `ExperimentalBlade` internal type names, IPC flags and
`experimental-support.json` diagnostic filename are retained for compatibility.
They do not change official support classification or weaken command admission.
This change requires a coordinated full installation when deployed, including
the service and Session Agent; a tray-only replacement is insufficient.

## Windows Dynamic Lighting advisory

Each listed keyboard exposes a HID LampArray (usage page `0x59`, usage `0x01`).
Windows Dynamic Lighting can drive that array without any OpenBlade command
observing it. On the reviewed images, a cleared LampArrayControl
`AutonomousMode` makes the keyboard show the LampArray buffer instead of
OpenBlade's staged frame while `0F/82` still reports mode 8, and releasing it
forces a persisted Spectrum. RZ09-0529 records this for the keyboard and the
Vapor chamber, and RZ09-0509 and RZ09-0510 record it for the keyboard.

| Model | USB ID | Evidence |
| --- | --- | --- |
| RZ09-0528 | `1532:02C6` | WinRT LampArray observation `evidence/legacy-captures/decoded/rz09-0528-pid-02c6-bios-2.02-lamp-array.json` (85-lamp keyboard array) |
| RZ09-0529 | `1532:02C7` | KI8110 1.07.00: LampArray collection at `0xEE30` (pinned 327-byte range), `AutonomousMode` at collection + `0x139`; buffer selection at copy helper `0x4B80`. `evidence/source-reviewed-blades/2026-11-13-rz09-0529-keyboard-frames.json` (`windowsDynamicLighting`) on `feat/rz09-0529-vapor-chamber-frames` |
| RZ09-0509 | `1532:02B8` | KI8100 1.01.00: LampArray collection at `0xEDE8`; buffer selection at copy helper `0x63A8`. `evidence/source-reviewed-blades/2026-11-19-rz09-0509-keyboard-frames.json` (`ownershipHazards.windowsDynamicLighting`) on `feat/mcu-frames-0301-0421-0423-0427` |
| RZ09-0510 | `1532:02B7` | SO6100 1.03.00: LampArray collection at `0x1023C`; buffer selection at copy helper `0x69EE`. `evidence/source-reviewed-blades/2026-11-19-rz09-0510-keyboard-frames.json` (`ownershipHazards.windowsDynamicLighting`) on `feat/mcu-frames-0301-0421-0423-0427` |
| RZ09-0530 | `1532:02C5` | PI4110 1.04.00: interface 3 report descriptor at `0xC30C` (327 bytes, usage page 89, usage 1, report IDs 1 to 6), `AutonomousMode` at collection + `0x139`. `evidence/source-reviewed-blades/2026-11-12-pi4110-keymap.json` |

Offsets are in the decoded image. RZ09-0530 has no reviewed runtime effect
beyond the descriptor. RZ09-0483 and RZ09-0581 are not listed because no
LampArray descriptor has been reviewed for them.

`WindowsDynamicLightingLampArrays` lists these models for the advisory only. It
does not advertise `LampArrayLightingAccess`: the explicit Windows Dynamic
Lighting delegation choice remains available on RZ09-0528 alone, unchanged.

The Session Agent of the active session observes the exact `1532` vendor and
listed product ID through WinRT `LampArray`, without requesting priority or
calling a mutation API. It also reads the global **Use Dynamic Lighting on my
devices** value, `AmbientLightingEnabled` under
`HKCU\Software\Microsoft\Lighting`. A turned-off switch or a completed
enumeration without the exact array reports `Off`. The switch on (or not
configured, the Windows default) with exactly one connected exact array reports
`MayControl`. `LampArray.IsEnabled` is not used: WinRT documents it as the
calling app's own update gate, which is true by default, and the RZ09-0528
observation above recorded `enabled: true` while the array was unavailable to
the probe. More than one exact array, a disconnected array, an unreadable
setting or a failed enumeration sends nothing. The agent reports only when its
advisory differs from the one the service publishes.

The service accepts a report only from the active local interactive session of
the active user, for the verified laptop whose exact model matches the report.
It binds the observation to that user and session: a user switch drops it, and
a lost session or a different laptop publishes `Unknown`. The advisory gates
nothing: lighting writes, host frames, renderer ownership, restoration and
suppressions behave exactly as without it, and the saved
`KeyboardLightingControlMode` stays unchanged. The tray shows a notice on the
Lighting page while the advisory is `MayControl`, unless the user already chose
Windows Dynamic Lighting.

Automatic ownership handling, such as blocking OpenBlade lighting while Windows
drives the keyboard, is deferred. No observed signal establishes ownership yet.
Designing it needs a read-only physical observation on an admitted laptop that
records the global switch, the per-device Dynamic Lighting toggle under
`HKCU\Software\Microsoft\Lighting\Devices`, and `LampArray.IsAvailable`, each
on and off. The advisory has not been physically validated on any listed model.

## Controls not admitted and remaining evidence

These profiles do not initially admit fixed fans, fan curves, HyperBoost, lighting,
custom RGB frames, spatial effects, startup animation or temporary full charge.
RZ09-0529 later admits temporary full charge from its own pinned product 711
sources ([review](../evidence/source-reviewed-blades/2026-11-19-temporary-full-charge-rz09-0529-0530.json)).
RZ09-0508, RZ09-0510 and RZ09-0509 also later admit it, each from its own pinned
product 694, 695 or 696 sources
([review](../evidence/source-reviewed-blades/2026-12-22-temporary-full-charge-rz09-0508-0509-0510.json)).
Physical validation is pending.
These profiles also do not admit Razer-driver SnapTap/function-row handling, keyboard driver
setup, native-brightness driver integration or THX integration. Reviewed vendor
package declarations do not establish a complete runtime or installation recipe.
No model inherits another laptop's key map, frame mask, driver stack or physical
validation results.

Synapse CPU power limits, the Gaming-mode GPU overclock on the 2019/2020 Base
models and HDR-coupled local dimming are reported as observed only; see
[Synapse features shown without controls](experimental-blade-support.md#synapse-features-shown-without-controls).
The Blade 16 (2024) and Blade 18 (2024) admit only the local dimming Clear on a
confirmed mini-LED panel.

Owner reports can establish the specific applied setting, independent readback,
restoration, adapter and battery behavior, and lifecycle conditions exercised.
Record those results per model and feature. An attended sleep/resume check needs
its own authorization; support classification does not authorize development-time
hardware writes or installations. Use the
[report workflow](experimental-blade-support.md#send-a-useful-test-report) for a
bounded observation and state any remaining uncertainty.

## Pinned primary sources

The [machine-readable admission manifest](../evidence/source-reviewed-blades/2026-11-07-models.json)
records full SHA-256 pins, identity evidence, command definitions and bounded
capabilities. The shortened pins below identify the reviewed primary files;
follow the manifest for full hashes. Vendor JavaScript was inspected as inert
data; it was not executed. Firmware packages or matching download names alone
were not used as proof of command semantics.

| Product | Source role | Exact primary source | SHA-256 prefix |
| --- | --- | --- | --- |
| 694 | Model and feature policy | [main.1b1b68e07824e5af9833.js](https://apps.razer.com/synapse/products/694/mw/main.1b1b68e07824e5af9833.js) | `F1AEEAFF4BBDB631` |
| 694 | Base command and transport | [rzDevice25.06135650b7453937e0e8.js](https://apps.razer.com/synapse/products/694/mw/rzDevice25.06135650b7453937e0e8.js) | `0E5BD5C21DD610E5` |
| 694 | Thermal policy | [6737.63910b6756fd6d249dc6.js](https://apps.razer.com/synapse/products/694/mw/6737.63910b6756fd6d249dc6.js) | `488D72368F0EBFB2` |
| 694 | Battery UI | [ui-main.415cc878.js](https://apps.razer.com/synapse/products/694/ui/static/js/main.415cc878.js) | `C22750AAD6E54EE8` |
| 695 | Model and feature policy | [main.27df2e7ddab0b6bc34cc.js](https://apps.razer.com/synapse/products/695/mw/main.27df2e7ddab0b6bc34cc.js) | `A12CD7047CC1CF09` |
| 695 | Base command and transport | [rzDevice25.60bfcef58690c8bb715d.js](https://apps.razer.com/synapse/products/695/mw/rzDevice25.60bfcef58690c8bb715d.js) | `2D69449422DAC50C` |
| 695 | Thermal policy | [6737.7ec91e479ef65c194b6c.js](https://apps.razer.com/synapse/products/695/mw/6737.7ec91e479ef65c194b6c.js) | `22D359EB7EDA08A9` |
| 695 | Battery UI | [ui-main.65ed4ee5.js](https://apps.razer.com/synapse/products/695/ui/static/js/main.65ed4ee5.js) | `74ECA71816B57B4C` |
| 696 | Model and feature policy | [main.ded18de8aee09a8f8238.js](https://apps.razer.com/synapse/products/696/mw/main.ded18de8aee09a8f8238.js) | `1A9CC3E1E8E28BB8` |
| 696 | Base command and transport | [rzDevice25.6339454cb5b2fe587300.js](https://apps.razer.com/synapse/products/696/mw/rzDevice25.6339454cb5b2fe587300.js) | `8780AA380D11665A` |
| 696 | Thermal policy | [6737.2463f7361e4d145671a2.js](https://apps.razer.com/synapse/products/696/mw/6737.2463f7361e4d145671a2.js) | `4EF6AFB6402DD50C` |
| 696 | Battery UI | [ui-main.cb24c0fc.js](https://apps.razer.com/synapse/products/696/ui/static/js/main.cb24c0fc.js) | `C882F2130FC41DC7` |
| 711 | Model and feature policy | [main.1f8e0c604f19af3ea24c.js](https://apps.razer.com/synapse/products/711/mw/main.1f8e0c604f19af3ea24c.js) | `C8C0C794D6D01867` |
| 711 | Base command and transport | [rzDevice25.c8da1ead63e6cf002d32.js](https://apps.razer.com/synapse/products/711/mw/rzDevice25.c8da1ead63e6cf002d32.js) | `02C55B78B3EABDCC` |
| 711 | Thermal policy | [6737.c63928b0e4fd1b7673b4.js](https://apps.razer.com/synapse/products/711/mw/6737.c63928b0e4fd1b7673b4.js) | `3EF16C0BEB5E8399` |
| 711 | Battery UI | [ui-892.12b29c32.chunk.js](https://apps.razer.com/synapse/products/711/ui/static/js/892.12b29c32.chunk.js) | `FE1298AD9FAAE663` |
