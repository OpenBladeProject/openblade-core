# Source-reviewed lighting coverage

The issue [#959](https://github.com/OpenBladeProject/openblade-core/issues/959)
diagnostics identify RZ09-0330 / `1532:0253`. Its thermal interface was admitted,
but the lighting factory rejected it before opening a lighting session. The
keyboard-driver messages concern SnapTap and function-row input handling.

This MCU-first pass covers all supported profiles, including brightness,
logo, effects, frames, input mapping, ownership and restoration. Where an exact
keyboard MCU was unavailable, the review checked pinned OpenRazer and OpenRGB
sources. Source review and physical validation remain separate. No hardware
control, driver installation or firmware updater execution was performed.

| Models | Lighting controls | Main evidence |
| --- | --- | --- |
| RZ09-0581, RZ09-0528 | Existing validated backends retain their own controls and admission | Own legacy evidence and regional MCU maps |
| RZ09-0483, RZ09-0482, RZ09-0530, RZ09-0484, RZ09-0328 | Existing source-reviewed backends retain their controls | Exact-model vendor/upstream definitions and available MCU proofs |
| RZ09-0287, RZ09-0314, RZ09-0330, RZ09-0370, RZ09-0409, RZ09-0508 | Independent keyboard brightness; logo Off, Static and Breathing | Exact Synapse LED getters/setters; upstream cross-check |
| RZ09-0406 | Independent keyboard brightness; keyboard Off, Static, Breathing, Spectrum and Wave without effect readback; logo Off, Static and Breathing | Exact Synapse 633 LED getters/setters, effect catalog and wired interface; LED-matrix modules identical to reviewed 630; no MCU image published or found ([effect review](../evidence/source-reviewed-blades/2026-12-05-rz09-0406-keyboard-effects.json)) |
| RZ09-0287, RZ09-0314, RZ09-0330, RZ09-0508 | Independent keyboard brightness; logo Off, Static and Breathing | Exact Synapse LED getters/setters; upstream cross-check |
| RZ09-0313 | Independent keyboard brightness; keyboard Off, Static, Breathing, Spectrum and Wave without effect readback, as for RZ09-0370; logo Off, Static and Breathing | Exact Synapse 587 effect encoder; pinned OpenRazer cross-check (OpenRGB native controller has no 024B entry); [effect review](../evidence/source-reviewed-blades/2026-12-17-rz09-0313-keyboard-effects.json) |
| RZ09-0238 (`0233`), RZ09-0288, RZ09-0329, RZ09-0367, RZ09-0368, RZ09-0582 | Independent keyboard brightness; keyboard Off, Static, Breathing, Spectrum and Wave without effect readback, as for RZ09-0370; logo Off, Static and Breathing. RZ09-0582 stores the logo in profile 1, the others in profile 0. | Each model's own Synapse effect encoder and effect list; the `2026-12-22-rz09-*-keyboard-effects.json` reviews listed in the ledger |
| RZ09-0238 (`0240`), RZ09-03135 | As above, without logo controls | As above. Synapse hides the logo control on the Mercury White laptop and has none on the Studio Edition. |
| RZ09-0270, RZ09-0281, RZ09-0310, RZ09-03102, RZ09-0327, RZ09-0410 | Independent keyboard brightness; keyboard Off, Static, Breathing and Spectrum without effect readback. Wave is not in these products' lists, so it is neither offered nor sent. | As above |
| RZ09-0370 | Independent keyboard brightness; keyboard Off, Static, Breathing, Spectrum and Wave without effect readback, so a profile with an effect re-applies it on power, profile and resume changes; logo Off, Static and Breathing | Exact Synapse 624 effect encoder; OpenRazer and OpenRGB cross-check; [effect review](../evidence/source-reviewed-blades/2026-12-03-rz09-0370-keyboard-effects.json) |
| RZ09-0409 | Independent keyboard brightness; keyboard Off, Static, Breathing, Spectrum and Wave without effect readback, as for RZ09-0370; logo Off, Static and Breathing | Exact Synapse 630 wired effect encoder; [effect review](../evidence/source-reviewed-blades/2026-12-02-rz09-0409-keyboard-effects.json); [wired source and USB trace](source-reviewed-blades-issue-949.md#exact-synapse-keyboard-lighting) |
| RZ09-0300, RZ09-0351, RZ09-0369, RZ09-0485 | Independent keyboard brightness | Exact vendor control list has no logo controls; logo control on RZ09-0485 is not established |
| RZ09-0301 | Brightness; keyboard Off, Static, Breathing, Spectrum and Wave; host-drawn Fire, Wheel, Starlight, Tidal, Ambient Awareness and Audio Meter; logo controls; independent field editing retained | Exact PID 0245 image embedded in the official keyboard updater |
| RZ09-0421 | Brightness; keyboard Off, Breathing, Spectrum and Wave; host-drawn Fire, Wheel, Starlight, Tidal, Ambient Awareness and Audio Meter | CH580 MCU and exact vendor definitions |
| RZ09-0423, RZ09-0427 | Brightness; keyboard Off, Static, Breathing, Spectrum and Wave; host-drawn Fire, Wheel, Starlight, Tidal, Ambient Awareness and Audio Meter; logo controls | DI780 and PI480 MCUs and exact vendor definitions |
| RZ09-0510 | Brightness; keyboard Off, Breathing and Wave; logo controls | SO6100 MCU and exact vendor definitions |
| RZ09-0509 | Brightness; keyboard Off, Static, Breathing and Wave; logo controls | KI8100 MCU and exact vendor definitions |
| RZ09-0529 | All twelve Synapse-listed keyboard effects, with host-rendered effects also on the VC; per-key editor and animation import; Off, brightness and logo; VC enabled and touchpad-status indicator | KI8110 MCU, exact product711 engine and regional maps; [expansion review](rz09-0529-lighting-expansion.md) |

All fifteen expanded profiles support independent brightness and available logo
editing, even when the keyboard effect is unknown. All seven MCU-backed additions support random, single-color and dual-color
Breathing, and both Wave directions. Static is unavailable on RZ09-0421 and
RZ09-0510 because their renderers can select a hidden palette instead of the
stored RGB returned by the getter. Native Spectrum remains observed-only on the three
newer images because its separate policy/palette is not reported. RZ09-0529
provides Spectrum through its software renderer instead.

The [complete per-model ledger](../evidence/source-reviewed-blades/2026-11-13-complete-lighting-pass.json)
records the admitted controls and remaining gaps. The
[MCU inventory](../evidence/source-reviewed-blades/2026-11-13-mcu-availability.json)
checks embedded updater resources as well as standalone files. Earlier review
records remain as history; the parameter/consumer follow-ups below refine their
initial admission decisions without changing their pinned source bytes.

RZ09-0581 also adds Fire as a deterministic software pattern through its own
6×17 canvas, regional MCU projection and existing frame transport. Its semantic
admission records `SoftwarePatternWithoutPhysicalValidation` and physical status
`Pending`. The original legacy-evidence oracle and known-answer wire frame are retained;
this does not inherit RZ09-0528's Fire oracle.

## Independent controls and RZ09-0330 BIOS/EC

Fifteen profiles expose independent brightness and available logo fields. Each
edited field has its own baseline and independent confirmation. A brightness
edit does not select an effect or rewrite the logo. A logo edit does not rewrite
brightness. Unknown fields remain unknown.

RZ09-0301 additionally has the MCU effect path below. Its field-only profiles
remain field-only, and old unmanaged profiles remain unmanaged. Selecting an
effect explicitly records keyboard-effect intent; firmware readback never
invents that intent. Profile/config schema 26, override schema 9 and profile
export schema 17 migrate old values with that marker false. The coordinated
product update uses service IPC 81; display-only Session IPC 2 remains unchanged.

For the eight profiles without an established MCU effect getter, the exact Synapse matrix
setter is `03/0A`. A matching effect getter is not established. RZ09-0370 and
RZ09-0409 admit that setter's built-in effects from their own exact product
reviews and keep the selected effect as OpenBlade intent; service IPC 91 reports
the missing effect readback in device status. The other six record their vendor
UI effects as observed features, without effect or RGB frame writes.

The [RZ09-0330 BIOS/EC review](../evidence/source-reviewed-blades/2026-11-13-rz09-0330-bios-ec-lighting.json)
inspects BIOS 1.06 and EC 1.01. The EC has a real Razer USB stack, but its active
descriptor identifies `1532:F003` (Razer EC), rather than keyboard `1532:0253`.
Its class-03 branch returns the staged request with success and a fresh checksum
without reading lighting state; class 0F is unsupported. Its HID descriptor also
differs from the required keyboard feature geometry. That echo is not a getter.

BIOS ACPI and other EC paths expose generic transfers, without an established
keyboard target or effect-state contract. No validated embedded keyboard image
was identified in this bounded inspection. The official index lists BIOS, EC
and Intel ME updates; this does not prove no other MCU source exists. The issue
archive reports EC 1.00, while the reviewed released image is 1.01. Neither
version string attests running bytes. This follow-up admits no new EC route.

## OpenRazer and OpenRGB fallback

The [pinned upstream review](../evidence/source-reviewed-blades/2026-11-13-upstream-lighting.json)
records immutable commits, source hashes and exact model paths. Both
[OpenRazer](https://github.com/openrazer/openrazer/blob/477f4d6d3ab7e9deb6310d5bd3742560c5cbe80d/daemon/openrazer_daemon/hardware/keyboards.py#L1894-L1908)
and [OpenRGB](https://github.com/CalcProgrammer1/OpenRGB/blob/4e7aa49d68aca6c959eb2a9b48a6d6fc35f744a6/Controllers/RazerController/RazerDevices.cpp#L3579-L3598)
identify keyboard `1532:0253` and declare legacy effects and 6×16 frame addressing.

Neither reviewed implementation supplies an independent current-effect or RGB
baseline. OpenRazer's matrix effect attributes are write-only; `getEffect`
returns daemon cache, and restoration replays remembered settings. OpenRGB's
`GetActiveMode` and `GetColor` return application memory; its Razer controller
does not save and restore the prior firmware effect. A submission acknowledgement
does not fill that gap. These findings leave the eight remaining models'
brightness/logo scope unchanged. RZ09-0301's new effects use its own MCU proof.

OpenRazer has exact PID definitions for all nine models in the MCU-availability audit;
OpenRGB has eight, with `02B6` absent. Base-model geometry/method declarations
differ, so generic upstream records do not override exact vendor definitions or
establish a physical input-to-light map. OpenRazer's alternate Blade brightness
API is recorded without replacing the reviewed Synapse brightness path.

## MCU parameters, transitions and recovery

The [six-MCU review](../evidence/source-reviewed-blades/2026-11-13-modern-mcu-lighting.json)
pins official carriers, embedded HEX members, decoded image hashes, USB identity,
dispatch and active renderer consumers. The
[color/Wave follow-up](../evidence/source-reviewed-blades/2026-11-13-mcu-color-wave-review.json)
adds setter shortcuts, color consumers and each selected vendor model's direction
labels. Leftward is wire 1; Rightward is wire 2, at speed 40. Unknown parameters
and other speeds are rejected.

RZ09-0301's [MCU proof](../evidence/source-reviewed-blades/2026-11-13-rz09-0301-lighting-mcu.json)
and [independent counterreview](../evidence/source-reviewed-blades/2026-11-13-rz09-0301-lighting-counterreview.json)
cover the image reconstructed from `DeviceUpdater.resources` in the official
RZ09-03017/03018 updater. Its active descriptor/configuration, dispatch and color
consumers were reviewed separately. A configurable PID template does not replace
fresh exact `1532:0245` runtime admission.

Bank 0 is active; bank 1 is saved and can disagree with active effects or
brightness. `0F/82` reads twelve payload bytes, including effect, direction/speed,
color count and RGB triples. This is configuration readback, not a measurement of
emitted light or an attestation of the installed MCU image.

- RZ09-0301, CH580, DI780 and PI480 use their selected `03/0A` setter. It clears
  custom ownership and activates saved LED 5 configuration, including brightness.
  OpenBlade confirms the effect, reads active brightness again and applies the
  requested brightness if needed. Static and colored Breathing copy colors
  directly; no intermediate effect is required.
- SO6100, KI8100 and KI8110 use `0F/02`, bank 0, LED 5. Their already-Off shortcut
  precedes custom ownership cleanup. Only that exact case uses a confirmed random
  Breathing-to-Off transition, with requested zero brightness applied first.
- Those three colored Breathing setters skip RGB changes when the color count is
  unchanged. Only a changed color at the same count uses a confirmed count-0
  random-Breathing bridge. KI8100 needs that bridge for a changed Static color;
  KI8110 updates Static RGB directly. Color-count changes remain direct.
- Mode 8 identifies custom output without pixels. A typed built-in destination
  can replace that known state directly. It never becomes a guessed framebuffer
  baseline, and mode 8 cannot confirm a submitted built-in destination.

Each submission retains exact-host, HID, controller, session, serialization and
fresh native-boundary admission. Failed or uncertain writes stop further writes;
recovery observes actual state and never replays a request. Field-only faults
recover from independently read fields without requiring an unrelated effect
baseline. Mixed obligations widen to full recovery; a field observation never
discharges an effect fault. A valid custom state may remain unknown in a fresh
recovery observation; its pixels are not fabricated.

## Frames and input mapping

RZ09-0301, RZ09-0421, RZ09-0423 and RZ09-0427 have an exact-image
[keyboard frame review](../evidence/source-reviewed-blades/2026-11-19-rz09-0301-keyboard-frames.json)
([0421](../evidence/source-reviewed-blades/2026-11-19-rz09-0421-keyboard-frames.json),
[0423](../evidence/source-reviewed-blades/2026-11-19-rz09-0423-keyboard-frames.json),
[0427](../evidence/source-reviewed-blades/2026-11-19-rz09-0427-keyboard-frames.json)).
They share one keyboard-only contract:

- Six `03/0B` rows, rows 0..5, each `[FF,row,0,15,RGB x16]` (52 bytes), fill
  keyboard staging. `0F/03` is never sent: its rows overflow the logo buffer.
- `0F/02 [0,5,8]` selects custom mode 8 on LED 5 only and persists nothing.
  `0F/82` must then report mode 8.
- Before the first write, OpenBlade journals the confirmed built-in baseline.
  It refuses a custom, Spectrum or mode 5/6/7 baseline because it cannot
  restore it exactly. An unreadable, corrupt or downgraded journal blocks every
  lighting change on these models, built-in effects included, until the
  protected data storage is repaired, as on RZ09-0529.
- Each later frame batch first rereads `0F/82`. Any mode other than 8 means a
  GPIO event or another controller changed the keyboard. Rendering stops with
  no further write and no restore, and the owner faults until the user chooses
  an effect. The same check precedes the normal restore. Ambient Awareness and
  Audio Meter select mode 8 only with their first frame; until then the reread
  before that frame, before a replacement and before release must still show
  the journaled baseline effect.
- A read refused before it reaches the keyboard (busy operation gate, canceled
  queue or closed session) skips that frame without a fault or journal change.
  After 5 seconds without a fresh read, rendering stops without a write. A
  read that may have reached the keyboard and failed stops at once.
- A GPIO event or MCU reset makes `0F/82` report the saved effect. When that
  equals the journaled baseline in mode and parameters, OpenBlade records it as
  externally restored to baseline. The pending journal then admits a new
  host-drawn owner with that same baseline, and the normal restore still writes
  the flag-clearing `03/0A` setter: after a GPIO event the custom frame can
  remain displayed while the saved mode is reported. This holds for any owner
  of a baseline for which mode 8 was selected, including a sampled owner
  released before its first frame and a journal left by an earlier run. Any
  other effect keeps the fault until the user chooses an effect.
- Restoration uses the legacy `03/0A` setters, which clear custom ownership.
  Brightness is reread after the effect and written only if the setter changed it.

Fire, Wheel, Starlight and Tidal render on the 6x16 grid. Ambient Awareness and
Audio Meter render uniform frames. Reactive, Ripple and sequences remain
observed-only because none of the four has a reviewed input-to-light map.
Breathing, Wave and Spectrum keep their built-in setters.

RZ09-0509 and RZ09-0510
([0509](../evidence/source-reviewed-blades/2026-11-19-rz09-0509-keyboard-frames.json),
[0510](../evidence/source-reviewed-blades/2026-11-19-rz09-0510-keyboard-frames.json))
share the row transport, but their LampArray AutonomousMode handler selects the
displayed buffer, so their frames are not established. For every other new MCU
record, neither mode 8 nor application memory reconstructs pixels.

For the existing RZ09-0482/RZ09-0483 grid backends, the additional
[PI490](../evidence/source-reviewed-blades/2026-11-13-rz09-0482-descriptor-followup.json)
and [SO690](../evidence/source-reviewed-blades/2026-11-13-rz09-0483-descriptor-followup.json)
inspection pins selected descriptor tables, lookup paths and RGB consumers.
Auxiliary routing, full command-copy linkage, Windows input bindings and reviewed
fixtures remain incomplete, so those findings do not enable key-triggered effects
or per-key imports. RZ09-0530 selects its own regional MCU map from its `00/86`
edition and falls back to the common bindings without one; see
[Blade 14 keyboard map](blade14-keymap.md#runtime-edition-selection). These
backends do not inherit another model's map.

Reproduce the initial six-MCU proof against a locally acquired pinned HEX or
decoded image, optionally including its official carrier:

```powershell
python tools/firmware/verify_source_reviewed_lighting.py <firmware> --carrier <carrier>
```

Vendor firmware bytes are not committed. Focused software tests cover direct
color/count changes, necessary bridges, dark state, custom-to-built-in changes,
independent field recovery, frame journaling, lost custom selection, partial
frame submission and stop-on-ambiguity behavior. Physical validation of the
additions, including host-drawn frames, remains pending.
