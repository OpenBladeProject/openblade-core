<a id="experimental-blade-implementation-reference"></a>

# Source-reviewed Blade implementation reference

This reference records the source-reviewed backend's exact model identities,
command limits, recovery behavior, and evidence for the earlier five models.
The four added 2024/2025 models have a separate, narrower
[exact-model admission guide](source-reviewed-blade-models.md). Their thermal,
battery, lighting and driver capabilities must not be inferred from this reference.
For setup and test reports, use
[Source-reviewed Blade support](experimental-blade-support.md).

## Device profiles

| Laptop | Exact Windows product name | USB identity | Admitted controls |
| --- | --- | --- | --- |
| Blade 16 (2023), RZ09-0483 | `Blade 16 - RZ09-0483` | `1532:029F` | Balanced, Silent, Performance, Custom, HyperBoost with or without the cooling pad, fixed fan targets, Maximum Fans, keyboard and logo lighting, 50-100% charge limits |
| Blade 14 (2023), RZ09-0482 | `Blade 14 - RZ09-0482` | `1532:029D` | Balanced, Silent, Custom, HyperBoost with or without the cooling pad, fixed fan targets, Maximum Fans, keyboard and logo lighting, 50-100% charge limits |
| Blade 14 (2025), RZ09-0530 | `Blade 14 - RZ09-0530` | `1532:02C5` | Balanced, Silent, Battery Saver, Battery Balanced, Custom, keyboard and logo lighting, 50-100% charge limits, experimental temporary full charge |
| Blade 15 Base (Early 2020), RZ09-0328 | `Blade 15 Base Model (Early 2020) - RZ09-0328` | `1532:0255` | Balanced, Silent, Gaming, Custom, single-zone keyboard lighting |
| Blade 18 (2023), RZ09-0484 | `Blade 18 - RZ09-0484` | `1532:02A0` | Balanced, Silent, Performance, Custom, Balanced/Silent linked fixed targets and Balanced curves, Maximum Fans, keyboard and logo lighting, 50-100% charge limits |

Admission checks Razer and the exact product name in both Windows registry
sources, then the exact USB identity and 91-byte HID feature-report geometry.
Independent queries must identify one responding interface. SKU, BIOS and EC
versions are diagnostic metadata. HyperBoost entry on RZ09-0482 and RZ09-0483
also requires the exact model's reviewed minimum MCU version; see
[source-reviewed support](experimental-blade-support.md). Unknown models and
ambiguous interfaces stay blocked. Exact profiles enable their supported
controls automatically.

Every source-reviewed profile pins its own official Synapse module that enables
the `07/8C` adapter wattage query. OpenBlade reads the current and recommended
wattage before external-power thermal setters instead of treating any Windows
external-power reading as adequate. Unknown values, query failures, and
disagreement with the fresh Windows power reading block the write. The result
describes available power; it does not identify barrel or USB-C.

A confirmed limited adapter admits Balanced and Automatic handback. RZ09-0483
and RZ09-0482 also admit fixed fans on battery. Their pinned Synapse low-power
path explicitly selects Automatic before writing targets, so limited-power fixed
entry remains blocked. Curves remain unavailable on those two models. Blade 18
admits Balanced host curves on full external power and holds its admitted maximum
target when the Windows CPU-temperature reading is unavailable.
See [fan power-source policy](fan-power-source-policy.md) for Synapse evidence.
Automatic handback keeps the freshly confirmed
performance mode instead of forcing an intermediate preset. The Blade 14
(2025) admits Battery Saver and Battery Balanced only after fresh battery-power
checks at the initial gate and immediately before native submission. See
[Synapse adapter wattage evidence](synapse-adapter-wattage.md) for the exact
per-model sources and decoding rules.

## Thermal controls

The thermal backend uses independent query and setter exchanges:

- preset and fan mode: `0D/82 [0, cluster, 0, 0]` and
  `0D/02 [1, cluster, preset, fan flag]` for clusters 1 and 2;
- Custom level: `0D/87 [profile, cluster, 0]` and
  `0D/07 [1, cluster, level]`;
- fixed fan target: `0D/81 [class, zone, 0]` (class 1 on Blade 18, 0 on the other admitted models) and
  `0D/01 [1, zone, RPM/100]`;
- Maximum Fans: `07/8F [0]` and `07/0F [2]` to enable or `07/0F [0]` to
  disable.

