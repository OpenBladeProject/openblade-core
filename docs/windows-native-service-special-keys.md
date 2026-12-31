# Native Service special-key binding capability

The managed Service tells the Session Agent which special keys (M1 to M5) it may
bind: `capabilities.specialKeyBindingsAccess` and
`capabilities.writableSpecialKeySlots`. The native Service candidate publishes
the same pair when it is built with `service-special-key-bindings-v1`, so the
native Agent's special-keys role (`agent-special-keys-v1`) can admit a key. The
feature is off by default. Its build records the marker
`service-special-key-bindings-v1`, and both package readers
(`native_package::capabilities` and `NativeArtifact.Inspect`) refuse an image
that carries the feature or the marker by name until a packaging stage admits
it (the `WindowsNativeEpochTests` row covers the managed reader). No stage
selects it yet.

The feature adds no request, no hardware command and no write of its own. It
changes only the capability record the status publishes. It implies what a bound
key needs from the Service:

- `service-lighting-v1`, the lighting composition managed's port belongs to,
  which serves the `setLightingOverride` of a key that cycles the effect;
- `service-keyboard-driver-mode-v1`, the owner whose confirmed Driver mode gates
  the pair;
- `service-performance-shortcut-v1` and `service-one-shot-laptop-controls-v1`,
  which serve `cyclePerformanceShortcut` and `applyOneShotLaptopControl`, the other
  requests a bound key sends
  ([Native Agent special keys](windows-native-agent-special-keys.md)); without
  them a bound key would be swallowed and its action refused;
- `service-live-readings-v1`, which publishes the verified `firmware.modelNumber`
  the Agent's decode reads.

Each of those writes behind its own write admission, unchanged.

## What is published

| Status | `specialKeyBindingsAccess` | `writableSpecialKeySlots` |
| --- | --- | --- |
| Verified exact RZ09-0581 state, and its confirmed Driver mode is active | `ReadWrite` (2) | M1 to M5 (31) |
| Anything else: Driver mode Normal or unknown, an unverified status, a lost owner, or a build without the feature | null | `None` (0) |

## Managed source

- `ProductionLightingPort.CreateCapabilities`
  (`src/OpenBlade.Protocol/ProductionLightingPort.cs:121-126`):
  `ReadWrite` and `SpecialKeySlotSet.All` for an admitted port, otherwise null
  and `None`.
- The factory returns an admitted port only after `EnsureDriverModeAsync` reads
  Driver mode back (`ProductionLightingFactory.cs:231-245`; Driver mode enables
  the M1 to M5 reports, `ProductionLightingPort.cs:869-870`). Any open failure
  leaves null (`ProductionLightingSession.cs:961-990`).
- `WindowsVerifiedBladeDeviceProvider.cs:667-673` copies both members from the
  port's capabilities into the status.
- `Rz090528BrightnessLightingFactory.cs:228` publishes `ReadWrite` with
  `M1 | M2 | M3 | M4 | M5` for RZ09-0528, which is the same set as `All`.

The native equivalent of an open port is the Service's own confirmed Driver
mode on a verified exact device. The one final step is
`ReadSource::project_device`, which verifies the device (below) and then calls
`Snapshot::with_special_keys(driver_mode_confirmed())`. It runs as the last
step of `project_beside_thermal` (subscription refresh, `getStatus`, read
reply, mutation, stored replies and export) and of each publisher that does not
pass it and projects the public facts itself: the battery request's reply and
the lifecycle's battery notices (one shared `rebased_battery_status`), and the
Fan Stop and fan-curve messages. A new publisher that projects the public
facts must end with the same step. The mode is
`ReadSource::driver_mode_confirmed()`, bound to the current read admission and
the 15 s validity, and the device is the read source's verification, which
`project_device` decides just before (below) and only the exact RZ09-0581
Reader's confirmed read establishes. No member the status brought with it
(`deviceVerified`, `keyboardDriverModeActive`) is read for the pair, because a
subscription refresh is built from a base that never read the device. The same
step publishes `keyboardDriverModeActive` from the mode it holds. The
pair does not follow `confirmedState`, which keeps its 5 s retention. The
compiled baseline record carries the unconfirmed pair, and
`capability_record::set_special_keys` is the only place that publishes the
managed pair. The native Service identifies exactly one model, so the record is
published for that model and no other, and RZ09-0528 has no native status.

A steady Driver mode stays published across the 15 s validity. With the
capability composed, the owner step `REQUERY_LEAD` (5 s) before the acquire is
due only refreshes the held result with a read-only 00/84 job, and the read
job's own cadence queries from the same age, so the read is sent about every
10 s instead of 15 s. The acquire, the only step that writes 00/04, stays due
every 15 s as managed's is: a keyboard that goes back to Normal is rewritten at
15 s, not 10 s. Validity is unchanged, so an admission change, a Normal or
failed read and a real lapse still withdraw at once. The lead exceeds the 2 s
status refresh, the 500 ms origin tick that runs the step and a read job's own
time. Other compositions have no lead, and after an unconfirmed read there is
no early one: nothing is published that it could keep.

