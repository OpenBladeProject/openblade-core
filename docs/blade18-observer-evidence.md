# Blade 18 legacy evidence

Tracking: [#739](https://github.com/OpenBladeProject/openblade-core/issues/739).

The [legacy recording bundle](https://github.com/user-attachments/files/33499731/blade-evidence-20261015-1459.zip)
identifies Razer `Blade 18 - RZ09-0484`, USB `1532:02A0`, BIOS `2.09`.
BIOS and regional SKU are provenance, not new admission restrictions.
The ZIP SHA-256 is `2833BE5F8D02445050872A4E577648A8CB5337A4455CB9E68335B77B8E2736F2`;
the recording tool build is `0.2.8+1046bac54a76292762ca94cd376371667780b90f`.

## Retained observations

The command collection has usage page/usage `01/02` and a 91-byte feature
report. The fixture in
`tests/OpenBlade.Protocol.Tests/Fixtures/Blade18ObserverRequests.json` preserves
only the 12 reviewed request buffers, operation IDs, and source provenance.
No opaque response prefixes, interface paths, or frame RGB bytes are copied.

| Selection | Commands and arguments |
| --- | --- |
| Silent | `07/8C [00 00]`, `07/8F [00]`, `07/0F [00]`, `0D/02 [01 01 05 00]`, `0D/02 [01 02 05 00]` |
| Return to Custom | `07/8C [00 00]`, `0D/02 [01 01 04 00]`, `0D/02 [01 02 04 00]`, `07/8F [00]`, `07/0F [00]`, `0D/07 [01 01 03]`, `0D/07 [01 02 02]` |

The performance markers report a starting and restored selection of CPU Boost,
GPU High. The retained `0D/07` requests independently establish that Synapse sent
CPU level 3 and GPU level 2 on this model. Their successful API completion does
not prove firmware application or independent restoration. The four semantic
response summaries acknowledge the two Silent and two Custom mode setters;
they do not contain independent `0D/87` level readback.

All 16 response bodies were omitted. Four semantic summaries describe 90-byte
GET completions with missing final padding; the existing HID transport already
handles a 90-byte completion only within its report-ID and report-validation
contract. No response validation is relaxed here. The coverage draft labels
whole-byte `07/0F [00]` under full charge; that classification is not imported.
This command controls the shared Power Mode Control byte.

The recorder retained 4,096 observations and rejected 1,976 more. Its observation
stream ends at 75.8 seconds; later lighting and display action windows begin
several minutes afterward. Missing reports do not prove absent capabilities.
There are no special-key observations or probes, independent firmware-level
restoration checks, or OpenBlade lifecycle tests in this bundle.

## Exact Synapse source review

The first four official product 672 files below were read as data on 2026-10-15.
The hardware-event parser named by the pinned main bundle was read on 2026-10-17.
No vendor JavaScript was executed. Hashes cover the complete downloaded files.

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| [main.57245df0507455a5119e.js](https://apps.razer.com/synapse/products/672/mw/main.57245df0507455a5119e.js) | 168852 | `D523F5080784B07CB1888C39E636004626E073E2967B85999498030102F85FAE` |
| [rzDevice25.85ce8530211c29f3c304.js](https://apps.razer.com/synapse/products/672/mw/rzDevice25.85ce8530211c29f3c304.js) | 272259 | `DFB3E3612D36B20910AF02E61A17ED64A1FFD3781E09C63BAAEE7CBEFDEBCA24` |
| [6737.e50bb836b878190315d7.js](https://apps.razer.com/synapse/products/672/mw/6737.e50bb836b878190315d7.js) | 1957301 | `651F63DCC0EFC92B0FD7496EE70751707B5F650F20AF5C01C3255B61817C1997` |
| [rzDevice25LedMatrixBlade.dced3c2efdc9705a346c.js](https://apps.razer.com/synapse/products/672/mw/rzDevice25LedMatrixBlade.dced3c2efdc9705a346c.js) | 13089 | `56B9309797CB177012726D2EAA1C2BFD43906E9ADED6AC39488487440E72036C` |
| [rzHardwareEventsProtocol25Parser.b504c011548aa6f83172.js](https://apps.razer.com/synapse/products/672/mw/rzHardwareEventsProtocol25Parser.b504c011548aa6f83172.js) | 9001 | `A0F919C1D7A720CE815191CD0392A0B2DD98AB8268FBC3B3CDC778D60029DBFD` |

Zero-based byte offsets in these pinned files locate the relevant definitions:

- Main selects `rzDevice25LedMatrixBlade` near byte 160698 and enables Custom
  performance near 161839. The backend inherits the base device at byte 1250.
- The policy's numeric level enum at UTF-8 byte 909594 maps Low/Medium/High/Extreme to
  0/1/2/3. OpenBlade calls CPU level 3 Boost.
- The base defines the CPU and GPU `0D/87` and `0D/07` tuples near 71401 and
  71523. Their GET decoders read payload byte 2 near 64561 and 65416.
- The policy applies independent CPU and GPU settings at verified UTF-8 bytes
  1560351 and 1560392. There is no per-model allowed-combination table in these
  inspected files.

## Resulting support and remaining gaps

OpenBlade admits all twelve valid Custom CPU/GPU combinations. Boost/High and
Boost/Low have additional recorded request evidence. High/High and Boost/Medium
are source-backed extrapolations from the exact model's independent cluster
setters and complete numeric level definitions. Recorded coverage is not a
firmware pair restriction. Initial reads and recovery can represent all twelve.

The setter uses the shortest path, confirms each changed cluster independently,
and pauses on uncertain submission or readback. High/Medium to Boost/High now
uses two writes; it no longer detours through CPU Medium. The preset is not
reset. Existing exact-device, controller, power, ownership and safety checks
continue to apply to every write.

A production-provider regression also exposed a shared Custom-state failure: the
Maximum Fans query allowed a variable response but supplied no bounded payload
validator, so the real HID session rejected it before submission. The query now
supplies the transport bound and retains its existing strict one-byte bitmask
semantic check. This fixes the same path on RZ09-0483 and RZ09-0484.

The main bundle's quick-effect catalog near byte 148129 also names Ambient
Awareness, Audio Meter, Fire, Reactive, Ripple, Starlight, Wheel, and Tidal.
These are preserved in `ObservedLightingEffects` and diagnostics. The catalog
alone does not admit a command or physical key map. Ambient Awareness and Audio
Meter now reuse this model's already admitted frame transport; Starlight shares
only the software twinkle algorithm and renders this model's own 96 addresses.
Existing brightness, built-in effects, uniform Static, and logo support retain
their earlier evidence classifications.

The product defines fixed-fan ranges for Balanced (2200-3800), Silent
(3700-5300), and Custom (1700-4300), but the existing
[exact-model owner report](https://github.com/sqmagellan/razer-ctl/issues/1)
says requested RPM was ignored. Diagnostics retain this conflict; fixed targets
remain unavailable until it is resolved. The bundle does not resolve it.

Battery limits, HyperBoost, special keys, EC/MCU access, native brightness,
spatial lighting, and power/lifecycle behavior gain no new write admission.
Windows display inventory supplies useful panel metadata, but user-reported
refresh/VRR/DRR selections do not validate mutation backends. This submission
does not promote the model to physically validated support. The next concrete
validation is a typed Boost/High round trip on this exact model, with saved
baseline, independent readback, exact restoration, and fresh admission. Sleep
and resume remain a separate attended step when needed.
## Follow-up bundle: 2026-10-16

The [second legacy recording bundle](https://github.com/user-attachments/files/33530069/blade-evidence-20261016-063420.zip)
has SHA-256 `8251A08A69CB7BDF503B137C86DEAEFDD851F2B5EB63F746B1896C98688A1BF6`
and recording tool build `0.2.10+6c70d0f03ce07048e1e2a331da4f3d571bbcbfbf`.
The exact model, HID identity, and BIOS are unchanged. It contains 83,915
observations, 180 complete retained requests, and twelve semantic thermal
acknowledgements. All 201 response bodies were omitted. No records were rejected,
but the recording tool reports two dropped queue events near the end. The sanitized
requests are in `tests/OpenBlade.Protocol.Tests/Fixtures/Blade18ObserverFollowupRequests.json`.

| Complete user-reported action | Starting, target, and restored selection | Retained request evidence |
| --- | --- | --- |
| Performance | Silent, Custom Boost/High, Silent | `0D/02` mode 4 and 5 for both channels |
| Fans | 3800, 3000, 3800 RPM | `0D/01 [01,zone,1E]`, then `[01,zone,26]` |
| Charge limit | 80%, 50%, 80% | `07/12 [B2]`, then `[D0]` |
| Keyboard lighting | Wheel clockwise, Fire, Wheel clockwise | Matrix setup and redacted frames; no readable effect/frame result |
| CPU level | Boost, Medium, Boost | `0D/07 [01,01,01]`, then `[01,01,03]` |
| GPU level | High, Low, High | `0D/07 [01,02,00]`, then `[01,02,02]`; no CPU write within the action window |
| Keyboard brightness | 100%, 25%, 100% | `03/03 [01,05,40]`, then `[01,05,FF]`; one transient slider value is also retained |

The GPU action adds the source-backed experimental Boost/Low pair. It supplies
no Boost/Medium or High/High evidence. Successful calls and reported restoration
still do not establish independent firmware application or restoration.

All 22 retained Custom GETs are CPU `0D/87 [01,01,00]`. The pinned product 672
policy helper `getAdvFanMode(e,t=1)` near byte 1873321 supplies profile 1, which
the base getter near 142589 copies into its request. The GPU getter uses the
same default-profile construction. OpenBlade now uses `[01,01,00]` and
`[01,02,00]` for this model. The CPU request is observed; the GPU request is
source-backed and was not retained. Other profiles keep their separately
admitted upstream shape. This does not prove profile 0 fails. The thermal-mode
`0D/82` queries remain unchanged: there is no corresponding retained query or
active exact-product source call to justify a change.

Before the fan action, Synapse enters Balanced fixed mode with
`0D/02 [01,zone,00,01]`. The owner also reports adjustable RPM only in Balanced
in [#739](https://github.com/OpenBladeProject/openblade-core/issues/739).
The 53 retained `0D/88 [01,01,00]` actual-RPM queries have no readable responses;
there is no `0D/81` stored-target query. The safe fixed-fan backend requires an
exact target baseline and independent target readback. These semantics and the
earlier report of ignored RPM remain unresolved, so fixed-fan writes stay
unavailable. A future implementation must retain the Balanced-only model scope.

The retained reports do not establish a Maximum Fans enable request
`07/0F [02]`; privacy redaction is not evidence that it never occurred.
Whole-byte `07/0F [00]` is not temporary-full-charge evidence. Raw CPU level 4 occurs outside action
windows: the pinned policy uses it as a temporary refresh sentinel near byte
1637237 and in CPU optimization near 1490935. It is not another admitted normal
Custom level and is not copied as a prerequisite write.

Advanced Chroma streaming has only a starting marker and no associated reports.
Logo lighting and Fn/special-key observations are absent. Function-row and
Gaming Mode activities remain pending; battery protection and temporary full
charge were marked unavailable. These states do not establish hardware absence.
The seven recorded actions need no blanket repeat. Independent typed readback,
restoration, and relevant lifecycle checks remain separate OpenBlade validation.

## Follow-up bundle: 2026-10-17

The [third legacy recording bundle](https://github.com/user-attachments/files/33595838/blade-evidence-20261017-122040.zip)
has SHA-256 `1485C6A5DFE829D2BFA0EE53BBAB60B49C19150F62487456C04DEF1F0DAB99CD`
and recording tool build `0.2.11+eb765c6fe47d995f12563baf172ab3d666644d74`.
Identity remains RZ09-0484 / `1532:02A0`, BIOS 2.09. It contains 46,389
observations, no rejected records, and complete Fire/Wheel, logo, and fan action
windows. `Blade18ObserverControlsRequests.json` retains 69 reviewed numeric
requests. Matrix RGB data, opaque prefixes, and response bodies are excluded.

The owner's sequence was Custom CPU Boost / GPU High, Maximum Fans off;
Balanced with the single fan slider at 3000 RPM; then Custom again before
recording stopped. Session-relative times locate the actual commands:

| Time | Request evidence |
| --- | --- |
| 328.850–328.862 s | Balanced Automatic: `0D/02 [01,zone,00,00]`, both zones |
| 333.418–333.430 s | Balanced fixed: `0D/02 [01,zone,00,01]`, both zones |
| 333.637–333.650 s | Stored slider value: `0D/01 [01,zone,26]`, 3800 RPM, both zones |
| 336.080–336.095 s | New target: `0D/01 [01,zone,1E]`, 3000 RPM, both zones |
| 374.490–374.502 s | Return to Custom Automatic: `0D/02 [01,zone,04,00]` |
| 374.810–374.822 s | CPU Boost / GPU High: `0D/07 [01,01,03]` and `[01,02,02]` |

The 42 semantic `0D/88` summaries query only fan 1. They report a gradual
rise to 2600 RPM before returning to Custom. They do not reach 3000 RPM in this
interval and do not report fan 2. Six thermal setter acknowledgements are not
independent mode queries. There are no `0D/81` stored-target responses or final
independent restoration queries. Full raw response bodies remain omitted.

### Balanced fixed-fan implementation

This resolves the earlier blanket conflict in the experimental implementation:
the [older ignored-RPM report](https://github.com/sqmagellan/razer-ctl/issues/1)
was made in HyperBoost. Its maintainer expected Balanced targets to work. The
new recording supplies that distinct Balanced command path, without claiming
physical convergence to the requested speed.

Pinned product-672 main defines Balanced's 2200–3800 RPM range and 3000 RPM
default near byte 145859. The pinned policy's `getPerformanceFanSpeedProfile`
near UTF-8 byte 1874219 supplies class 1 and divides RPM by 100; the active-mode
handler maps the shared value across the device's fan IDs. Its battery branch
retains the manual flag unless an exact product enables a distinct DC Balanced
mode; product 672 does not enable that override. Limited external power selects
Automatic. The existing independent adapter/source checks remain in force.

The pinned base source declares `0D/81` near byte 70810. Its getter and decoder
near byte 60400 accept class and zone and return the stored byte at payload
index 2. OpenBlade uses `[01,zone,00]` for this model to read the same class-1
register used by the observed setters; this is source-backed extrapolation,
not an observed query. Other models retain their separately admitted class 0.
An unavailable or unrepresentable getter blocks all fan writes. Target changes
confirm both stored registers after each zone; ambiguous submission/readback
pauses writes before the next zone. Actual RPM is never substituted for targets.

The recording establishes one value for both fans in Balanced, in 100 RPM steps.
Later [exact-model source recovery](blade18-source-feature-recovery.md#fan-controls)
also admits linked fixed fans in Silent at 3700–5300 RPM and the existing host
curve backend in Balanced. Curves need a usable Windows CPU-temperature reading;
otherwise both fans hold 3800 RPM. Independent target-register requests now use
the admitted per-zone setters and readback; physical fan RPM independence is
unverified. Fixed fans in Performance, Custom or HyperBoost remain unadmitted. Preset-aware service
admission preserves Silent fixed control without enabling broader direct manual
transitions. These extensions do not change the recording's physical scope.
An exact-model OpenBlade target readback/restore round trip and fan convergence
remain physical-validation work, not a prerequisite to source-backed community
testing of this experimental backend.

### Fn layer

The follow-up bundle records the owner's selected state as `Function layer` and
reports that Fn+P changes the performance mode. It contains no special-key
observations or probes: both exported arrays are empty. The zero count therefore
means that no input probe ran, not that Fn produced no Windows input.

Pinned product-672 main defines the default HyperShift map near UTF-8 byte
148300. Fn+T toggles the trackpad, Fn+P selects the next performance mode, and
Fn+R selects the next refresh rate. Fn+F1 through F12 map to mute, volume down,
volume up, projection settings, previous track, play, next track, display
brightness down and up, keyboard brightness down and up, and Print Screen.
Fn+Up, Left, Down, Right, and Delete map to Page Up, Home, Page Down, End, and
Insert. These are Synapse's exact-model default assignments; they do not prove
that every action works independently of Synapse.

The same main file selects USB interface 2 near byte 145126 and labels input
report 4 `razerKeyReportID` and report 5 `hardwareEventReportID` near byte
153094. The collected descriptor inventory independently shows separate
16-byte Generic Desktop input collections; its exported geometry does not retain
their report IDs. The pinned
Protocol 25 parser converts report-5 hardware events near byte 1385. For its
Razer-key record type 4, it exposes only the remaining bytes as `razerKeys`
near byte 1742; it does not assign numeric key meanings.

The report-4 Razer-key decoder remains inside Razer's native mapping engine.
The inspected `mapping_engine.dll` version 1.3.16.5 has SHA-256
`6EABDFDEDF797E042738B630D827C06F7A45DBE560EBAEC96C66698F88F3320A`.
Its embedded names confirm `razerKeyReportID`, `keyIdToKeyInput`, and
`MappingDataRazerKey`, but expose no report-byte positions or numeric Fn value.
Product 672 also does not enable the shared function-key-primary, Gaming Mode,
or persistent function-key feature gates.

Further static review on 2026-10-18 recovered the native report decoder and the
missing SDK default mapping. Exact product 672 is category SYSTEM; its pinned
SDK maps Razer-key IDs 10 and 11 (`0x0A`, `0x0B`) to Fn/Hypershift. Report 4 has
15 concurrent key-ID slots after its report-ID byte, with zero padding. Fn is
held when either ID is present; make/release follows snapshot set differences,
not a flag byte. The sources do not label which ID the physical key emits.

The [decoder recovery](blade18-fn-decoder.md) pins the additional SDK hash,
native RVAs, exact-model dispatch chain, and offline verification. No further
evidence is required to establish the decoder. Diagnostics record its static
provenance. PR #786 now correlates this snapshot with ordinary keyboard edges
and implements the default Fn shortcuts through the existing Session Agent
hook and typed action queues. Live input behavior remains unvalidated; see the
[default shortcut implementation and boundaries](blade18-fn-decoder.md#default-shortcuts).
This adds no keyboard Driver-mode or function-key-primary firmware commands.

### Logo and Chroma

The logo sequence retains `03/02 [00,04,00]`, `03/00 [00,04,00]`, then
`03/02 [00,04,00]`, `03/00 [00,04,01]`: Static, Off, and restored Static.
The product-672 policy near UTF-8 byte 1547104 defaults the logo selector to 0 unless
the exact product enables persistent logo storage. Product 672 has no such
override. Queries, setters, strict reply decoding, and restoration now use 0
on RZ09-0484; the other experimental models retain selector 1. Breathing keeps
its existing source-backed status; this recording does not exercise it.

Fire/Wheel observations establish six rows of 16 RGB columns using
`03/0B [FF,row,00,0F,...]` and `03/0A [05,00]`. They corroborate the existing
uniform Static envelope, without establishing a physical key map or RGB
readback. The reviewed, sanitized `Blade18FireWheelFrames.json` fixture has SHA-256
`4AB4D50E9B7868D8F1E611000ABEF286532924A88B7BCDDCA69EB991582090C4`.
It contains 21 clockwise Wheel states from operations 4435–4560, with the exact
repeat endpoint at 4561, over 999.6615 ms. Fire contains 32 frames from
operations 2725–2916, bounded by operation 2917, over 1450.5177 ms. Fire is a
nonperiodic sample loop, not a discovered natural cycle. Counterclockwise Wheel
is OpenBlade's reverse playback of the observed clockwise cycle and was not
recorded separately.

The complete-frame median interval is 46.343 ms; OpenBlade caps playback at
20 frames per second and skips missed frames. Each frame writes six SET-only
rows. The recording has no row GETs or RGB readback; custom-mode activation occurs
on effect entry, not after each frame. The recorded transaction IDs cycle
`00`–`1F`; the serialized session uses `01`–`1F` because its API reserves zero.
The exact-model 6×16 type never imports another model's holes, key map, or oracle.

This admits experimental Fire and Wheel playback with saved built-in effect and
raw-brightness restoration, fresh per-frame admission, and stop-on-ambiguity.
The same transport also admits uniform Ambient Awareness and Audio Meter, and
shared-pattern Starlight. The first uniform frame activates custom mode; later
frames submit six rows only. A separate [Synapse source recovery](blade18-spatial-lighting.md)
admits the exact-model key map and Reactive, Ripple and Tidal; the recording
itself does not establish those semantics. Appearance and restoration still need testing in OpenBlade on
this laptop. No installed components, hardware state, or sleep/resume behavior
were changed here.

## OpenBlade initialization failure, 2026-10-19

The [owner diagnostics](https://github.com/user-attachments/files/33658141/OpenBlade-diagnostics-20261019-085725Z.zip)
from `0.37.0-nightly.94+942c620e` have SHA-256
`C23196B2DC73F20FACB7C338785EC4CC624B25AC79E025F3DEF11F21F23CDA56`.
They confirm exact host and HID admission, no competing controller, the expected
Custom performance selectors and a readable keyboard layout. Startup-animation
reads intermittently fail protocol status validation. Other observations include
a valid startup state, an inactive temporary-full-charge flag and a 280 W adapter.
The adapter reply is not a battery-protection reply. Missing temperatures and fan
RPM while initialization is blocked do not establish a missing telemetry source.

The factory previously read layout, startup animation and temporary full charge
before returning any control port. A rejected optional getter poisons the native
session, so its failure escaped initialization and was reported as a generic
battery-state failure before the battery query ran. Offline real-session regression
tests reproduce that coupling. They do not establish the meaning of the owner's
rejected status byte, which the bundle does not retain.

Startup animation now uses its existing independent service probe; temporary full
charge uses its existing battery-state probe. Both mutation capabilities still
require successful explicit readback and appear on the next capability refresh.
If optional layout metadata poisons a session, initialization fully disposes it
before one fresh identity, controller and interface admission, without repeating
the layout probe or guessing a region. A failed cleanup or cancellation prevents
reopening. No setter is part of initialization.

Experimental read failures retain their typed query and native/protocol diagnostic.
The firmware-query recorder also accepts the exact variable-response startup and
Power Mode Control GET shapes that were accidentally omitted from earlier exports.
A real temporary-full-charge query failure never becomes an inactive override.
Since PR #987 it leaves only that override unknown on Blade 18 (2023): the charge
limit stays confirmed and usable, because its limiter writes never depended on the
override. A limiter write stays blocked while OpenBlade last read or confirmed the
override as on. The fix needs the owner's normal
OpenBlade checks for physical confirmation, not another recording.

## Owner checks after initialization recovery, 2026-10-19

The owner tested `0.37.1-nightly.95+b54c6b65` and supplied separate
[fan-curve](https://github.com/user-attachments/files/33680970/blade-evidence-20261019-185828.Custom.Fan.Curve.zip)
and [remaining-check](https://github.com/user-attachments/files/33680969/blade-evidence-20261019-190948.Every.other.setting.zip)
bundles in [issue #739](https://github.com/OpenBladeProject/openblade-core/issues/739#issuecomment-6275137584).
These are owner reports and Windows inventory, with no control-call or special-key
observations. Factory-charger use is established by the maintainer's clarification.

The Balanced fan curve reports a blocked experimental write and unconfirmed
restoration. Silent fixed fans report an operation failure; Maximum Fans switches
off after attempts with Boost/High and Low/Low separately. Fn+P and Fn+R do not
act, while Fn+F2 works independently of OpenBlade. Startup animation remains
loading. Temporary full charge was skipped at 100%; keyboard-effect checks have
no finished report. None of these results establishes successful firmware
application or restoration.

Both inventories contain a `PC00.LPCB.TZRZ` PDH sample of 3182 tenths kelvin
(45.05 degrees Celsius), while the other known TZRZ path fails. Equal idle
samples do not prove a frozen CPU sensor or an exact CPU-package mapping.

Offline fixes now distinguish each shared experimental write-admission guard rejection and
stop one-shot firmware spinners after a completed unconfirmed read. Controls
remain disabled until readback is confirmed; a later successful refresh restores
them. The shared diagnostic and presentation fixes do not establish physical
recovery of the reported fan, startup, shortcut or temperature behavior.
Nightly .96 separately includes typed-query isolation from PR #824; it was
published after these checks. Keep physical follow-up in #739 and use the
existing source and evidence before considering any further owner request.

### Owner follow-up

Ask for one ZIP from **About > Export diagnostics**, with the existing settings
left unchanged. There is no need to repeat the earlier checklist, reproduce a
failed write, change CPU/GPU pairs, or discharge the battery for another test.
The ordinary OpenBlade export includes cached device verification, confirmed
state, experimental write-pause state, bounded command/query history, and the
Session Agent's persistent logs. The earlier inventory bundles do not include
that service recovery state. Pause further fan tests while restoration remains
unconfirmed; use the export to identify the next concrete issue on our side.

Treat Fn+F2 as the laptop's independent media-key behavior. Do not ask for further
Fn evidence unless the existing source, input-stage diagnostics and topology logs
leave a specific unresolved gap. An inactive GPU or two equal idle thermal-zone
samples do not justify a benchmark or sensor stress test. Temporary full charge
was skipped, so it remains untested rather than a reported failure.

## Source-backed setter acknowledgement correction

The owner bundles do not retain the returned setter bodies, so they cannot prove
why the fan operations failed. The pinned Synapse sources do establish a separate
contract error: OpenBlade required performance, fan, custom-level and Maximum Fans setters to echo the
request, although the vendor accepts a correlated successful status and only
parses the optional payload. The correction accepts bounded acknowledgements:
zero to four bytes for fan/performance mode, zero to three for fan targets and
custom levels, and zero to one for Power Mode Control. Existing independent mode, target and Power Mode Control
GETs still determine success. Invalid envelopes, failed status, mismatched
transactions, oversized replies and failed readback retain write-pause behavior.
No alternative write or replay follows an ambiguous result.

Exact-model source pins, all below `https://apps.razer.com/synapse/products/`:

| Product | Artifact under `<product>/mw/` | SHA-256 |
| --- | --- | --- |
| 672 / `02A0` | `rzDevice25.85ce8530211c29f3c304.js` | `DFB3E3612D36B20910AF02E61A17ED64A1FFD3781E09C63BAAEE7CBEFDEBCA24` |
| 671 / `029F` | `main.2ceb8f5607c0e7a5901a.js` | `CACF8758BF8B4DF35B7D51536830149ED428960AFEDF08CC81367E75520551D1` |
| 671 / `029F` | `rzDevice25LedMatrixBlade.44210ae56dcdfbe53eb0.js` | `C29BBE95CDF766A01919D6B09089E37302EECF321FA6B48158B830236852B565` |
| 671 / `029F` | `rzDevice25LedMatrix.51b6086238084861d253.js` | `DBA943F8A628EF05463028DAC13D9CC745CA3201C971AE08E7C863D1A592AF1D` |
| 671 / `029F` | `rzDevice25.5e330aa9fdf6f29eec62.js` | `41E7758114AD3605B5B3EE0E65E79AF3055124F775904902BA3285F710AF55C9` |

Product 672's public `setPowerModeControl` at character 141017 delegates through
module 34836's `_w` export to the setter at 52955; module 31509 maps its header to
`07/0F`. The fan parser/setter spans begin at 60353 and 61706, and its transport
response handler at 117937 accepts successful status without comparing payload
contents. Product 671's main selects `rzDevice25LedMatrixBlade` at character
61506. Module 77127 inherits 71513, which inherits the base module 74503.
That base's corresponding Power Mode setter is at 20394 and public fan setters
at 141280 and 141463, with the same optional parsing and no echo requirement.
The `0D/02` fan/performance parser and setter are at 2958/3448 (671) and
61214/61706 (672); the `0D/07` custom-level parser and setter at 7082/7516 (671)
and 65356/65792 (672) follow the same contract. The correction covers every
existing caller with authoritative readback, including performance changes,
Custom entry and levels, and the admitted 029F HyperBoost/Maximum Fans cleanup.
Offsets are zero-based characters in the pinned minified files.

The correction therefore covers `02A0` and `029F` through their reviewed source
contracts. Other model reply contracts remain unchanged. It does not admit a
new command or change the shared-mask pre-write guard: Maximum Fans still refuses
to overwrite another active Power Mode Control bit. This source review does not
establish that the owner's failed operations had this cause or that hardware
recovery is complete. Keep issue #739 open for that distinction.