`0D/81` reports the stored fan target, not measured tachometer speed. Fixed
targets are 2,000-5,000 RPM on the Blade 16 (2023) and 2,200-5,000 RPM on the
Blade 14 (2023), in 100 RPM steps. Blade 18 (2023) admits one shared
2,200-3,800 RPM target in Balanced and 2,200-5,300 RPM in Silent, using its
pinned class-1 target getter. A change between manual targets requires both
zones to return representable stored targets; entry from Automatic with stored
targets outside every admitted range writes and confirms the targets before setting the
manual flags. Each setter confirms both
registers independently.
The existing host curve loop is admitted in Balanced, preserving separate zone
targets and holding the range maximum when temperature data is missing.
The setters/getters address each target register independently; independent
physical RPM remains unverified.
Blade 18 temperature telemetry remains physically unverified.

Maximum Fans is a separate Custom-mode switch on the Blade 14 (2023), Blade 16
(2023) and Blade 18 (2023). The Blade 14 uses its own product-669 Synapse flag
and setter, which match the Blade 16 contract; see the
[source review](../evidence/source-reviewed-blades/2026-11-19-rz09-0482-maximum-fans.json).
Its `07/0F` writes accept a status-only or one-byte reply, like the Blade 16:
the exact product-669 setter and transport check only the transaction, command
and status bytes. Other Blade 14 setters keep their echoed acknowledgement.
Product 669 also offers CPU Boost as bit `0x01` of the same byte. OpenBlade
reports that bit in diagnostics and lists it as observed-only; it adds no CPU
Boost control. In Custom, a failed `07/8F` read fails the whole performance
query closed, as on the Blade 16 and Blade 18: the confirmed state has no
unknown Maximum Fans value, and reporting it off would be a guess. Writes need
that read too: on the Blade 14 and Blade 16, a preset change or a fixed fan
target from Balanced stops before any write when it fails. A status query in
Balanced still completes.
The shared Power Mode Control decoder accepts any one-byte subset of
`0x0F`; Maximum Fans is bit `0x02`. CPU boost (`0x01`), temporary full charge
(`0x04`), and local dimming (`0x08`) remain independent observations. Undefined
bits and other payload lengths are rejected with the bytes retained in diagnostics.
Because `07/0F` replaces the whole byte, a Maximum Fans change requires every
other bit to be clear. The backend checks before planned Custom writes and
again with a fresh `07/8F` immediately before the setter, then confirms the
result independently. It does not combine bits or clear other settings.
Synapse explicitly turns Maximum Fans off before leaving Custom. OpenBlade does
the same with a guarded whole-byte `07/0F [0]` write when the fresh `07/8F`
read shows that bit set, confirms it is off, and only then submits the preset
`0D/02`. This is a direct cleanup dependency, not a broad reset; `0D/02` is not
treated as proof that the Maximum Fans bit was cleared. If Maximum Fans is on
together with another option, such as CPU Boost set in Synapse, leaving Custom
is refused before any write: clearing only `0x02` would need a combined
whole-byte value that no reviewed source writes. Turn the other option off in
Synapse first. The service compares the confirmed flag with the saved Custom
intent, so a change to Maximum Fans alone is written and confirmed. That shared
comparison covers every model that offers Maximum Fans: the Blade 14, 16 and 18
(2023), RZ09-0482, RZ09-0483 and RZ09-0484, and the Blade 14, 16 and 18 (2024),
RZ09-0508, RZ09-0510 and RZ09-0509. Startup reconciliation compares it in both
directions, so a saved Custom profile turns the flag on or off to match.
On battery, the Blade 14 (2023) and Blade 16 (2023) admit no thermal preset,
so the flag stays as it is until external power returns. Their Synapse
policies clear it before the DC Balanced setter, which OpenBlade does not
admit on these models.
Unrelated CPU/GPU level changes preserve the flags. The switch is unavailable
in ordinary presets and is not a substitute for adjustable fixed targets.
Select Automatic before enabling it; a Fixed baseline is rejected before any
setter is submitted.

Blade 18 Custom getters use profile `1`, matching exact Synapse requests and
pinned source. Other source-reviewed profiles retain their admitted profile `0`.