The pair is withdrawn from the next publication when the admission changes (low
power, a session change, a new device proof, a revoked reader or the shutdown
drain), when the owner records the mode as unconfirmed (Indeterminate), when a
read finds Normal (a competing controller), when the 15 s interval expires,
and when the device verification is withdrawn. A status is republished on a
refresh, so a loss is visible from the next one.

## Deviations from managed

- Managed keeps the pair while its lighting port stays open. Native follows the
  confirmed Driver mode and the device verification, so the pair is withdrawn
  where managed keeps it when a read finds the mode unconfirmed and after a
  session, power or suspend notice until the owner confirms the mode under the
  new admission. The Agent passes keys through until the next confirmation.
- Native has no separate "lighting port open" signal. The confirmed Driver mode
  is the only retained evidence, and no new read or write was added for it.

## Device verification on every publication

Native publishes managed's `DeviceVerified` from the same final step
(`ReadSource::project_device`, then `Snapshot::with_device_verification`).
A publication is verified when either its own read is fresh and admitted or
the read source's verification holds (`device_verification.rs`,
`ReadSource::retained_verified`).

Managed sets `DeviceVerified` from an observation that reads the device and
keeps it between observations; it has no steady-state observation. It
withdraws it on the third consecutive observation whose presence probe cannot
find the device (`ObservationFailureThreshold` = 3, ServiceControlRuntime.cs
573; `PublishUnavailableDeviceObservation` 18379, `ObserveFastPathAsync`
18633) or when a transition's admission fails (`PublishFullUnavailable`).
Misses one and two publish `CheckingConnection` and stay verified, and read
failures on a present device never withdraw it (18583-18598 publish
`PublishObservationUnavailable(deviceVerified: true)` after the third).

Native keeps it the same way:

- A confirmed read verifies the device for as long as reads stay admitted
  under the same device proof. It does not age. Low power and lost custody
  admit no read, so they withdraw it. A session, power or suspend notice (a
  new lifecycle epoch) carries it over, as managed keeps it across those
  notices, while the probe is clean and reads are admitted; the notice also
  owes the prompt read below. The device proof is the custody's lease
  generation, fixed for the life of the Service process, so in production
  only the lifecycle epoch changes; the tests also exercise a new proof,
  which withdraws the verification until a read under it.
- The presence probe is the status metadata's HID enumeration
  (`ObservedStatus::publish`, `ReadSource::probed`). It runs at every
  subscription refresh (2 s) and `getStatus`, so whenever any client
  subscribes, and the Session Agent always does. Every completed enumeration
  other than a matched host with one candidate control HID is a miss: no
  candidate, ambiguous or unavailable HID metadata, unavailable host
  metadata, or an unsupported host. The third miss in a row withdraws the
  verification until a confirmed read, and a candidate or a confirmed read
  starts the count again. A refresh that brought back no enumeration within
  its 1 s budget, or found the stalled observer still running, is no probe:
  managed's blocked probe delays its observation without failing it. Probes
  are not counted while reads are not admitted (low power, lost custody), as
  `authorize()` returns none there.
- The probe is an enumeration only. Managed's `TryGetVerifiedDevice` also
  opens and verifies the device. Neither the probe nor the verification
  admits a write: every write still takes its own fresh exact-device
  admission.
- A read failure counts nothing and never withdraws the verification.
- The 500 ms origin tick, as its last step, owes one ordinary read-only
  observation job (`ReadSource::verification_read`) under each new read
  admission, as managed observes after its lifecycle notices; a read under
  that admission by any caller settles it. While the device is unverified
  (never verified, or withdrawn) and the last probe found it, it owes one
  again once 15 s have passed since the last read job of any caller
  started, as managed's Driver-mode maintenance asks `TryGetVerifiedDevice`
  every 15 s (ServiceControlRuntime.cs 13040). So a failed startup read is
  retried within 15 s, a device the probe finds again is read at once after
  a verified stretch without reads, and failing reads repeat no more often
  than every 15 s, or at the end of the longer pause after reads the device
  did not answer (`thermal_pause`, up to 5 minutes, or 15 s for the first
  after a session, power or suspend notice). A verified device owes none in
  steady state. It has a 5 s
  deadline, asks for no live reading or Fan
  Stop class, and goes through the same custody admission as every read job:
  none in low power, without read custody or while the Fan Stop guardian
  blocks ordinary hardware. At shutdown the tick ends with the connections it
  serves.
