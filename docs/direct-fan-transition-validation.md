# Direct fan transition validation

On 2026-10-14, a typed, reversible test passed on a Razer Blade 16
RZ09-0581 (`1532:02E0`), BIOS 4.01, using the laptop's AC charger with
confirmed full-power AC admission. The result supports removing the separate
Balanced/Automatic preparation step for this command sequence.

This is physical validation of existing admitted commands, not a new vendor
oracle or a change to production admission. Tracking:
[issue #750](https://github.com/OpenBladeProject/openblade-core/issues/750),
[PR #751](https://github.com/OpenBladeProject/openblade-core/pull/751).

The developer commands used for these round trips have been removed. Commit
`91ce3a12` is the last one that contains them.

## Tested source and conditions

The validator was built from commit
`980342437abce615e5ce242f3d5194ee24659091`.

| Artifact | SHA-256 |
| --- | --- |
| OpenBlade.Capture.exe | `40010BA354AA6D0BCE1F11343F95535F2DF0EE0292853AB67BDA87062A8BE4BE` |
| OpenBlade.Protocol.dll | `8C1ED5120B1786E86E4F40758913EA7AD3EC20DB2FC15B55E7BB1319D152D87A` |

The original installed state was Balanced/Automatic with no performance or fan
override. A typed service operation prepared Performance/Automatic. The tray,
Session Agent and service then stopped, leaving the developer validator as the
only control-HID owner. Exact-device, competing-controller, ownership and
full-power AC admission were checked, including fresh admission before every
apply and restoration command.

## Direct round trip

Two independent baseline reads matched Performance/Automatic. The following
setter payloads were submitted through the existing typed commands:

| Step | Selector 1 | Selector 2 |
| --- | --- | --- |
| Enter manual state | `01010001` | `01020001` |
| Request fixed 5400 RPM | `010136` | `010236` |
| Restore saved Performance/Automatic | `01010200` | `01020200` |

No Balanced/Automatic preparation setters (`01010000`, `01020000`) were sent
between the Performance/Automatic baseline and manual entry.

Apply was acknowledged, and independent paired readback confirmed manual state.
Across 15 RPM samples, the fans settled to 5300 and 5100 RPM. The last three
samples were within the validator's 5000-6000 RPM tolerance for both fans.
Restoration was acknowledged, and paired readback exactly matched the saved
Performance/Automatic baseline. The validator reported success, with no
indeterminate partial write or manual recovery requirement.

## Original state and installed components

After service restart, startup reconciliation had already reapplied the original
Balanced/Automatic profile. The operator wrapper's final restore precondition
therefore rejected an additional write and returned a failure status. A fresh
read-only reconciliation confirmed the original profile set and all seven
saved overrides were unchanged, with no external changes or unconfirmed writes.
The physical validator itself had completed successfully before restart.

The service was running, with exactly one installed tray and one Session Agent.
All six protected installed-component hashes matched their pre-test values.
No installed binaries were replaced. Final reconciliation completed at
`2026-10-14T09:51:02.4690258Z`.

## Scope of the initial round trip

This result validates direct Performance/Automatic to fixed manual fans and
direct return to Performance/Automatic on the tested device and AC conditions.
Generic manual readback does not establish that Performance or Custom CPU/GPU
power settings remain effective while manual fans are active.

RZ09-0528, Custom power settings, HyperBoost, battery or USB-C transitions,
shutdown and sleep/resume were not physically tested. The installed production
Balanced gate remains unchanged; removing it is a separate product change.

## Additional validation before the native I/O fix

The installed service remained
`0.26.1+86e0d91f964298a6f7a4051997838433d56f7d26` throughout these checks.
The new developer scenarios were built and tested at
`4b972e01e58abb598dda3414b0f1473719a1e954`: 1666 Protocol tests and 481 `OpenBlade.Capture`
tests passed, with a zero-warning `OpenBlade.Capture` build and successful required hosted
checks. Independent review covered the write/readback path and operator recovery.

### AC and battery round trip: passed

An attended disconnect/reconnect using the same laptop AC charger produced:

| Observed power source | Confirmed performance | Confirmed fans |
| --- | --- | --- |
| AC before disconnect | Balanced | Automatic |
| Battery | Battery Saver | Automatic |
| AC after reconnect | Balanced | Automatic |

Original profiles and overrides were unchanged. No competing controller or
unconfirmed write was present. Source inspection confirms that AC, battery and
USB-C events share the transition handler; USB-C was not physically exercised.
This check began with Automatic fans and does not validate a HyperBoost exit
or a manual-fan power-source transition.

### Service-owned manual preparation: failed, original state restored

A first preparation was rejected by temperature admission before any setting
change or process shutdown. After a cool baseline was confirmed, one typed
service request attempted a persistent Fixed/5400 override to establish owned
manual fans for the shutdown check.

The installed service reported an indeterminate `NativeIoFailure` after manual
entry channel 2 of 2. Its target-only continuation then stopped on a failed fresh
pre-write read before submitting any fan target. The operator stopped before
service shutdown and before any new developer scenario ran.

Two subsequent read-only observations confirmed generic manual state, with
both fans at 3800 RPM, no HyperBoost, exact-device admission, full AC, no competing
controller, and no unconfirmed write. The saved Fixed/5400 intent remained, but
5400 RPM was not established. Only a Fans drift advisory was present; generic
manual readback was not treated as exact target confirmation or ownership.

After that reconciliation, one explicit typed request cleared only the test fan
overrides to their original null values. The service returned Applied with
confirmed readback. A fresh observation matched the original Balanced/Automatic
state, profiles and all saved overrides. The 5400 request was not replayed.
All six protected installed-component hashes were unchanged; the service,
exactly one tray and one Session Agent remained running.

The private diagnostic archive preserves the failure message. It does not
include the underlying native Win32 error or I/O phase, so the cause remains
unresolved; the result must not be attributed to firmware or a competing app
without further evidence. No raw archive or private configuration is included
in this record.

## Validation after the native I/O fix

The coordinated local installation of
`0.26.2+84e6300755cbfb5c3ca09d2629152a28d4f6fece`
([PR #753](https://github.com/OpenBladeProject/openblade-core/pull/753))
matched every published payload hash and preserved profiles and overrides.
The exact source passed 7630 solution tests, a zero-warning solution build,
163 installer UI tests, payload contracts, and independent source review.
The developer transition tool remained at source
`4b972e01e58abb598dda3414b0f1473719a1e954`.

### Service-owned manual fans with Spectrum active: passed

One typed persistent Fixed/5400 request returned Applied with confirmed manual
readback while Spectrum rendering remained active at 30 Hz. The operator's
six-second RPM window ended while the fans were still ramping, at 2700/2500 RPM.
No setter was repeated. Later read-only observations confirmed three consecutive
5300/5300 RPM samples, unchanged unrelated saved intent, full-power AC, no
competing controller, no drift advisory, and no unconfirmed write.

The earlier archive did not retain the native error or I/O phase. Source review
found independent lighting, thermal, battery, and RPM sessions could overlap;
PR #753 serializes them through confirmed native retirement and preserves native
diagnostics. The successful attended retest supports this fix under the tested
conditions, without establishing the unique cause of the earlier incident.

### Direct thermal and battery round trips: passed

The tray, Session Agent, and service stopped before the developer tool ran.
Fresh identity, ownership, controller, and full-power AC admission applied to
each setter and restoration.

| Round trip | Confirmed destination | Confirmed restoration |
| --- | --- | --- |
| Manual 5400 → targets 4000 → targets 5400 | Generic manual state; 4500/4500 RPM in the 4000 tolerance, then 5000/5000 in the 5400 tolerance | Exact paired Balanced/Automatic baseline |
| Manual → Custom/Automatic | Paired Custom/Automatic; saved CPU Medium/GPU High levels unchanged | Paired Balanced/Automatic and unchanged stored Custom levels |
| Manual → padless HyperBoost | Paired mode 7/Automatic | Exact paired Balanced/Automatic baseline |
| Battery limit 80 → 70 → protection Off → 80 | Limit 70 and Off confirmed directly; temporary full charge remained false | Limit 80 with temporary full charge false |

The target-only return used only the recorded target commands, with no repeated
manual-entry or Balanced preparation. Custom and HyperBoost were entered directly
from confirmed manual state. No candidate needed an intermediate default. All
four validators returned success, with no indeterminate partial write or manual
recovery requirement. Generic manual readback and RPM tolerance do not expose an
exact target register, fan subtype, or retained performance power limits.

### Shutdown handback and saved-intent startup: passed

The installed service successfully owned manual fans before shutdown. Independent
paired readback with the service stopped confirmed firmware Automatic handback.
After all developer round trips restored their baselines, service startup reapplied
the saved Fixed/5400 intent and confirmed manual state. One typed request then
cleared only the test fan overrides to their saved null values.

Final readback matched the original Balanced/Automatic, no HyperBoost, battery
protection 80%, temporary full charge false, and logo Off. Profiles and all saved
overrides were unchanged. All six protected component hashes matched the
post-fix/pre-validation baseline. The service, exactly one tray, and exactly one
Session Agent were running. Reconciliation completed at
`2026-10-14T14:27:36.1125860Z`.

### Final integrated installation and attended sleep/resume: passed

After main advanced with the device-state isolation fix, the Native I/O branch
was refreshed and its product version advanced to 0.26.3. Exact source
`bb78ad517b6d6c11fb3ab38e40af964f40a2be1c` passed 7680 solution tests, a
zero-warning build, independent integration reviews, and the unchanged publish
workflow. The coordinated local installation matched all payload hashes and
preserved saved intent. The old read-only operator rejected the newer IPC
version after installation; rebuilding it against matching contracts completed
verification without rerunning Setup or a setter.

The present user gave fresh approval before the final attended step. One typed
manual fan request returned Applied on this exact installed source, with fresh
manual-state, Driver, Spectrum, ownership, controller, and AC admission. The
first sleep attempt was reported as prevented by a building workload. The user
paused it and explicitly requested a retry. Fresh read-only admission confirmed
the existing preparation; no fan setter was replayed for the retry.

The user confirmed successful sleep and wake. Windows recorded Modern Standby
entry at `2026-10-14T14:56:43.6126039Z` and exit at
`2026-10-14T14:58:10.0536629Z`. Fresh post-resume observations confirmed active
control, generic manual fan state, saved Fixed/5400 intent, Driver mode, and
Spectrum ownership, with no competing controller, drift, or unconfirmed write.
The service's ResumeValidation record confirmed retained Fans and Battery
state. Lighting was excluded from its baseline comparison because writes occurred
after that baseline; a fresh observation independently confirmed Spectrum
ownership. Performance was unavailable for comparison in generic manual mode.
Exact post-resume fan targets and settled target RPM were not measured.

One typed request restored the original null fan overrides. Final readback
matched the complete original observable state, profiles, and all saved
overrides. Every installed payload hash matched the pre-test final-build
manifest, with the service and exactly one Tray and Session Agent running.
The retained command history contained no NativeIoFailure. Final reconciliation
completed at `2026-10-14T15:02:16.4204740Z`.

### Completed and unavailable scope

All available planned round trips and the final attended sleep/resume check
completed. No Razer Laptop Cooling Pad is available, so pad removal from owned
pad-required HyperBoost remains untested. RZ09-0528, USB-C-specific behavior,
and manual-fan or HyperBoost AC/battery boundaries were not physically exercised
in this session. Existing admitted lifecycle evidence and shared-handler source
checks may be reused where commands and conditions match; these results do not
invent coverage for another backend or prove deep-standby residency.
At the time of these checks, production transition gates were unchanged. The
production direct-transition changes were subsequently merged in
[PR #756](https://github.com/OpenBladeProject/openblade-core/pull/756); the
physical results above retain their recorded source identities.