All five profiles admit Custom CPU/GPU levels Low, Medium, and High. The Blade
16 (2023) also admits CPU Boost and the High/High combination. Blade 18 (2023)
admits all twelve valid CPU/GPU level pairs. Its pinned Synapse policy sets the
clusters independently; limiting pairs to recorded selections was unnecessary.
Boost/Medium and High/High are source-backed extrapolations. See the
[Blade 18 legacy evidence review](blade18-observer-evidence.md). Other profiles
exclude High/High. Unrecognized raw levels remain diagnostic observations and
cannot become a guessed baseline.

Transitions go directly from the confirmed starting state to the requested
state. Blade 16 (2023) and Blade 14 (2023) preserve readable fixed fans through
preset changes. Blade 18 fixed fans use preset-aware ranges in Balanced and Silent; curves
remain Balanced-only. Shared capability, profile and service admission preserve
that distinction. Custom manual fans remain unadmitted because the exact
product lacks customModeSupportsMoreThanAuto. The service confirms Automatic
fans before Custom entry, retaining saved manual intent for return to an admitted
preset. When Maximum Fans
is active, the guarded cleanup above is required before leaving Custom. A
fixed-target change on Blade 16/14 preserves the confirmed ordinary preset or Custom mode and
changes only the fan flag and targets. On a confirmed limited adapter, a direct
Automatic handback preserves the confirmed mode; a separate Balanced request
goes directly to Balanced. Fixed-target writes are also admitted on battery
after fresh source checks. Other thermal setters retain their source restrictions. Custom level
edits on the two fixed-target models preserve their confirmed fan flag and
stored targets. Their explicit
`ReportsPerformanceWithManualFans` capability keeps this readable state separate
from backends whose manual selector hides performance. If a model cannot read and restore its current fan
state, the affected transition is blocked. Each submitted setting requires its
own exact readback; a mismatch or ambiguous submission pauses laptop-control
writes and never triggers an alternate sequence or setter replay.

The Blade 14 (2023), RZ09-0482, and Blade 16 (2023), RZ09-0483, admit
HyperBoost with the exact
Razer Laptop Cooling Pad or without it on confirmed full-power AC. Each model's
own pinned Synapse module enables mode 7; padless access uses the same
commands as source-backed extrapolation and remains physically unvalidated.
Neither model inherits another model's recorded fixtures or validation status.
See [vendor evidence and transition contract](experimental-hyperboost-evidence.md).
The shared service journals ownership and restores saved intent, including
Custom levels and fixed fans. Unknown or mismatched submission/readback pauses
laptop-control writes; recovery performs fresh reads and never replays a setter.

Blade 14 (2023) is absent from Razer's public compatibility list; its exact
Synapse definitions are the source-reviewed admission source. It admits Balanced,
Silent and Custom bases, never Performance/raw 2, and requires MCU 1.1.1.3.
Like the Blade 16, HyperBoost entry from Custom clears an active Maximum Fans
flag with the guarded `07/0F [0]` cleanup. The ownership journal keeps the
saved Custom intent, and on exit the service compares it with the confirmed
flag and turns Maximum Fans back on. If that write is refused before
submission, for example while CPU Boost is on, HyperBoost still ends: the fresh
read confirms Custom, the journal is retired, writes stay available, and the
saved Custom intent waits for a reapply. A possibly submitted write stays
indeterminate and blocks writes. If entry stops after the confirmed cleanup but
before mode 7, such as on an admission change, a lost exact host or a native
guard refusal, the refusal reports a known state, says Maximum Fans was turned
off, and writes stay available. The service records that flag change as its
own, not as an external change. Blade 16 (2023) requires MCU 1.5.0.0.

Blade 18 (2023) remains observed-only. Turn HyperBoost off in Synapse before
using performance controls; no HyperBoost setter is admitted for that model.

## Battery protection

The Blade 16 (2023), both Blade 14 profiles, and Blade 18 (2023) admit every
whole charge limit from 50% through 100%. Limits from 50% through 99% enable
protection; 100% writes the firmware's protection-off value. The Blade 15 is
excluded because upstream reports that its firmware echoes the battery command
without applying it. Blade 18 (2023), Blade 14 (2024, `02B6`), Blade 16 (2024,
`02B7`), Blade 18 (2024, `02B8`), Blade 14 (2025, `02C5`) and Blade 18
(2025, `02C7`) also admit experimental temporary full charge after valid flag
readback; the other source-reviewed models do not.