- The verification outlives the read's published `confirmedState`, which
  keeps its 5 s retention. The capability record is the identified one while
  either holds. Past the retention a verified status carries the identified
  capability record and the special-key pair with `confirmedState` null and
  writes blocked, as managed's `PublishObservationUnavailable` keeps the
  record of a verified status (ServiceControlRuntime.cs 19946-19990). The tray
  reads that status as managed's verified status with an unknown confirmed
  state: `MainViewModel` shows the "current settings unavailable" message for
  `ConfirmedState` null or all-null alike, and every other use is null-safe.
- The Driver-mode owner follows the same verification
  (`ReadSource::driver_mode_verified`), as managed's step follows
  `TryGetVerifiedDevice`. Each of its jobs captures a fresh exact-device
  admission, and its acquire reads the mode back (00/84) before it writes, so
  the acquire keeps managed's 15 s cadence with no periodic thermal read.

So a subscription refresh, `getStatus`, the read reply, every mutation and
stored reply, the battery and lifecycle battery notices and the Fan Stop and
fan-curve messages all carry `deviceVerified: true`, and with it the verified
`firmware.modelNumber`, while the verification holds. The model is the
firmware capture's catalog model (the registry SKU, as managed's
`WindowsFirmwareVersionSource`), never a metadata guess. Both Agents then
admit a key from a native subscription status. Verifying never clears
`writesBlocked`, which is derived first: a refresh without its own fresh read
stays blocked. Withdrawing blocks writes, withholds the Driver mode and the
special-key pair, and publishes the unidentified record once the confirmed
state's retention has passed. Within the retention an unverified status keeps
its confirmed state and identified record, as managed's unverified
unavailable status keeps them.

Remaining deviations:

- Native's probe is an enumeration, and it counts each completed metadata
  observation, so several clients' `getStatus` calls can reach three misses
  sooner than managed's observations would.
- Native withdraws the verification in low power and while read custody is
  lost, where it admits no read.
- Managed's verified unavailable status keeps its `confirmedState`; native's
  keeps its 5 s retention. Every consumer gates on `deviceVerified` first.
- `keyboardDriverModeActive` is published on every status of the verified
  device from the same held result as the pair, so it ends with it 15 s after
  the last read. Managed keeps the last mode without an age limit.

## Verification

`capability_record.json` holds the `specialKeys` fragment. The managed vectors
`tests/data/capability-record-vectors.json` record it from the real
`ProductionLightingPort.CreateCapabilities` through the v95 codec
(`ServiceControlRuntimeTests.NativeCapabilityRecordVectors`: the `special keys`,
`special keys without lighting` and `every group` rows, which are managed's
open-port record), and the Rust tests replay every row. The Driver-mode gate is
pinned by `capability_tests` (confirmed, Normal, unknown, unverified, lost owner
and unavailable read). Regenerate the vectors with
`OPENBLADE_REGENERATE_NATIVE_CAPABILITY_RECORD_VECTORS` set to the vectors
directory.

The verification is pinned by `device_verification_tests.rs` (a confirmed read
verifies every refresh and keeps it blocked; ten minutes of refreshes with no
client read keep it, with the identified record past the confirmed state's
retention, and owe and send nothing; two probe misses keep it and the third
withdraws it; a candidate or a read resets the count; read failures keep it;
low power withdraws it and counts no probe; a lifecycle notice carries it over
and a new device proof withdraws it, each owing one read; a device found again
owes one read; failing reads on a found device owe one read per 15 s; a
failed startup read is retried within 15 s and verifies), by `status_source_tests`
(`each_metadata_observation_is_one_presence_probe`: every completed metadata
outcome reaches the probe; `a_stalled_metadata_observation_is_no_presence_probe`), by the Driver-mode owner tests (the acquire needs no recent
thermal read; five minutes with no client read keep the mode and the pair
current at the 15 s cadence with no mailbox read) and by
`writes_blocked_tests.rs` (verifying never clears a block). The Rust test
`native_subscription_frames_match_the_recorded_managed_agent_input` records a
verified subscription refresh after a Driver-mode read, the still verified
refresh after a session notice that withholds the pair, and the refresh after
three probe misses that withdraws the verification into
`tools/openblade-windows-host/tests/data/special-key-native-subscription-frames.json`
(regenerate with `OPENBLADE_REGENERATE_NATIVE_SPECIAL_KEY_FRAMES`), and
`ServiceReactiveLightingLoopTests.NativeSubscriptionFramesControlSpecialKeyInputAdmission`
decodes them through the managed codec into the real loop: the managed Agent
admits M1 to M5 for RZ09-0581 from the first and none from the others, and
keeps the verified RZ09-0581 device kind until the third. The
native Agent's decode reads the same frames
(`the_native_service_s_recorded_subscription_frames_admit_as_managed_does`).