Battery protection uses `07/92 [0]` for GET and `07/12 [encoded limit]` for SET.
Each operation first decodes and saves the raw protection flag and threshold,
performs a fresh native admission check, sends at most one setter, and reads the
result independently. A disabled baseline retains its raw threshold and flags
without treating them as an enabled limit. An enabled threshold must be in the
exact model's admitted range.

Blade 16 firmware may return the previous valid value for one to two seconds
after SET. Only that model uses the bounded confirmation allowance documented by
the pinned owner report: up to nine GET attempts, 250 ms apart. The setter is
never repeated. Invalid GET data, an I/O failure, cancellation after possible
submission, or a final mismatch pauses writes. The other three battery profiles
use one independent GET because no equivalent lag is documented.

The complete range on `029F` is directly owner-tested. The same range on
`029D`, `02C5`, and `02A0` is explicitly classified as source-backed
extrapolation from the shared encoding and each model's upstream 80%/off support.

Temporary full charge uses exact-model inherited 07/8F and 07/0F definitions.
Each change requires readable charge policy, an admitted enabled limit for
enablement, and all other Power Mode Control bits clear. It writes only 04/00,
then independently confirms the flag and unchanged charge policy. A possibly
submitted operation pauses writes; recovery rereads both fields. See the
[pinned source contract](blade18-source-feature-recovery.md#temporary-full-charge-command-contract).
Products 709 (`02C5`) and 711 (`02C7`) each pin the same helpers, decoder and
read-modify-write middleware in their own sources; see the
[0530 and 0529 review](../evidence/source-reviewed-blades/2026-11-19-temporary-full-charge-rz09-0529-0530.json).
Products 694 (`02B6`), 695 (`02B7`) and 696 (`02B8`) pin them the same way; see the
[0508, 0510 and 0509 review](../evidence/source-reviewed-blades/2026-12-22-temporary-full-charge-rz09-0508-0509-0510.json).
Physical validation of all three is pending.
All five write 07/0F through each backend's existing status-only SET
acknowledgment contract. Every product except 694 can set local dimming (bit 08); a
set bit blocks the write like any other Power Mode Control option. On `02B6`, `02B7`
and `02B8`, Maximum Fans (bit 02) and temporary full charge also refuse to replace
each other. If Synapse has set both, turn one off in Synapse.
Synapse itself clears bit 04 when the battery reports full. OpenBlade cancels the
override on request or when it confirms battery power, and sends nothing at 100%.
Whether firmware clears the bit by itself is not established.
On these six models a failed or undecodable 07/8F leaves only the override
unknown: limiter writes keep their limiter-only path, except while the last
decoded 07/8F or confirmed 07/0F reported the override on. Protection off with
bit 04 set is read as an unknown override rather than a failed battery read.

## Lighting controls

| USB PID | Keyboard contract | Logo contract | Evidence boundary |
| --- | --- | --- | --- |
| `029F` | Brightness; Off, Spectrum, Breathing, Wave; uniform Static, Ambient Awareness, Audio Meter; Fire, Wheel, Starlight, Tidal | Off, Static, Breathing | Exact-model built-ins and 6x16 frame rows are owner-tested; frame color has no getter |
| `029D` | Brightness; Off, Spectrum, Breathing, Wave; Static, Ambient Awareness, Audio Meter, Fire, Wheel, Starlight, Tidal | Off, Static, Breathing | Built-ins are owner-reported; frames and software patterns are exact-model source-reviewed without RGB readback |
| `02C5` | Brightness; Off, Spectrum, Breathing, Wave; Static, Ambient Awareness, Audio Meter, Fire, Wheel, Starlight, Tidal, Reactive, Ripple, imported sequences | Off, Static, Breathing | Built-ins are owner-reported; frames and software patterns are exact-model source-reviewed without RGB readback |
| `0255` | Brightness; Off, Spectrum, random or single-color Breathing; single-zone Static | None | Single-zone color and its RGB getter are exact-model tested; Wave is excluded |
| `02A0` | Brightness; Off, Spectrum, random Breathing, Rightward Wave; uniform Static, Ambient Awareness, Audio Meter; Fire, Wheel, Starlight | Off, Static, Breathing | Uniform Static is extrapolated from the same command family and has no color getter |

Built-in keyboard effects use `0F/02` with independent `0F/82` readback.
Brightness uses `03/03` and `03/83`. Logo state and effect use `03/00`,
`03/02`, `03/80`, and `03/82`. Unknown effects, unsupported parameters, and a
non-Off effect whose raw brightness presents as 0% block mutation. Returning to
the same displayed brightness does not prove the exact raw 0-255 register was
restored, and an Off logo can hide its stored effect; diagnostics retain the raw
baseline needed for validation.

Blade 15 Static is one RGB zone. It writes `03/0A [06, R, G, B]` and requires
the independent `03/8A [00, 00, 00, 00, 00]` response
`[06, R, G, B, 00]`, together with the built-in effect readback.
Single-color Breathing uses `03/0A [03, 01, R, G, B]` and independently reads
back its mode and RGB through `03/8A`. Random Breathing requires the known
all-zero standard-effect response; other unrecognized payloads are rejected.

Blade 14, Blade 16 and Blade 18 Static use a uniform frame: six `03/0B` rows with
`[FF, row, 00, 0F, RGB x 16]`, followed by `03/0A [05, 00]` activation.
Blade 14 rows include the reviewed 18-byte zero tail (70 bytes total); the
other two models retain their established 52-byte rows. These exchanges confirm
only successful command envelopes. Firmware exposes no RGB
frame getter, so OpenBlade records owned intent as applied without color
readback. It saves a readable built-in effect and brightness baseline before
the frame, and restores and confirms that baseline through the built-in getters
when frame ownership ends. A failure after any row may have partially submitted
the frame and therefore pauses writes.
Standby and firmware idle fade can discard the volatile frame. An explicit Static
application always repaints all rows; OpenBlade has no idle-input repaint trigger.
Ambient and Audio Meter continue to repaint while their renderer is active.

The uniform frame is one color across the keyboard. The two Blade 14 models
and Blade 16 also offer non-key-triggered grid effects and color Breathing,
using their own 6×16 addresses. See [lighting parity](blade14-lighting-parity.md)
for the pinned transport and software patterns. These address bounds alone do
not establish a physical key map or admit the `02E0` shared ambient-frame API.
Blade 14 (2025) separately uses its [MCU-derived key maps](blade14-keymap.md)
for Reactive, Ripple and sequence imports. Its own `00/86` edition getter selects
the regional map; without a confirmed edition, ambiguous regional keys remain unavailable.
Blade 18 also uses its own recorded frame templates for Fire and Wheel, described
below, and the shared Starlight software pattern over its 96 RGB addresses.
Blade 14, Blade 16 and Blade 18 use the typed uniform-frame path for Ambient Awareness and
Audio Meter. The Session Agent samples a 1×1 screen color or audio-peak intensity
and sends one color through the service. Blade 18 submits its six SET-only rows,
activating custom mode only on the first frame of a new effect. The transport
keeps a 20 FPS budget even when uniform sampling requests a higher rate. The retained
baseline, ownership, cancellation and fault handling are shared with its existing
frame transport. These paths use no other model's physical key mask or RGB readback.

Blade 18 also admits experimental startup animation after a valid 0F/98 getter.
Its 0F/18 setter uses [0,disable], followed by independent readback. See the
[source contract](blade18-source-feature-recovery.md#startup-animation-command-contract).

### Blade 18 animated effects

Exact RZ09-0484 (`1532:02A0`) uses the reviewed
`Blade18FireWheelFrames.json` fixture: a 21-state clockwise Wheel cycle and a
32-frame Fire sample. Wheel counterclockwise reverses the recorded cycle;
Fire repeats the bounded sample. These are experimental OpenBlade playback,
not firmware effects or physically validated OpenBlade results. See
[Blade 18 evidence](blade18-observer-evidence.md#logo-and-chroma) for the source,
hash, operation ranges, and timing.

Starlight shares the existing pure twinkle algorithm and color choices, with
Short/Medium/Long timing and Single/Dual/Random colors. The original model keeps
its own hole mask; Blade 18 renders all 96 addresses in its admitted envelope.
This is software-pattern extrapolation, not a recorded Blade 18 Starlight oracle.
Reactive, Ripple and Tidal use the [recovered product-672 map and algorithms](blade18-spatial-lighting.md):
all nine regional layouts, their input bindings and spatial positions. An
exact-model edition query selects the physical region. Unknown regions retain
unambiguous input bindings and the existing union geometry.
Sequence playback and per-key color imports now use that same map; see the
spatial-lighting guide for the bounded layout-aware container and import rules.

The service-owned port writes six SET-only `03/0B` rows and activates custom
mode once on entry with `03/0A [05,00]`. Later frames have no GET or extra latch.
Playback is bounded to 20 frames per second, skips missed frames, and uses no
another model's layout. Spatial effects use only the recovered Blade 18 map.
Serialized healthy live sessions
cycle nonzero transaction IDs; the finite admission-run budget stays unchanged.
Every row retains fresh exact-device, controller, session, and ownership
admission. An ambiguous or partial submission pauses further writes without
replay. RGB remains applied intent, not confirmed firmware readback.

Changing effects or retiring the port drains the active frame and stops the
loop before changing hardware state. The existing readable built-in effect and
exact raw-brightness baseline is restored and independently checked when
ownership is relinquished. A failed replacement reports faulted ownership rather
than claiming that the stopped animation is still running. Low-power invalidation
stops playback without adding restoration writes.

## Recovery

Choose **Resume laptop controls** in the laptop-support notice.
OpenBlade drains the previous session, checks the exact laptop and safety state
again, and reads the current supported settings without writing them. When those
checks succeed, choose the setting again. The uncertain request is not replayed.
A new lighting choice or an active profile edit that changes effective lighting
releases its hold. Failed reads or checks keep controls paused.

Install the complete coordinated release. A tray-only replacement cannot
update shared contracts or the service backend.

## Diagnostic evidence

Exports read cached data without probing or writing the laptop again. Reports
stay local until the user shares them. There is no background upload.

`experimental-support.json` records the exact model, pinned sources, per-feature
evidence classification, write-pause state, and the last 32 typed observations.
Adapter power classification is recorded as Synapse-source-backed evidence for
each exact profile; it remains physically unvalidated until an owner confirms
the query and resulting transition behavior on that model.
Observations cover queries, raw baselines, submissions, independent readbacks,
and failures, with requested and confirmed values when available. Missing
readings stay unavailable. History is bounded and kept in memory; it is not a
complete audit or continuous telemetry recording. Serial numbers and raw HID
reports are excluded, and sensitive identity fields use the existing diagnostic
redaction.

## Source provenance

- [razer-ctl at `8e12e778`](https://github.com/tdakhran/razer-ctl/tree/8e12e778d303d4ed01eeb2c1e99ce2e97f1c8917)
  supplies the model/PID table, Blade 16 thermal table, and Blade 14
  contributor report.
- [maintained razer-ctl fork at `9c66e705`](https://github.com/sqmagellan/razer-ctl/tree/9c66e7055a0e31f5ec25c16185e66fde1f50cf4a)
  supplies the exact Blade 18 profile, Maximum Fans commands, Blade 16 frame and
  complete 50-100% battery tests, and the documented delayed GET behavior. Its
  [owner report #1](https://github.com/sqmagellan/razer-ctl/issues/1) confirms
  one RZ09-0484 unit without raw OpenBlade recordings.
- [blade-control at `bc48c916`](https://github.com/jdsgnrinfo/blade-control/tree/bc48c916d4d6cc47df8c0e32a73ef454dda37cdd)
  remains the original model and battery-exception pin used by the source-reviewed
  profiles.
- [blade-control at `92beedc8`](https://github.com/jdsgnrinfo/blade-control/tree/92beedc82e6e378cb71dac276e5820c8ea84247d)
  is the later feature pin. It supplies owner-tested Blade 15 single-zone RGB,
  Blade 15 Gaming/Custom, and Blade 14 (2025) battery modes. Its
  [owner report #2](https://github.com/jdsgnrinfo/blade-control/issues/2) records
  the RZ09-0530 behavior.
- [OpenRazer at `477f4d6d`](https://github.com/openrazer/openrazer/tree/477f4d6d3ab7e9deb6310d5bd3742560c5cbe80d)
  supplies exact lighting class/dispatch definitions. Model reports are retained
  in [PR #2237](https://github.com/openrazer/openrazer/pull/2237) for `029D` and
  [PR #2539](https://github.com/openrazer/openrazer/pull/2539) for `02C5`.

These projects share protocol ancestry but do not carry the same evidence for
every model. OpenBlade records direct owner testing, owner reports,
source-backed extrapolation, and SET-only behavior separately. These five laptop
families are officially supported on reviewed exact-model sources. Physical
validation remains a separate evidence status, distinct from OpenBlade's
physically validated command catalog.
Per-model testing still needs to confirm application, readback where available,
restoration, and power and lifecycle behavior.
