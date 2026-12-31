# Bounded installed native thermal mutation

This opt-in source composition extends accepted native mailbox observation with
`service-thermal-mutation-v1`. It does not select, install, run, or make the
native backend the default. The normal publisher and installed product remain
managed. Native Windows suppliers are compile-only during this stage's offline
verification; neither software fixtures nor compiled suppliers establish live
Windows or physical hardware proof.

## Reachable composition and authority

The compiled service artifact asserts the exact ordered capabilities
`private-service-custody-v1,service-mailbox-observation-v1,service-thermal-mutation-v1`.
The native artifact producer, native package consumer, managed artifact parser,
selection and Setup handoff consumers retain the same authenticated mailbox
handoff requirement. A correctly authenticated role inventory can carry this
composition. There is no new default native publishing or installation path.

The installed v95 dispatcher accepts typed `setPerformanceOverride` and
`reportApplicationContext` requests only in this composition. The SID comes
from the actual named-pipe peer token, with active interactive session continuity
checked before and after the operation. The real supplier independently matches
that SID/session/authentication LUID against the current Windows session token.
It checks the loaded committed origin, competing-controller absence and known
coarse power. Actual opened-port validation checks the reviewed exact RZ09-0581
host/HID identity. Per-command 07/8C readback classifies adapter sufficiency.
SCM power/session ingress other than a power-setting read advances a separate
lifecycle epoch and fences old operations while preserving loaded-origin
custody. Only STOP/SHUTDOWN or actual trust loss is terminal. Suspend sets the low-power gate, which blocks mutation
until a resume clears it; session events cannot establish resume. Fresh exact
WTSInfoEx active/unlocked session admission is required for mutation. Keyboard
lighting is the one exception. A matrix frame (slice L4d, `Capture::Frame`)
continues for the active console session while it is locked, as managed's do,
under the frame admission alone (`authorize_frame`); the capture is never a read
or write proof. With slice L4e the automatic lighting writes (`Capture::Lighting`,
`Capture::BesideFrame`) admit the locked console session too, with every other
check fresh, and, with the user's saved override policy on, a present competing
controller. Another session or user is always refused (`console_admits`). The
thermal capture keeps its lock refusal. The gate
starts clear, as managed does; display-off alone is not confirmed low power.

The existing ReadLease owns the managed handoff exclusion and the single durable
owner Store. It drains its actual native reader before publishing the genuine
first Reserved then Active records. Later epochs require an actual Retired
predecessor. It neither opens a second owner Store nor fabricates a first Retired
record. Only the process that activated that Store can publish its retirement.
The older hardware-compile prototype authority remains unavailable and is not
on this installed route.

A later process of a generation writes again only after a clean end: the
owner history is empty or ends Retired and the thermal journal is settled
([restart continuity](windows-native-package-epochs.md#restart-continuity)).
It then publishes its own Reserved and Active records, after that Retired
record when there is one. After any other end it obtains process-bound
read-only recovery custody once it holds the original exclusion and owner
writer handles. Its
separate read-run records do not certify an earlier process's retirement and
cannot activate a writer. Valid unresolved owner history remains readable and
prevents a new mutation reservation.

### Low-power gate

`openblade_domain::low_power_gate` ports managed `LowPowerGate`
(`LowPowerGate.cs:3-133`) as pure state over injected QPC timestamps. The
generation's low bit is the latch and each boundary adds one. A signal older
than the latest accepted one is stale, and a suspend at the latest timestamp
cannot undo a clear. A resume more than two seconds after the last boundary
adds two, unless a resume recovery retains that generation. DisplayOn clears
the latch but never re-enters it. `LowPowerGateNativeVectorsTests` records
`low-power-gate-vectors.json`, and the domain test `low_power_gate_vectors`
replays it. The two-second window is computed exactly. Managed scales by a
`double`, which can differ only within one tick of the edge, and only on a
clock whose frequency does not divide ten million.

The shipping epoch `Lifecycle` (`origin_lifetime.rs`) holds the gate under the
lock that guards the epoch. The gate replaced the former `awake` flag and is the
only low-power state. `notice` stamps each SCM callback with
`QueryPerformanceCounter`. `signal_for` maps a power event's
PBT_APMSUSPEND to `Signal::Suspend`, PBT_APMRESUMESUSPEND or
PBT_APMRESUMEAUTOMATIC to `Signal::Resume`, and a console display read from
off to on or dimmed to `Signal::DisplayOn` (see Power-setting notifications).
A session notice never signals, whatever its event number. Every power and
session notice but a power-setting read advances the epoch, a stale signal
included. Display-off, other display changes and AC/DC notices carry no signal
and do not fence (see Power-setting notifications). The
5 s duplicate-resume window decides managed dispatch, not gate state; it
belongs with the refresh dispatch in C3.

`epoch_for(WriteScope)` is the low-power clause of managed
`ScopedThermalWriteBlockReason` (`ServiceControlRuntime.cs:15410-15421`). Only
that scoped thermal clause is ported. Managed runs other cleanup while the gate
is set, under its own admission: the fan-stop release
(`ServiceControlRuntime.FanStop.cs:319-339`) and the keyboard Driver-mode
release. Neither is a `WriteScope`. The gate refuses `WriteScope::Ordinary`
while it is set. `active()` is `epoch_for(WriteScope::Ordinary)`. Every capture reads it, as do
`capture_settle`, mailbox custody and status, so nothing is captured in low
power. `WindowsGuard::authorize_for` compares the pinned epoch with
`epoch_for(WriteScope::Ordinary)`, or for a recipe between its setters the facts
behind it (below), before and after its Windows checks, so
per-write admission stays authoritative. `WriteScope::LowPowerCleanup` is
managed's `PriorAuthorityCleanup` exception for the low-power preparation: the
keyboard's Normal release and, after it, the exit of
[owned HyperBoost](#owned-hyperboost-service-hyperboost-v1). Native has no Fan
Stop guardian, so no fan cleanup runs
there. The gate admits it only while the exact suspend generation it captured
is current
(`IsActiveForGeneration`), so the next resume, DisplayOn or suspend ends it.
Only the Service's cleanup admission captures it (`CleanupGuard`, with
`CleanupScope::LowPower`; see Keyboard Driver mode ownership in
[the Service guide](windows-rust-development-service.md)). Owned Stop and
shutdown handback stay Ordinary, because managed blocks them in low power too.
D1 decision, revised: a low-power cleanup pins its suspend generation only
(`Lifecycle::fence_for`), as managed admits it on the generation and
ownership. The earlier epoch fence let a lock between the release setter's
acknowledgement and its readback turn a good release into uncertainty for the
rest of the process. Owned Stop and the shutdown handback keep the ordinary
epoch, which every notice moves, until their first setter row. A handback
under the fan owner's own capture is past that from its first check, because
the request that took the capture journaled its setters under it. `low_power()` returns
the current transition for timers that ask outside a write, and `None`
(unreadable or exhausted) means low power. Timers that need only the answer
use `low_power_or_unknown()`, which is true for `None`. Request-driven
reconciliation reads it before each step, where that check is the refusal,
and compares its generation across a step to classify a refusal the step's
write admission made (see Low-power deferral under Request-driven
reconciliation).

The epoch says only that a notice came. A recipe that has journaled a setter
no longer stops for that alone: `Lifecycle::in_flight` gives its capture an
`InFlight`, which the permit enters at the recipe's first setter row and which
then admits a moved epoch while the gate is clear and `Lifecycle` counted no
interruption since. A suspend, a resume, an unknown power event and a changed
Windows power kind each count one (`Fence`); a session notice, a
PBT_APMPOWERSTATUSCHANGE and the PBT_APMRESUMESUSPEND of a resume already
delivered do not. Until the gate has counted its first suspend or resume, every
resume notice does. `WindowsGuard` and `CleanupGuard` still read
every other fact before each setter. `in_flight_proof` gives the Reader the
captured epoch while the recipe is carried, so its comparison with the capture
holds. See
[A notice inside a recipe](windows-rust-native-fans.md#a-notice-inside-a-recipe).

### Power-setting notifications

Managed subscribes to suspend/resume, `GUID_ACDC_POWER_SOURCE` and
`GUID_CONSOLE_DISPLAY_STATE` with `DEVICE_NOTIFY_CALLBACK`
(`WindowsServiceLifecycleEventSource.cs:571-648`). The native Service
registers the two settings against its SCM status handle with
`DEVICE_NOTIFY_SERVICE_HANDLE` instead (`installed/power_notifications.rs`).
Each change then reaches the one SCM handler as `SERVICE_CONTROL_POWEREVENT`
with `PBT_POWERSETTINGCHANGE` and the same `POWERBROADCAST_SETTING` payload
managed reads, ordered against every other power and session notice. Suspend
and resume need no registration: `SERVICE_ACCEPT_POWEREVENT` already delivers
them. Managed's HID interface registration is a device trigger, not a power
notice, and is not part of this supplier. Only the thermal composition, which
accepts power events, registers.

`power_notifications::Supplier` places both against the SCM status reports.
It registers right after `SERVICE_RUNNING` is reported. Windows sends each
setting's current value when it is registered. SCM is expected to drop a power
event the current status does not accept, and `SERVICE_START_PENDING` accepts
none, so a registration during startup could lose the initial display state;
that drop is unverified and attended-only. After the RUNNING report the
initial value reaches the handler and the display state starts known, as
managed's does; until then it stays unknown and is never guessed. A
registration failure unregisters what it registered and fails that report.
Because native reports RUNNING before it registers, SCM then sees RUNNING
followed by STOPPED (failed). Managed's constructor throws before RUNNING is
ever reported, so it shows only the failed stop.

The Service unregisters in managed's order (power source, then console
display) before it reports `SERVICE_STOPPED`, because SCM may end the process
once it reads it. Both are attempted even if one fails, and the first outcome
is kept. An unregistration failure does not change the stop's own status:
managed's `WindowsServiceLifecycleEventSource.Dispose` rethrows it only at host
disposal, after `WindowsServiceLifetime` has reported STOPPED, so SCM sees the
stop's outcome. A failure exit there would make the restart actions setup
configures (`WindowsSetupPlatform.cs:461-465`, failure flag 1) restart an
intentional stop. The Service has no native diagnostics sink yet, so the
failure is kept for the caller and then dropped; the process exit releases the
registration. `Drop` covers an exit that never reached the report. The
registration calls sit behind an injected `Api`; tests never call the real
one.

`scm_host::control` forwards `event_data` only for a power-setting change. It
copies the header and at most one DWORD of the payload `DataLength` declares,
byte by byte, then `openblade_domain::power_setting::decode` ports
`TryReadPowerSettingDword`: a registered GUID, `DataLength` of at least four
and a DWORD of 0, 1 or 2, otherwise nothing. Managed has one callback per GUID;
the shared handler dispatches on the GUID instead. A refused payload is still a
power event, and the installed hook still samples the power kind.

A power-setting read does not advance the lifecycle epoch. Managed fences
nothing on a display read, which only toggles lighting suppression and
HyperBoost display-off preparation. It does fence the AC/DC read: that
callback is its only `PowerChanged` publisher
(`WindowsServiceLifecycleEventSource.cs:695`), and
`HandlePowerSourceChangedAsync` bumps `powerAdmissionEpoch` and
`pendingPowerAdmissions` (`ServiceControlRuntime.cs:12327-12328`), which gate
HyperBoost, drift validation, convergence, fan-curve maintenance, fan
recovery, the cooling pad and fan-stop entry. Native's fence for that source
change is `PBT_APMPOWERSTATUSCHANGE`, which still advances the epoch, so the
setting read would only fence a second time and abandon work captured
between the two notices. That Windows sends `PBT_APMPOWERSTATUSCHANGE`
for every AC/DC switch is attended-only. Suspend, resume, the other power
events and session changes still fence. The read still updates the display
state and can still signal `DisplayOn`.
`classify_console_display_transition` ports `ClassifyConsoleDisplayTransition`
exactly. The display state lives under the lifecycle lock, starts unknown and
changes only on a valid read, as managed's `consoleDisplayState` does. AC/DC
needs no decoded value: managed's callback publishes `PowerChanged` without
reading it, and the existing `observe_power_kind(sample_power_kind())` runs on
every power event. `PowerSettingNativeVectorsTests` records
`power-setting-vectors.json` (the classifier, the decode with malformed rows,
and the notice-to-signal mapping), which the domain test
`power_setting_vectors` and the host's SCM payload test replay.

A Modern Standby display-off sends no `PBT_APMSUSPEND`, so the gate stays
clear and nothing is fenced, as in managed. A later off-to-on read clears a
suspend whose resume was missed.

An automatic temporary-full-charge cancel on Battery survives a notice that
fences its tick. Every guard pins the epoch it captured and refuses once it
moves, so `battery_source_event` rereads the epoch after a refused capture or
authorization. A refusal while a later notice holds the epoch, or while low
power holds none, claims nothing, and the newer epoch makes the next tick read
the source again; a suspend is retried after resume. A refusal at the tick's own
epoch claims nothing either, and the cancel waits (below). After the claim, the
worker's own per-write admission can fail the same way. The claim
(`TemporaryClaim`) takes the owner, which it marks abandoned, and its intent,
and records the cancellation reservation it leaves in place. A fenced attempt
gives the claim back for the next tick in one of two ways. An attempt proven to
have sent nothing (its worker joined, and either never began the steps that send
the cancel's IDs or left every one of them held in the transaction pool,
`Transactions::unsent`) is rolled back: the rollback puts back exactly what the
claim took, or nothing. It refuses over a newer owner or intent, after an
independent read found the charge off since its confirmed positive, over
quarantined or unsettled storage, and once the reservation the claim saw was
spent or replaced. An attempt that sent some of the reserved IDs is restored for
a fresh-ID retry instead, as described next. Each fenced retry needs a newer
epoch, and only an SCM notice advances one, so those retries never outnumber
notices. An attempt that sent nothing at the tick's own epoch while its fresh
admission still holds, such as one whose write port failed to open, is rolled
back the same way at most twice per enable (`AT_ONCE`), and the tick's
coalescing mark is cleared so the next tick reads the source again. Any other
attempt that submitted no setter waits. A rolled-back retry reuses the enable's
reserved cancel IDs. The enable keeps those IDs pinned until it settles: it has
left every owner slot, any claim on it is decided and its cancel has joined
(`BatteryPermit::settle_pins`).

The pool never issues an ID again once it was sent without a correlated reply,
because a retry could then accept the first attempt's late reply. A restarted
Service also quarantines, from the journal's active tail, a still-live enable's
`cancel_ids` and the newest temporary-charge request's IDs. As far as its limit
allows, it adds earlier `superseded_ids` sets (see
[thermal history](windows-rust-thermal-history.md)). So a fenced attempt that
sent some of the reserved IDs is retried with fresh ones instead, when it
joined, journaled no submission intent and was not confirmed.
`TemporaryClaim::roll_back_spent` puts the owner and intent back under the same
conditions as the unsent rollback, and storage (`Storage::restore_spent_claim`)
admits it only on settled, unquarantined storage with no newer intent, when the
attempt journaled nothing and left the reservation unchanged, or its last row is
its own known-not-submitted 6. It replaces the spent reservation with the
fresh-ID retry's (`retry_capacity`, for the same enable), and the enable counts
the attempt (`CancelRetry::record_sent`). Every later automatic cancel of that
enable draws its IDs from the pool the way the enable drew the reserved ones
(`Reader::reserve_retained_pair`), and its record names the reserved IDs it
replaces in `superseded_ids` (see
[thermal history](windows-rust-thermal-history.md#temporary-charge-source-cancellation-ids)).
The Reader hands those IDs to the record once it names them (`retain`), and the
attempt settles them once it has joined; until then its retirement unpins them.
A fresh-ID attempt that ends without a setter can be repeated the same way with
other fresh IDs, until one journals its own Prepared row: the journal refuses a
second superseding request. One enable's cancels send at most five times
(`SENT_LIMIT`). An attempt that read the charge off has independent evidence, so
it is not restored either way.

An enable's cancellation reservation covers the retry: the larger of the
cancel's four rows and its Prepared and known-not-submitted rows followed by
the four rows of a fresh-ID retry at its largest (`cancellation_capacity`), so
a journal near capacity still holds the retry without rolling over or
refusing it. Another writer refuses while either reservation stands.

So of the 40 authorizations in each window map, the 7 before the first
request (the 07/8C power read) are retried with the reserved IDs and the 21
after it are retried with fresh IDs. The 2 after the submission intent
(progress 70) was journaled pause, even when the setter's pre-send checkpoint
refused, and the 10 after the setter was sent are never replayed.

A cancel that sent no setter and is not repeated at the next tick waits
(`cancel_retry`): a competing controller, a locked or other console session, an
adapter reading that is unclassified or still external after the unplug, or
another setting in the Power Mode Control byte. Battery evidence has already
ended the user's wish, and the desired state stays that way. The enable keeps
its ownership, its reserved cancel IDs and its journal room, so every other
writer still leaves room for the cancel. The warning is published once and says
what the user can do; it asks to close other control apps only when a competing
controller refused the cancel, and to set the fans to Automatic only when the
journal had no space for it. The cancel is tried again

- at the next power, session or resume notice that finds the laptop on battery;
  and
- while it stays on battery, after a pause: 15 seconds as long as at most one
  attempt has sent anything, then 30, 60 and 120 seconds after the second,
  third and fourth that did. An attempt that is not admitted waits the pause
  the last one that sent has set. It reads no firmware and uses no transaction
  ID, so it is not counted.

Each attempt takes the full fresh admission. The wait ends as follows:

| Event | Result |
|---|---|
| The cancel is confirmed, or the charge is read off | The warning goes away and the reservation is released |
| The setter's result is uncertain | Paused and never replayed; the journal is reconciled read-only |
| Five attempts sent, or a fresh-ID attempt journaled Prepared and failed | Given up: the warning says that OpenBlade will not try again |
| The user turns the charge off, on either power source | One setter; nothing is left to cancel |
| The user turns the charge on again on external power | The new charge replaces the old wait; its own cancel ends it at the next unplug |
| External power | No attempt and no firmware read until the next unplug |
| Suspend and low power | No attempt; the resume tries at once |
| Another setting's write is in doubt | No attempt until the journal is reconciled; the status names that write |
| Another session at the console | Waits; the return of the session that enabled the charge tries again. A status, an application report, a saved setting and OpenBlade's own reconciliation of that session end nothing |
| Another user or session asks for a change that writes, and is admitted | Given up before that user's store is opened, so that user is not refused behind it |
| The same while a write is in doubt | That request is refused, and the wait stays: no user can write until the journal is reconciled |
| The enabling session is admitted again with another logon, store or owner generation | Given up |
| The enabling user signed out | Waits, since the session is refused and not replaced; no firmware is read |
| Stop, a crash or a restart | Nothing is written; the charge stays on until the user turns it off, since the reserved IDs are no authority for a new process |

Managed ends the charge at its next transition on either power source. Native
does not on external power, because its journal admits an automatic cancel
only with a Battery reading. The warning therefore asks the user to turn the
charge off if they plug in first.

The requests that write are the performance, fan, HyperBoost, Fan Stop, GPU
clock, battery, lighting and one-shot laptop controls, a profile save and
`reapplyChangedSettings`. Until another user sends one of them, everything else
of that user that needs their store is refused: their saved settings are not
shown, and a request that only saves a setting fails.

Two limits are known:

- A cancel that succeeds after waiting does not run the profile's battery step
  again. The cancel changes the full-charge flag alone, so the charge limit the
  firmware already holds applies again, and the profile's battery settings are
  written at the next trigger, such as plugging in.
- An attempt that failed before its Prepared row leaves nothing in the journal,
  so a restarted Service does not know the transaction IDs it sent. Those are
  readings only, two for each attempt with fresh IDs and at most eight for one
  enable. No setter's ID is ever unknown.

The order of the intent row and the setter's checkpoint stays as it is:
checkpoint, row 70, then the setter's own pre-send checkpoint, then the send.
It is the write-ahead order every native setter uses. The intent must be
durable before the setter could be submitted, and the last admission check
must follow the append, so append latency cannot make it stale. An unsettled
70 fences the store, so no retry of either kind starts after it. Turning a 70
whose pre-send checkpoint refused into a known-not-submitted row would rest
on pool state that exists only in memory, and managed reads a 70 as pending.
The fresh-ID contract needs no change there.

Managed writes this cancel in the same
transition, since its Battery step has no write-block callback
(`ControlCoordinator.cs:1731-1738`).

What the remaining lifecycle work needs from this supplier:

- C1 (automatic power-source transitions) needs no time debounce. Managed
  coalesces repeated notices into one pending `PowerChanged` bit in a bounded
  channel. `HandlePowerSourceChangedAsync` first bumps the power admission
  epoch, then keys the transition on the resolved class change
  (`ChangePowerSourceCore`, `ServiceControlRuntime.cs:12351-12352`), not on
  the Windows power generation. The C1 port must keep that fence: native gets
  it from the `PBT_APMPOWERSTATUSCHANGE` epoch advance, and C1 must not drop
  it or move it onto the setting read.
- C2 (display-off work) is the origin tick's: it compares the display state
  itself (`observe_console_display`), since
  `openblade_domain::power_setting::power_event_signal` maps only
  `DisplayTransition::On` to a signal. Managed uses `DisplayOff` for lighting
  suppression and HyperBoost display-off preparation, and so does native; it
  never becomes a gate signal.
- C3 (resume recovery) needs managed's resume dispatch on `DisplayOn`: when
  the gate was set, `Publish` queues the same deduplicated resume path as a
  missed `PBT_APMRESUMEAUTOMATIC` (`WindowsServiceLifecycleEventSource.cs:363-368`).
  Native clears the gate but dispatches nothing yet.

The unwired lifecycle worker in `windows/scm/lifecycle.rs` was retired rather
than wired. It kept its own `Activity`, display state and resume window, and
nothing in the installed Service consumed it; wiring it would have made a
second low-power state beside the gate. The file now keeps only the read-only
power evidence that `installed/status_source.rs` includes. Its development
metadata fixture went with it.

Attended validation still needed on a live Service: both GUIDs are delivered
to the SCM handler with this registration; SCM drops a power event sent while
START_PENDING; the initial value of each arrives after the RUNNING report;
every AC/DC switch also delivers PBT_APMPOWERSTATUSCHANGE; a Modern Standby
entry and exit produce display notices and no suspend, and leave the gate
clear; and the gate clears after resume from both Modern Standby and S3,
including when the resume is missed and display-on recovers it.

## Saved intent and the bounded compatible slice

An existing protected ProgramData/OpenBlade/users/SID directory is selected only
after authenticated SID/session binding. SYSTEM or Administrators ownership and
safe inherited ACLs are admitted; untrusted modification or child replacement is
not. No legacy-root discovery, owner guessing, user-root bootstrap, or default
profile materialization occurs. The native writer retains its own exclusive
configuration writer handle, protected relative paths, atomic replacement and
independent byte readback.

Manual overrides at schemas 8 to 10 and the current 11 support Silent, Balanced,
Performance, Battery Saver, Battery Balanced and Custom (see
[preset recipes](#preset-recipes)),
Persistent and UntilPowerSourceChange lifetimes, and explicit nullable clear.
Every save writes schema 11, as managed does. Each setter clears
the other performance slot as managed setters do. Temporary state saved on
a classified source expires when a fresh classified power source differs.
Unclassified external power expires only battery intent and never establishes
full-power effectiveness; a temporary saved while unclassified follows the
first classified source within the same Windows power generation (see below).
No read of saved intent ends one: only a power reading does
(`Storage::observe_power`), and a status whose base fresh Windows power agrees
with, for the other power kind alone (`Storage::observe_windows_power`).
Existing manual fan detail/custom/GPU fields
are preserved when unrelated; schema 1-7 requires managed migration. As in
managed, a non-false `controlsKeyboardEffect` below schema 9 or a non-null zone
control below schema 10 or a Custom GPU Boost below schema 11 makes the document invalid. Stored fan speeds admit
managed's 5500 RPM maximum, while the fan write path keeps its 5400 RPM bound,
so a larger saved target is refused when selected. A fan request with a target
of 5500 RPM, which managed's decoder admits, gets managed's refusal, "Fans value
is not supported by the verified capability table.", and stores and writes
nothing. Managed stores the request before it refuses it. A target above 5500
RPM fails closed at decode. Unsupported saved lighting overrides are preserved and
refused rather than erased or labeled as corrupt. Future, malformed,
duplicate-member and interrupted documents remain unchanged. A compatible
committed profile/preferences/commit envelope at schema 25, 26 or the current 27 is required when an aggregate exists. The same
legacy lighting rejections apply to it, and a schema-26 aggregate gets managed's
`PreserveLegacyIndependentProfileIntent` lighting normalisation on read. Hashes
and consumed typed thermal fields are validated before saving. This does not
implement all managed profile payload semantics or migrate/modify the aggregate;
schema 24 still needs managed migration first.

Without `service-profiles-v1` the installed Service does not serve
`updateProfiles`. The request gets managed's typed
`IPC request operation is unsupported.` failure (see
[unserved operations](windows-rust-development-service.md#managed-operations-the-installed-service-does-not-serve)),
and the aggregate stays exactly as managed wrote it. With that feature the
request is served as described under [Saved profiles](#saved-profiles-service-profiles-v1).

As in managed, every supported AC preset and the observed AC fan selector are
admitted on both classified external classes: an adapter at or above its
recommendation (PluggedIn) and a limited one (USB-C). The commands are the
same. Each setter needs a fresh adapter reading that agrees with Windows AC
presence (managed `AdmitOrdinaryThermalCommandAsync`). A class change between
setters continues only while the request's destination is the same for the new
class; battery, lost presence or a different destination stops the pair without
replay. A fan row can therefore journal
the Performance selector (2) with the limited source (2). Deployment readers
before `d6ce3339` reject such a row as invalid history, which fences
retirement, upgrade and mailbox custody fail-closed. The Rust `FanRecord` and
the managed `WindowsNativeFanHistory` reader both consume
`tools/openblade-windows-host/tests/data/fan-history-v3-limited-source.json`.
Battery presets are outside this writer.

### Preset recipes

Each admitted destination is one reviewed exact-RZ09-0581 0D/02 pair
`[1, channel, selector, 0]`, after managed `ProductionBatteryPort.SetPerformanceAsync`
(`src/OpenBlade.Protocol/ProductionBatteryPort.cs`) and the captured, applied,
read-back and restored entries of
`src/OpenBlade.Protocol/Fixtures/Rz09_0581_02e0_3_01_BatteryProduction.json`:

| Preset (wire value) | Selector | Fixture actions |
| --- | --- | --- |
| Silent (0) | 5 | `performance-silent-channel-1/2` |
| Balanced (1) | 0 | `performance-balanced-channel-1/2` |
| Performance (2) | 2 | `performance-performance-channel-1/2` |
| Battery Saver (3) | 3 | `performance-battery-saver-channel-1/2` |
| Battery Balanced (4) | 6 | `performance-battery-balanced-channel-1/2` |

`InstalledThermalPreset` carries the wire value and selector; a protocol test
compares every encoded pair with the fixture. Each pair is written directly
from every confirmed state, manual fans included, with no Balanced or default
intermediate, and only the destination's own selector with Automatic fans
confirms it. Power admission follows managed `AdmitOrdinaryThermalCommandAsync`
(`ProductionBatteryPort.OrdinaryThermalPower.cs`) per destination
(`thermal_mutation::admits_class`):

- Silent, Balanced and Performance are ordinary commands. Every setter needs an
  external reading (full, limited or unclassified) that agrees with fresh
  Windows AC presence. Battery refuses them.
- Battery Saver and Battery Balanced (`IsBatterySelectorCommand`) are also
  admitted on battery, read with Windows battery, and on a classified adapter
  that agrees with Windows AC. Unclassified power refuses them. Managed skips
  the adapter read on Windows battery; native still reads 07/8C and needs it to
  read battery. The Windows battery reading must hold until that setter's SET
  is sent, as Windows AC must for an external reading.

A class change between setters follows the rules under
[unclassified external power](#unclassified-external-power). Each setter is
admitted by its own reading, so a battery preset continues across an unplug
or a plug-in while its destination holds on the new class, as in managed, and
an AC preset stops on battery without replay. Saved-intent selection is
unchanged: battery selects only the battery presets
(`automation::performance_source_eligible`), so an override saved on AC is kept
and not written on battery.

On classified power, managed
`ValidateThermalOverrideCombination` checks a performance request before
anything is stored, and native does the same with the ported
`ProfileSetValidator.ValidatePerformanceFanCombination` and the exact RZ09-0581
policy profile saves use. The preset is the requested one (the power profile's
for a clear) and the fans are the saved fan override (the profile's without
one). A rejection is Failed with managed's text, for example:

- on battery, Silent, Balanced, Performance and Custom: "The requested intent was
  rejected: The performance preset is not valid for this power source."
- under a saved ManualCurve fan override, Battery Saver and Battery Balanced:
  "The requested intent was rejected: The performance and fan combination is not
  supported by the active validation policy." Fixed and Maximum fans admit them.

A class that disagrees with Windows is not managed's source. A battery reading
under Windows AC or unknown power is blocked before anything is stored, as
managed maps it to ExternalUnknown (`ResolveCurrentPowerSourceAsync`) and
`ExecuteScopedMutationAsync` blocks it: Blocked, "Hardware application was not
confirmed. The external power adapter could not be classified; overrides and
control writes are blocked." The reading does not expire temporary overrides.
Managed returns Battery whenever Windows reports battery, without sampling the
adapter, so the check runs against managed's source (`managed_power_source`).
A performance request on an external reading under Windows battery, or under
unknown Windows power, fails fresh admission first and stores nothing. A fan
request there is checked as Battery (see [native fans](windows-rust-native-fans.md)).

A fan request runs managed's `SetFanOverrideCoreAsync` checks on the same
classified power, before anything is stored: `FanControlPowerPolicy.IsAvailable`
for a requested mode ("The selected fan mode is unavailable on this model and
power source.", ManualCurve on battery), then the combination check with the
saved performance override, persistent or an unexpired temporary, or the
profile's preset, and the requested mode, or the profile's fans for a clear.
The saved override is not filtered by source here, as in managed: on battery a
saved Silent or AC preset rejects every fan request, a clear included. A
rejection is Failed with "The requested intent was rejected: " and managed's
text, and Stop still hands back an owned manual change.

Managed leaves confirmed HyperBoost for a battery preset indirectly
(`CanExitHyperBoostDirectlyTo`, `ProductionBatteryPort.cs:832-834`; the RZ09-0581
`HyperBoostBaseModeAdmissionSource` admits direct exits to Silent, Balanced,
Performance and Custom only). A direct exit to Silent keeps the first
reading's classified external class, as the Performance exit does. Without
`service-thermal-hyperboost-exit-v1`, native stores a battery request under
confirmed HyperBoost and replies Blocked without preparing a row
(`Plan::NoDirectPath`).

#### HyperBoost exit to a battery preset (`service-thermal-hyperboost-exit-v1`)

The feature implies `service-thermal-mutation-v1` and enables
`openblade-domain/hyperboost-exit`. It ports managed
`ExecuteThermalSettersAsync` (`ProductionBatteryPort.cs:2277-2528`) with its
`hyperBoostExitActions` (passed at 806-811 for a battery destination):

1. Managed classifies the adapter once for the exit (2324-2336) and needs
   full, limited or battery. Native takes this from its first 07/8C reading,
   which must agree with Windows, as for any battery preset.
2. The `hyperboost-restore-balanced` pair
   (`Rz09_0581_02e0_4_00_HyperBoostProduction.json:28-48`; the same payloads as
   `performance-balanced-channel-1/2` at
   `Rz09_0581_02e0_3_01_BatteryProduction.json:179-196`), written at 2337-2397.
   `PresetPair::hyperboost_restore` encodes it, and a protocol test compares
   it with that fixture and with the Balanced pair.
3. An independent full thermal read (2399-2408). Anything but Balanced with
   Automatic fans and HyperBoost inactive stops as indeterminate:
   `thermal_mutation::restored`.
4. The battery pair (2428-2495), then the final read (2501-2526), which only
   the battery preset with Automatic fans confirms.

That is 12 exchanges and four setters. Each setter keeps native's own 07/8C
reading, fresh Windows check and fence admission (`PowerFence`), and the pace
check before the first setter counts the whole recipe, so a recipe that cannot
finish inside the operation budget is refused before any intent row. The row
journals 0, then 80-83 (restore intent and acknowledgement per setter), 1-4,
then 5; `Prepared` reserves every transaction ID first. Managed decides the
plan from the port's own fresh read, and native from the reading the request
was resolved on: when firmware has already left HyperBoost the request is the
direct battery pair. When firmware leaves HyperBoost for anything other than
Balanced after the restore pair, the intermediate read fails in both and the
row stops at 83. A possibly submitted setter, a failed or unconfirmed
intermediate read and a final mismatch each leave the row unsettled; later
requests and a restart are fenced, and nothing is replayed.

Native differs from managed here in these ways:

- Managed admits no command of the recipe after classifying the adapter: no
  per-command ordinary admission after the exit (2450,
  `ordinaryControl && !exitedHyperBoost`). Native reads 07/8C before every
  setter and admits it as it would admit that battery preset's own command.
  An unplug, a plug-in or a full-to-limited change between or during the pairs
  therefore continues a persistent request, as managed's recipe does. A
  reading that disagrees with Windows, an unclassified reading, or a Windows
  kind change across a setter's query or between its reading and its send
  stops it where managed completes: at the first setter nothing is submitted
  and the row retires; at a later one the last acknowledged row, 81, 83 or 2,
  stays unsettled. A classified source change retires a temporary override
  (a shortcut's included), so the request no longer stands and the exit stops
  at the setter whose reading saw it, in the same way. An unclassified
  reading is refused by the battery preset's class rule first and retires
  no temporary.
- Managed's exit classification ignores Windows; native refuses a class that
  disagrees with Windows (for example a battery reading under Windows AC)
  before storing, as for every battery preset.
- On a failure managed replies Failed, `Performance override intent was
  stored. Hardware result: Performance write is indeterminate: <stage
  message>` and reconciles from its own fresh readback, leaving no write
  pending. Native replies Blocked with the reconciliation reason and fences the
  store until the handback, the existing deviation for an
  uncertain submission (see [reply parity](#reply-parity-with-managed)).
- Storage reserves a battery row's longest legal chain, the restore chain,
  even for a direct battery pair, which leaves four rows unspent.

`ServiceControlRuntimeTests.NativeHyperBoostBatteryExitVectors` records
managed's reply and pending state for HyperBoost to each battery preset on
Battery, PluggedIn and UsbC, on success and on each stage's failure with
either readback
(`tools/openblade-windows-host/tests/data/hyperboost-battery-exit-vectors.json`),
and `hyperboost_exit::managed_hyperboost_battery_exit_vectors_replay_through_the_dispatcher`
replays every row. Success matches managed's status and setter sequence; the
failure rows pin the deviation above. Both package readers refuse the feature
and its marker by name ("The HyperBoost exit is not admitted for
packaging."). The recipe is source-reviewed only: it has not been run on a
laptop.

#### Owned HyperBoost (`service-hyperboost-v1`)

The feature implies `service-thermal-hyperboost-exit-v1` and enables
`openblade-domain/hyperboost`. It serves the `setHyperBoost` operation
(`enabled` true or false) on exact RZ09-0581 and ports managed
`SetHyperBoostCoreAsync` (`ServiceControlRuntime.cs:6840-7857`) with the
port's `SetHyperBoostCoreAsync` (`ProductionBatteryPort.cs:869-940`). A request
is one performance step under the thermal gate, with the same caller, custody,
fresh exact-device and controller admission, durable journal, per-setter power
admission, GPU clock fence, independent readback and stop-on-ambiguity as every
other native thermal write (`hyperboost_mutation.rs`).

Entry writes the `hyperboost-enable` pair, 0D/02 `[1, 1, 7, 0]` then
`[1, 2, 7, 0]` (`Rz09_0581_02e0_4_00_HyperBoostProduction.json`), which
`PresetPair::hyperboost_enable` encodes; a protocol test compares it with that
fixture. Only an independent read of HyperBoost with Automatic fans confirms
it. The row is destination 100 with no requested override and journals 0,
1-4, then 5. Exit writes the saved destination at the fresh class: on
RZ09-0581 every saved AC base is a direct exit (`CanExitHyperBoostDirectlyTo`),
so native writes that destination's own pair once, and a saved battery preset
takes the [restore recipe](#hyperboost-exit-to-a-battery-preset-service-thermal-hyperboost-exit-v1).
An entry stores no intent; an exit stores none either and restores the saved
one.

An explicit exit (`setHyperBoost` false) also returns the saved manual fans, as
managed `RestoreHyperBoostIntentAsync` does. The exit runs first: its rows settle
on a readback of the saved preset with Automatic fans. Saved Automatic fans need
nothing more. For saved Fixed, Maximum or curve fans, one step of the fan writer
follows under the same operation gate (`Runtime::return_saved_fans`). It is a
[reconciliation's](#request-driven-reconciliation) fan step: its own capture,
power, controller and device admission, the reviewed entry recipe of the restored
preset, journal rows under an id of its own, ownership and readback. It applies
only at the power class whose intent the exit restored. A curve enters with both
fans at maximum, and its loop takes over.

- When both are confirmed, the reply is Applied with managed's text,
  `HyperBoost is off and the prior <name> performance and fan intent is
  restored.`
- When the exit is confirmed and the fans are not, the reply is Failed with
  managed's text, `HyperBoost is off, but the prior performance or fan intent
  was not fully restored. <reason> OpenBlade will not retry an indeterminate
  write.` The reason is the fan step's own: no reviewed recipe (manual fans under
  Custom, or a curve on battery), a power source that changed or could not be
  classified after the exit, a laptop entering low power, a refused admission or
  the store's reconciliation reason. A fan setter that may have been sent leaves
  its row unsettled, which fences every later thermal write. Nothing is retried,
  and nothing is owed.
- A low-power notice after the exit's rows confirmed and before the first fan
  setter leaves the saved intent owed (`owe_stored_intent`), as every other
  native write the low-power gate stops does. The first reconciliation after the
  resume then returns the fans. The reply stays managed's not-fully-restored one,
  or, when the notice came before the exit's own reply was admitted, the general
  Blocked reply of a lost admission.
- After a confirmed exit no status shows a reading from before it, which has
  HyperBoost on. When the fan step may have been submitted without a confirmed
  readback, `confirmedState` is null until the next thermal read
  (`Snapshot::end_earlier_readings`).
- A failed GPU half, an exit that found HyperBoost already off and an exit that
  leaves the laptop in Balanced run no fan step, as managed's do not.

The two steps together can need more than a single recipe's 6 s, so an exit has
the 11 s reconciliation budget and bounds itself (`readiness::reconciles`). It
starts nothing once its deadline has passed, and a step still waiting 1 s after
the deadline is dropped, which the reply says. A fan step that runs late therefore
cannot lose the reply of an exit that was confirmed. An entry keeps the 6 s.

The returned fans are OpenBlade's own, so turning HyperBoost on again is refused
until they are handed back to Automatic, as over any fan change OpenBlade still
owns; managed enters from its own manual fans. The exits at the battery boundary,
at a console display-off and after the cooling pad left restore the fans through
the reconciliation that follows them, and a Stop or a suspend leaves them
Automatic. Without the lifecycle triggers no probes are composed, so every
HyperBoost request is refused.

With [GPU clock tuning](#gpu-clock-tuning-service-gpu-clock-tuning-v1)
composed, an entry is admitted over a saved GPU clock effect and writes nothing
to the GPU, as managed's entry does (`IsSupportedHyperBoostRestoreIntent`
treats the tuning as an optional part of the intent; the entry writes
HyperBoost alone, whatever the driver holds).
An exit, explicit (`setHyperBoost` false) or at the battery boundary of a
reconciliation, also restores the saved tuning, as managed's restore applies it after the firmware exit
(`SetGpuClockOffsetsAsync`). No GPU call precedes the exit's rows: the step
selects the tuning (`Half::Deferred`), and only after the firmware readback
confirmed the destination, under the same write admission, does one GPU call
read the managed offsets and decide the half as for a confirmed destination:
the relinquish when no tuning is saved, nothing when the offsets match,
otherwise the GPU-only setter, never the paired write. The pace reserves
nothing for it. Any GPU failure after the confirmed exit, a pending
confirmation, an unresponsive or abandoned call, a call left no time to
start, a refused or failed setter, or saved tuning managed would not accept,
replies Failed (status 3) with managed's not-fully-restored text,
`HyperBoost is off, but the prior performance or fan intent was not fully
restored. <reason> OpenBlade will not retry an indeterminate write.` A call that is
indeterminate, or that outlives the request, fences every thermal writer until
a read-only resolution, and is never replayed. A call that outlives the
request begins no NVML submission afterwards, so its setter never follows the
reply (see [GPU clock tuning](#gpu-clock-tuning-service-gpu-clock-tuning-v1)).
An uncertain or outstanding GPU
submission found before the rows still refuses the exit at the shared GPU
fence, as managed's pending confirmation does. The exit at the battery
boundary decides its half at the battery class, where no tuning applies, so it
relinquishes the management after the battery preset's readback, as managed's
recorded boundary exit does (`batteryBoundary` in
`gpu-tuning-restore-vectors.json`); a GPU failure there replies the exit's
not-fully-restored status 3 and, as any exit that does not settle, runs no other
step of that reconciliation. The exits at Stop and at a suspend (`cleanup`) call
no GPU.

Only an entry needs an admitted saved intent. As managed submits every exit and
skips only its restore step (`restoreIntentSkipped`, 7118-7127), an exit whose
saved intent native cannot restore, a saved GPU clock effect without a composed
lane, or no saved destination at the class, still
leaves HyperBoost. It writes managed's unowned
exit, the Balanced restore (`ownedHyperBoostBaseMode ?? Balanced`, 7066; the
`hyperboost-restore-balanced` pair has the Balanced pair's payloads), as a
Balanced row with no requested override, and settles on an independent read of
Balanced with Automatic fans. The saved intent and the desired state it projects
are unchanged, and the reply, after managed's skipped-restore reply (7833-7835),
says so: `HyperBoost is off and the laptop stays in Balanced until the power
source changes.` followed by what was not applied. Managed's exit makes no
ordinary per-command power admission, so each setter of this exit is admitted on
a classified class that agrees with Windows, battery with Windows battery
included (`thermal_mutation::admits_restore_class`), and a class change keeps
it. The reply names the reason found at the class the exit resolved; a
classified class change between setters keeps that reason, as managed resolves
its restore intent once. The journal, GPU fence, custody, device, pad and
readback checks all still apply.

An outstanding owned fan change refuses every exit before any row, whatever the
saved intent: the thermal history admits no performance row while a fan owner
is outstanding, so the row would leave the journal unreadable and owned Stop
unable to hand the fans back. The exit checks it before resolving the saved
intent, and the thermal store also refuses to append a performance row while a
fan owner is outstanding. The reply is `HyperBoost was not turned off because
OpenBlade still owns an earlier fan change. The fans are already on firmware
Automatic. Restart OpenBlade to hand them back, then turn HyperBoost off.`
HyperBoost reads Automatic fans, so owned Stop closes the change without a
setter, and the exit is admitted after the restart.

The gates run in managed's order, each citing its managed line at the native
gate:

| Managed | Gate | Native reply |
|---|---|---|
| 6943-6952 | Probes unavailable (no composed pad and journal reader) | Blocked, `HyperBoost control is unavailable right now.` |
| shared | Exact device, controller, custody, quarantine, fresh 07/8C class with Windows agreement, pending journal, GPU fence | The shared thermal refusal |
| native only | Managed's ownership journal neither absent nor Relinquished, or unreadable | Blocked, the journal-pending reply below |
| 6965-7002 | Already in the requested state | Applied, `HyperBoost is already active.` or `HyperBoost is already off.`, before the GPU fence and with nothing prepared |
| 7004-7023 | Pad path selection | The exact pad selects the pad path, in a build with `service-cooling-pad-v1`. Without it a connected pad refuses |
| 7024-7032 | Fresh confirmed state | Holds for every reading the Reader decodes |
| 7134-7140, first for an unclassified external reading | Managed resolves ExternalUnknown's intent and then refuses the source; native's saved layer has no destination for that class | Blocked, `HyperBoost requires a confirmed external power source.` |
| 7121-7132 | Entry only: admitted saved intent at the class, no outstanding owned fan change, a saved aggregate, no GPU clock effect without a composed lane | The fan handback reply, or Blocked, managed's intent text. An exit refuses the fan change first, with its own reply, and otherwise skips the restore (above) |
| 7134-7140 | `PowerSourcePolicy.IsExternal` | Blocked, `HyperBoost requires a confirmed external power source.` |
| 7142-7159 | Fresh pad absence, or the exact pad | Blocked, managed's pad-absence text, for a failed or ambiguous observation |
| port 914-922 | Entry base: Silent, Balanced, Performance or Custom with Automatic fans, or manual (Maximum) fans | Blocked, managed's precondition text |
| 6806-6812 | Per-command revalidation before each enable setter | The same pad path again, and the journal before every setter of either direction |

Each gate has a concrete source reason: managed's own check at that line, or,
for the journal, managed's ownership of its own recovery
(`ReconcileUnexpectedExitAsync`, 11456-11648). No gate is a prerequisite
transition: entry goes directly from every admitted base, and exit goes
directly to the saved destination.

The cooling pad (1532:0F43) is observed read-only. How depends on the build:

- With `service-cooling-pad-v1`, native makes managed's own observation
  (`cooling_pad::windows::observe`): the exact control collection must be
  present once. Such a pad selects managed's pad path, which writes the same
  pair on RZ09-0581, and every enable setter must find it again. The reply is
  managed's `HyperBoost is active. Keep the supported cooling pad connected.`
  An ambiguous or unreadable pad refuses.
- Without it, the pad is matched by the present HID interfaces' hardware IDs,
  without opening any interface (`discovery::hardware_id_present`). That does
  not establish the exact accessory, so a pad refuses the entry.

In both, absence needs a complete scan with every row readable, and a pad that
appears before either enable setter of a pad-less entry refuses. HyperBoost
never writes an accessory command or assumes a pad.

While native owns a session that entered with the pad, a confirmed absence of
the pad runs one exit, as managed's observation does (`hyperboost::pad`). It is
[the Service's own cleanup exit](#exit-after-the-pad-left), so it also runs in a
locked session. Managed journals the path a session entered on. The native
thermal history has no such field, so native keeps it in memory: after a Service
restart an owned session stays on without the pad, on this model's other
admitted path, until an ordinary exit ends it.

Journal decision. Native keeps its own row family and hands back to managed
through the existing handback (option b), rather than writing managed's
`hyperboost-ownership.json` (option a). Native rows are ordinary thermal
history rows with destination 100, so the existing frontier, fence,
reconciliation and package readers carry them without a second durable store,
and native never writes a file whose recovery managed owns:

- Native honours managed's journal. Before the request and again before each
  setter, native reads `hyperboost-ownership.json` read-only and proceeds only
  when it is absent or a recognized Relinquished document
  (`hyperboost_journal::journal_safe`, managed
  `IsSafeMaintainHyperBoostJournalBaseline`). Anything else, or a read that
  fails, replies Blocked with a text for the state (`Probes::journal_refusal`).
  RestorePending: uninstall but keep saved profiles, install the previous
  version, connect the charger, choose **Retry saved setting**, then install
  this version again. EnablePending and OwnedConfirmed: the same way, but close
  Synapse and other fan or performance software and turn HyperBoost off there.
  Nothing shorter works: the previous version's installer refuses to replace a
  native one, and only an uninstall that keeps the data keeps the record. A
  document that cannot be read asks for a restart and then a report. Setup refuses the
  switch before any of this can happen (see [the switch from managed](windows-native-package-epochs.md#unfinished-work-at-the-switch-from-managed)).
  The reader fails closed: managed matches member names in any case,
  takes the last of duplicate members, ignores unknown members and reads
  numbers from strings, so native accepts only the camelCase members managed
  writes, each once (no two names equal ignoring case at any depth), with JSON
  numbers for the document's own members, every member type-checked in every
  schema, the settings records bound as stored profiles bind them (which, as
  managed does, read an integer from a string), no recovery baseline, and the
  update time as a full timestamp with its offset. `NativeHyperBoostJournalVectorsTests` records
  managed's verdict on journals its store writes and on edits of them
  (`tools/openblade-windows-host/tests/data/hyperboost-journal-vectors.json`);
  `managed_journal_vectors_replay_through_the_native_reader` asserts that native
  never admits a journal managed refuses and names each case it refuses that
  managed admits. Each row also names the state managed reads and whether Setup
  accepts the document; `setup_accepts_only_what_the_native_reader_admits` and
  Setup's own tests replay those.
- Managed recovers after a native run. `WindowsNativeThermalHistory` admits
  destination 100 rows only from an artifact whose capabilities name
  `service-hyperboost-v1`. The handback classifies an unsettled HyperBoost row
  as `pending` family `hyperBoost` (progress 1-4) or `abandonedPrepared` (0).
  Managed latches a pending HyperBoost confirmation for it, matched by
  `MatchPendingHyperBoost` against HyperBoost active with Automatic fans, and a
  disagreeing thermal reading is a mismatch. An exit's rows are ordinary
  Performance rows; a reading of HyperBoost, which reports no preset, resolves
  them as a mismatch (`WriteConfirmationPolicy.MatchNativeHandback`), so an exit
  stopped before its first setter is reported for a reapply instead of waiting.

Native differs from managed here in these ways:

- Managed retries a KnownNotApplied setter once; native retries nothing.
- An unconfirmed final read replies Blocked with the reconciliation reason
  and fences writes, where managed replies Failed after its own fresh
  readback.
- A connected pad refuses entry; managed enters through its pad path.
- The exit at the battery boundary names the restored performance only,
  `HyperBoost is off and the prior <name> performance is restored.`, because the
  fans follow in the same reconciliation. No reply carries
  `HyperBoostRestoredPerformance`.
- An explicit exit whose saved manual fans have no reviewed native recipe under
  the restored preset is Failed with that reason, where managed writes them:
  manual fans under Custom. After any unconfirmed fan step managed also blocks
  writes and keeps its journal restore-pending for one user-authorized retry.
  Native fences only a step that may have been submitted, and returns the fans
  itself after the resume when low power stopped the step before its first
  setter.
- Entry from a confirmed Custom whose saved intent is not Custom enters;
  managed cannot build a well-formed ownership journal for that pair and
  fails before any write.
- Controller and custody refusals use native's shared replies.
- An exit on an external source neither side can classify is refused
  before any write by both. Managed names its preserved ownership journal;
  native gives its shared unclassified-power refusal.
- A class change between the request's reading and a setter's reading stops
  an entry, because HyperBoost is never the saved destination.
- Without a composed GPU clock lane, an exit whose
  saved intent carries a GPU clock effect writes the Balanced restore and
  says the tuning was not applied, where managed, which has a GPU clock
  writer, restores the saved preset with its tuning.
- An explicit exit that restores GPU clock tuning gives managed's replies. A
  GPU-only setter that fails after the confirmed exit, refused
  outside the driver's ranges, for example, leaves writes admitted; managed
  also sets its HyperBoost journal safety block, which blocks them. The
  replay of `hyperboost-gpu-exit-vectors.json` asserts that difference
  literally, beside the shared status, reply, firmware destination, NVML writes,
  driver offsets, management state and published
  `confirmedState.gpuClockOffsets`. Managed counts its exit as one HyperBoost
  write, where native writes the destination's pair. Failures the vectors do
  not record (an unresponsive or abandoned call, no time left, unsupported
  saved tuning) have native tests of their own.
- Saved tuning managed `IsWellFormed` refuses exits the firmware and replies
  the not-fully-restored text with managed's unsupported-value reason. Managed
  refuses such tuning when it loads the saved configuration, so its exit never
  reaches it.
- Without a composed GPU clock lane an entry refuses a saved GPU clock effect
  at the class with managed's intent text, as it refuses any saved intent native
  cannot restore: every thermal writer of that build treats the tuning as
  incomplete. Managed now admits it whatever its capability
  (`IsSupportedHyperBoostRestoreIntent`, PR #1070) and its exit drops it
  where tuning is not writable. With the lane it is admitted and writes
  HyperBoost alone; its exit restores the tuning, or drops it on a GPU whose
  driver refused clock offsets. Managed's HyperBoost state matchers ignore
  such unwritable tuning (`WithoutUnwritableGpuClockTuning`); native has no
  counterpart, because it refuses while managed's journal is pending and
  writes none of its own. `entries` in `gpu-tuning-restore-vectors.json` pins managed's replies
  and writes, and its entry after an owned tuning, which an exit restored.
- An exit with no saved destination at the class writes the Balanced restore
  and says so, where managed says the saved setting isn't available.
- An outstanding owned fan change refuses the exit and asks for a restart,
  which managed has no counterpart for.
- Native answers `HyperBoost is already active.` or `HyperBoost is already
  off.` while a GPU clock confirmation is pending. Managed's WritesBlocked
  refusal (6943-6952), which counts an unconfirmed write, comes first and
  replies `HyperBoost control is unavailable right now.` Neither writes.
- Native ownership is derived from its thermal history, not held in memory
  or a second file: native owns HyperBoost while the active journal tail ends
  with a HyperBoost row settled Confirmed and no later performance row
  settled Confirmed for another destination, nor a later HyperBoost row
  settled KnownNotSubmitted (`thermal_history::hyperboost_owned`,
  `Storage::owns_hyperboost`). Managed holds `ownsHyperBoost` in memory beside
  its ownership journal. A HyperBoost reading native does not own stays
  external and excluded, as before. A rollover seals rows into a segment, and
  a session whose entry rolled out reads as not owned. So a fan or
  battery change never rolls an owned entry out. Only performance rows can,
  whichever user they are for: those of an exit, a performance mode or another
  entry.
  - While the active journal owns an entry, 64 KiB of it (`EXIT_RESERVE`) is
    for exits alone. The largest exit takes some 7 KB, and one refused before
    its first setter leaves 0.6 KB for a preset. A fan or battery change that
    would use that space, or roll the journal, is refused before its first
    row (`keep_exit_reserve`), and the reply says what to do first: set the
    fans to Automatic and choose a different performance mode. The rule reads
    the journal, so it holds after a restart. It also holds for an entry whose
    HyperBoost something else already turned off, until a performance mode, a
    battery boundary or a Stop ends that entry in the journal.
  - Two changes are not held to it, because each ends something OpenBlade
    owes: turning off a live temporary full charge, which frees more space
    than it takes once it is confirmed, and returning fans OpenBlade holds to
    Automatic. Neither rolls the journal while the charge or the fans are
    held. After a restart no charge counts as live, so turning off one that is
    still on is refused inside the 64 KiB until the entry ends. Turning a live
    charge off by hand can use the 64 KiB up when it is refused between its
    first row and its setter some 45 times; a Custom exit is then refused until
    an unplug ends the charge.
  - An entry finds 256 KiB of the active journal (`HYPERBOOST_ROOM`) or rolls
    first, so that the battery changes of a session fit before the reserve.
    Beside a live temporary full charge the journal cannot roll. The entry
    then needs its own rows, the charge's reserved cancel and the exit's
    64 KiB, and is refused before its first row without them. The reply says
    to unplug, because the cancel an unplug owes always fits and an off by hand
    may not.
  - The rows that settle an ownership firmware already left take no such room.
  - An explicit or battery-boundary exit that still does not fit, as in a
    journal an earlier build filled, rolls as any request does. If it is then
    refused before its first setter, the entry is sealed and no longer owned.
  - A roll is timed as part of the entry's Prepared row, whose pace the
    entry is charged for its later rows. A roll slower than about a second can
    therefore refuse the entry for time before its first setter. Nothing was
    sent, and the next attempt finds the journal already rolled.
- The history's ownership counts only while no reading since the entry has
  shown firmware out of HyperBoost (`Tracker::left_hyperboost`,
  `Runtime::owns_hyperboost`). Managed clears `ownsHyperBoost` at any
  published observation with HyperBoost inactive (18394-18405), and its
  explicit disable that finds HyperBoost already off clears it and retires
  the journal (6965-6994). Natively, every reading the drift tracker observes
  and an explicit exit that replies `HyperBoost is already off.` end the
  ownership for every lifecycle exit: the battery boundary, Stop, suspend and
  display-off.
  A HyperBoost that appears afterwards was entered outside OpenBlade and is
  neither exited nor adopted. The journal is settled with the HyperBoost row
  Prepared and KnownNotSubmitted at the next admitted write: the explicit
  exit's own capture, the next battery boundary, or the Stop, suspend or
  display-off cleanup. A read holds no write admission, so until then only the process
  knows. The boundary's read-only adoption below stays for an entry no
  earlier reading contradicted.
- A restarted Service starts with nothing observed, so its first reading
  decides: HyperBoost keeps the journal's ownership, and anything else ends
  it. Native cannot tell a HyperBoost entered outside OpenBlade while the
  Service was down from the one it entered. Where the earlier process had
  seen HyperBoost off and could not settle the journal before it stopped, a
  HyperBoost active at the restart's first reading reads as owned and is
  exited at a later boundary, by a Service that may write: one that follows a
  clean end (below). The journal stays unsettled only where no
  write was admitted: an unsettled row, an owned fan change the Stop's
  handback could not close, no cleanup admission (a competing controller,
  unknown Windows power, a lease that never activated), a journal segment
  with no room, or an entry another user made. The adapter's power class is
  not among them: the settlement sends no setter and needs none.
- The battery boundary (managed `ApplyFullTransitionAsync` setting
  `pendingOwnedHyperBoostPowerBoundaryExit` on Battery, then
  `ExitOwnedHyperBoostForPowerSourceTransitionAsync`) runs in
  `reconcile_locked` before the performance and fan steps, whenever an
  unscoped reconciliation's classes hold Battery: a lifecycle power change, a
  resume, a report or a save. It is H2's exit step, with all of its admission,
  under the step id `hyperboost`. The transition goes on only once the exit
  settled; a refused, unfinished or possibly submitted exit stops it. A
  refused exit keeps ownership and is tried again at the next boundary, not
  within the attempt; a possible submission fences the store without replay.
  A convergence attempt never runs it.
- Firmware already out of HyperBoost at the boundary is not written to. As
  managed's `RestoreFirmwareExitedHyperBoostForPowerSourceTransitionAsync`
  marks the reading intentional, native makes the exit's fresh reading
  OpenBlade's own for performance and fans (`Tracker::own_reading`), so the
  transition after it applies the battery intent rather than pausing on
  drift. Native then settles ownership in its journal with a HyperBoost row
  Prepared and KnownNotSubmitted under a fresh write capture; managed retires
  its ownership journal. An outstanding owned fan change, a refused capture or
  a fenced store leaves the journal for the next admitted exit to settle. The
  reading has ended the ownership either way, so the transition goes on and
  its own steps name whatever refuses them, such as the outstanding fan
  change.
- The boundary needs the console user's admitted write capture, as every
  native reconciliation does. An unplug at the lock screen exits at the first
  admitted attempt after the unlock; managed exits at once.
- At the coordinated Stop or shutdown and at a confirmed suspend, native
  exits owned HyperBoost under the Service's cleanup admission
  (`hyperboost_cleanup.rs`), which the keyboard release and the fan handback
  hold. Neither boundary admits an ordinary write: SCM STOP and SHUTDOWN
  revoke the loaded origin before the drain (`scm_host::installed_notice`),
  and the low-power gate fences the ordinary epoch. Managed exits there
  through `RestoreOwnedHyperBoostForLifecycleCoreAsync`
  (`PrepareForShutdownAsync`, 13313-13390, and `PrepareForLowPowerCoreAsync`).
  Native differs from it in these ways:
  - The exit writes only managed's unowned exit, the Balanced restore pair,
    and settles on its own read of Balanced with Automatic fans. Managed
    restores the saved intent (`restoreUserIntent: true`). No native cleanup
    resolves or applies saved intent (the fan handback applies no saved
    destination either), and a shutdown or low-power cleanup reaches the
    firmware handoff directly (AGENTS.md, Direct transitions). The saved
    intent is unchanged. After a suspend the session that entered owes its
    reconciliation, which the tick after the resume runs from the Balanced
    the exit left as OpenBlade's own; after a Stop the next start's
    activation applies it. With the session locked that waits for the
    unlock, as every reconciliation does.
  - The order is the keyboard release, at Stop the fan handback, then
    HyperBoost. At a suspend the keyboard lighting Off runs before all of
    them (slice L4f, with `service-lighting-restore-v1`), as managed's does,
    in what the window holds beyond the keyboard's share
    ([Lifecycle lighting](windows-native-lighting.md#lifecycle-lighting-slice-l4f)).
    Managed exits HyperBoost first, on its caller's budget, and
    gives the keyboard and the fans a separate reserve. Native has one
    deadline, the drain's or the 1.5 s suspend window, so the exit takes
    what the others left. An exit ahead of them could spend their time, and
    one stopped after a setter leaves an unsettled row, at which the release
    and the handback both refuse. The handback also closes an owned fan
    change first, behind which the history admits no performance row.
  - Every row and exchange is authorized afresh under the cleanup admission
    of its scope: origin and package trust, the lifecycle fence, a known
    Windows power kind, competing-controller absence and the exact original
    custody. Managed's ownership journal is read before the request and
    before each setter. An outstanding owned fan change, an unsettled journal
    row and the GPU fence refuse it. So does an unconfirmed one-shot
    laptop-control write, before any read, as managed's is Blocked
    (ServiceControlRuntime.cs 6932): Stop then reports the exit as not made,
    and the next boundary after the record is read back exits. An ownership
    a reading already ended is decided before that record and the guardian's
    recovery, as managed's is (13257-13290): the Stop succeeds, and the
    journal is settled where the cleanup admission allows its rows. Each setter is
    admitted on a classified class that agrees with Windows
    (`admits_restore_class`), behind its own durable row, and settles on its
    exact acknowledgement and the independent readback. The admission names no
    console user, as the other cleanups do not.
  - The recipe is paced to the deadline before its first row
    (`Pace::covers_before_rows`): one that cannot fit writes nothing.
    An exit at a suspend or a Stop must fit with 105 ms to spare
    (`EXIT_MARGIN`), before its first row and again before its first setter.
    That is a chosen allowance: 80 ms for one slower exchange and 25 ms for
    one slower journal row. The pace only knows what it has measured, and a
    journal that slows later would end the exit between its rows. That is
    worse than a refusal: the unsettled row leaves later processes
    recovery-only, while after a refusal HyperBoost is still owned and its
    off works after the resume or in the next process. An exit that slows by
    more still ends unsettled. The keyboard is released first, and at a Stop
    the fans are handed back first, so the margin takes nothing from them.
    The exits at a display-off and of a cooling pad that left have seconds
    and keep no margin.
  - The rows must fit the active journal segment as it is. A cleanup never
    rolls the journal over, which only the ordinary admission may do. The
    64 KiB that other changes leave an owned entry (`EXIT_RESERVE`) are there
    for it.
  - The rows are journaled for the session that entered, which the owning
    entry row names, through the store of the latest capture. A process that
    captured no store reads no ownership: it exits nothing and its Stop
    succeeds. An entry another user than the latest capture's made is
    refused, since that store cannot write its rows, and so is the exit of a
    process whose mailbox lease never activated, as for the other cleanups.
  - Firmware already out of HyperBoost is settled read-only, as at the
    battery boundary, on the exit's own reading and before any power check:
    the settlement sends no setter, so an adapter 07/8C cannot classify, or
    a battery reading under Windows AC, does not refuse it. The explicit
    exit still refuses the latter before it reads the mode
    (`battery_reading_contradicts_windows`). The reading stays an external
    change: managed only retires its journal there, and no transition
    follows.
  - A setter that may have been submitted leaves its row unsettled, which
    fences every write. Nothing is replayed, by this exit, a later suspend or
    the next process.
  - A suspend or Stop that reaches a suspend, display-off or left-pad exit once
    its first setter's intent is being written waits for it, as managed's running
    exit keeps its admission across the low-power gate
    (`ownedLifecycleRestore`, ServiceControlRuntime.cs 6458 and 6967-6971).
    One that arrives earlier ends the exit with nothing submitted, and the
    boundary makes its own. The exception is a Stop while the low-power gate
    is set, such as one inside a suspend's own exit. The Stop's cleanup scope
    is not admitted then, so HyperBoost stays on, the ownership stays in the
    journal and the Stop reports it.
    - The same job goes on (`CleanupScope::InFlight`), because only it knows
      which setters it has not sent. It sends each setter once, right after
      that setter's own intent row, and then reads back. A second job would
      have to adopt an unsettled row. No job can start under this scope.
    - Every step still needs the rest of the admission: package, process and
      SCM trust, competing-controller absence, a known Windows power kind and
      the original custody. After Stop revokes the origin, the owned-Stop form
      of the same trust answers (`through_stop`). Lost trust answers neither.
    - It ends by the first of three bounds: its own deadline, the 1.5 s suspend
      window from the notice (`Lifecycle::in_flight_fence`), and at Stop its
      share of the drain (`drain_plan::EXIT_IN_FLIGHT`, 1.4 s). Stop waits
      before the keyboard's release, in the fans' share: an exit runs only
      with no owned fan change, so that Stop has no handback to make.
    - A suspend preparation that waited has what is left of its window for the
      keyboard.
  - An exit that something else ends after its first setter leaves its row
    unsettled: a competing controller, an unclassified or unknown power
    source, lost origin trust or custody, a resume or second suspend, or a
    bound above. One setter leaves the zones apart, one in Balanced and one in
    HyperBoost; two leave both in Balanced, unconfirmed. Until the handback,
    in this process and after a restart, every thermal write is refused, an
    explicit HyperBoost off included, and the keyboard's Driver mode is not
    released at a suspend or Stop. The Stop fails with "Fan submission remains
    unresolved at Stop.", or after lost origin trust with "Unexpected origin
    loss cannot authorize owned fan cleanup."
  - An explicit exit and the battery boundary's exit run under the console
    user's ordinary admission, on another path, which pins the lifecycle
    epoch. A suspend, a resume, a Stop, a lock, another console user or a
    changed Windows power source between their setters still ends them, with
    the same consequences. A power-status or session notice that changes none
    of these no longer does (see
    [A notice inside a recipe](windows-rust-native-fans.md#a-notice-inside-a-recipe)).
  - A Stop fails, as an unconfirmed fan handback does, when the HyperBoost
    it owns was still on at its reading, or could not be read, and it did
    not exit it: a refusal, an exit the drain had no time for, or an
    unsettled submission. The ownership stays in the journal. A Stop that
    finds firmware out, an ended ownership or nothing owned succeeds,
    whether or not the journal could record that end.
  - The suspend exit is composed with the keyboard owner
    (`service-keyboard-driver-mode-v1`), which carries the suspend
    preparation. Without it only Stop and the battery boundary exit.
- At a console display-off native ends owned HyperBoost too
  (`hyperboost_display_off.rs`), as managed's
  `PrepareOwnedHyperBoostForDisplayOffAsync` does
  (`ServiceLifecycleRefreshLoop.cs` 139). A Modern Standby display-off sends
  no `PBT_APMSUSPEND`, so without it HyperBoost would run on through one. The
  origin tick reads the display (`observe_console_display`): the reading is
  level state the SCM callback keeps, it signals no gate, and only its change
  to off exits. The exit is the cleanup exit above, with its rows,
  acknowledgements, readback, pacing and refusals, and these rules of its
  own:
  - Its scope is `CleanupScope::DisplayOff`. A display-off often finds the
    session locked, and managed's exit reads no console session, so the
    ordinary capture would refuse where managed exits. The scope keeps every
    check of the cleanup admission (live origin and package trust, a known
    Windows power kind, competing-controller absence, the original custody).
    It is admitted only while the low-power gate stays clear at the generation
    the exit was captured at (`Lifecycle::clear_gate_fence`), up to its first
    setter (`CleanupScope::InFlight` above). It is not a gate
    signal and not a `WriteScope`, and the cleanup lane refuses every permit
    under it but this exit's fixed restore, so no keyboard, fan or lighting
    write can take it.
  - A lock or unlock notice that lands inside the exit moves the lifecycle
    epoch and leaves the exit admitted; an idle display-off and its lock
    arrive together, and fencing on the epoch would stop a recipe between its
    two setters. A suspend or Stop inside it is handled as described above.
  - The user's return (PBT_APMRESUMESUSPEND) more than two seconds after its
    resume opens a new gate generation and ends this exit, in flight or not,
    although a request in flight passes it. An exit captured at generation 0,
    before the gate has counted a suspend or resume, passes a first resume
    whose suspend this process never saw, as managed's exit does, which pins
    no generation. Both hold for the exit of a pad that left.
  - The exit runs before the display-off lighting suppression, which has a
    deadline of its own and follows whatever the exit returned. While the gate
    is set neither runs; the suspend's own preparation exits then.
  - The tick consumes the display change as it reads it, so a refused or
    uncertain exit is not retried, as managed's is not ("will not retry it
    during this lifecycle boundary"). A refused one leaves HyperBoost on and
    owned for the next display-off, battery boundary, suspend or Stop. A
    possible submission fences the store without replay.
  - Only HyperBoost this process entered is exited: the entry row's `owner`
    must be this process's own run. An earlier process that could hand its
    ownership on had retired its run, so HyperBoost still on under its
    entry was left by a refused Stop exit or entered outside OpenBlade while
    the Service was down, and nothing durable tells those apart. Managed's
    `ownsHyperBoost` is false after an ordinary start too. The battery, suspend
    and Stop exits keep the journal's ownership, as before.
  - The destination is always Balanced, and one owed reconciliation then
    applies the saved intent (`Runtime::lifecycle_owes`). Managed first writes
    the mode HyperBoost was entered from (`ownedHyperBoostBaseMode ??
    Balanced`, ServiceControlRuntime.cs 7101), so the two agree only for a
    session entered from Balanced. Native also enters from Silent, Performance
    and Custom. The Balanced step is needed: applying saved intent
    takes the unlocked console user's own admission, which a cleanup
    admission does not prove. With the session unlocked the reconciliation
    runs in the same origin tick. With it locked it runs once, at the first
    tick after the unlock, where managed applies the saved settings at once;
    until then the laptop stays in Balanced with Automatic fans.
  - It is composed where the display is read, `service-lighting-policy-v1`
    beside the lifecycle triggers. A composition without the lighting policy
    has no display-off exit.
- <a id="exit-after-the-pad-left"></a>When the cooling pad leaves a session that
  entered with it, native ends owned HyperBoost with the same cleanup exit
  (`hyperboost_pad.rs`, `service-cooling-pad-v1`), as managed's `ObserveAsync`
  does (`coolingPadExitAttemptGeneration`, ServiceControlRuntime.cs 11480).
  Its scope is `CleanupScope::PadLeft`. The admission, the fence, the
  ownership rule and the owed reconciliation are the display-off's above. It
  differs in these points:
  - It ends only the entry that took the pad's path. That entry's request is
    kept in memory and compared with the owning row's after active work ended,
    so neither an explicit exit nor an entry whose caller went away passes it
    on.
  - The pad's own loop reports the absence, and the exit observes the pad once
    more as its last check before its first row (`ExitPermit::resolve`). Only a
    confirmed absence admits it: a pad that is back needs no exit, and a scan
    that failed is no disconnect. The scan is not made again before a setter,
    since an exit in flight finishes. The job's cancellation ends it, so it
    takes no time from a Stop.
  - A refused exit, or one its window has no time for, sent nothing and is
    tried again after 2 s. While a request of the exit gets no reply, the waits
    grow to 15 s, as for
    [the fan curve](windows-rust-native-fans.md#entry-steps-and-hand-back).
    Managed makes one attempt for each session, but only once its own
    observation admits it. After any other end, a possible
    submission included, there is no other attempt.
  - One refusal can last: while another user's store is the latest capture, it
    cannot write the entering session's rows. The exit is then asked again every
    2 s until that user leaves, each time stopping the reader, and the history
    gets no line. Managed's exit names no user and is made.
  - A display-off whose exit ended unconfirmed and a pad that left in the same
    tick each record that HyperBoost was not confirmed off. Only the first sent
    anything.
  - The Balanced step comes first for the display-off's reason: the exit names
    no console user, so it can resolve no saved intent. The reconciliation
    follows in the same origin tick, or at the unlock. The exit's result is
    read and published at once either way, unless a suspend overtook the exit:
    then the resume reads the device.
  - Low power starts no such exit. The suspend's own preparation makes it.
  - An unplug that reaches the laptop and the pad together exits once: the
    exit that runs second finds nothing owned.
- After a native Stop, managed adopts no native ownership. The handback record
  names a HyperBoost that is still on (`ownedHyperBoost`), which managed only
  reports. Managed's own shutdown exits
  its HyperBoost before handing back, its crash recovery exits at its next
  start rather than adopting a session, and the handback already declines
  inherited fan ownership. A native session left active, by a refused Stop
  exit or a crash, is HyperBoost active without a managed ownership journal, which
  managed treats as an external change; a native restart after a refused Stop
  reads its ownership again from the journal and may end it later (below).
- Native has no unexpected-exit recovery for HyperBoost. Managed's next start
  exits a session it still owns (`ReconcileUnexpectedExitAsync`), after a
  crash and also after a Stop whose cleanup was refused, since both keep its
  run marker. A native start exits nothing after either:
  - After a crash the owner chain's last record is not Retired
    (`native_owner_record`), so no later native generation may activate its
    mutation lane (`durable_owner::activate_bound`), and any later process of
    the same generation reads through a recovery-only lease, which writes no
    journal row and no setter at any boundary. Exiting there would mean
    adopting an unretired chain or letting a recovery-only lease write, which
    is a wider change of custody than this exit. HyperBoost therefore stays on
    after a crash, an unplug included, until Setup hands the generation back to
    managed or the user turns it off elsewhere.
  - A Stop that refused the exit still retires its owner run. Over a settled
    journal that is a clean end, so the next process, of the same generation
    or a later one, may write
    ([restart continuity](windows-native-package-epochs.md#restart-continuity)).
    Its journal reads the same as when HyperBoost was turned off and entered
    outside OpenBlade while the Service was down. Ending it at the first
    reading could end that one, so the start exits nothing. The next battery
    boundary or explicit exit does, and so does a suspend or Stop once this
    process has activated its write lease. A display-off does not.
  - A Stop whose exit left an unsettled row is not a clean end. The next
    process reads through a recovery-only lease, as after a crash: it writes
    nothing at any boundary and refuses an explicit exit, and HyperBoost
    stays on.
- Without the lifecycle triggers, the native composition has no HyperBoost
  probes, so every request replies `HyperBoost control is unavailable right
  now.` before any read or write, and nothing natively enters HyperBoost
  that no boundary would leave.

##### Status members and the recovery request

The managed contract carries the three HyperBoost status members and
`recoverHyperBoostRestore` at protocol 95, so native fills and serves them
with no protocol change. The metadata observer reads the members with each
status, on its own thread and for every caller
(`status_source::observe_hyperboost`):

| Member | Managed | Native |
|---|---|---|
| `padlessHyperBoostEligibility` | A pad observation with each verified device observation whose capabilities name a HyperBoost access (`ResolvePadlessHyperBoostEligibility`, 22990-23013) | The pad probe the entry gates read (`Probes::eligibility`): CoolingPadAbsent, CoolingPadPresent, or Unknown for a failed or incomplete scan |
| `hyperBoostRestorePending` | Its ownership journal is RestorePending: an exit whose saved performance and fan intent was not confirmed restored (10116, 10143) | Managed's journal names that state (`hyperboost_journal::restore_pending`) |
| `hyperBoostBlockingControllers` | The controller observation's HyperBoost blockers that the status also lists as potential controllers (16139-16145) | The same observation's `hyperboost_blockers`, filtered and spelled the same way (`HyperBoostStatus::blocking`) |

Native differs from managed here in these ways:

- The pad and the journal are read only on the host matched as RZ09-0581,
  and only where the composition has the HyperBoost probes, which the
  lifecycle triggers compose. Managed keys the pad on a capability record;
  the native status carries none, so the matched host stands in for it and
  the member is published before any device is opened. Every other host, a
  composition without probes and a status published before any observation
  report Unknown and no pending restore.
- Native has no pending restore of its own. A native exit is one journaled
  performance step: refused before a setter, it leaves HyperBoost on and
  owned; possibly submitted, it leaves an unsettled row that fences the
  store, which the handback gives managed as a pending confirmation rather
  than a restore. The member therefore reports managed's journal only.
- The journal's state is read without managed's `IsWellFormed` verdict. A
  RestorePending document managed would call invalid, and so report as not
  pending, reads as pending natively. Both refuse every HyperBoost write.
  An absent journal, every other state and a document that names no state
  report none, as managed does for an invalid journal (10505-10518).
- A journal that cannot be read establishes neither answer, so the status
  keeps the one it last published (`HyperBoostStatus::resolved`), as managed
  preserves its presentation when its durable state cannot be read
  (10133-10152). One failed read neither hides a pending restore nor invents
  one. With no earlier answer the restore reads as pending, as managed's
  recovery treats a journal it cannot inspect (4057-4069) and as every
  native HyperBoost request treats it. A status that observed nothing keeps
  the last answer too and establishes none of its own, so an unreadable
  journal after a first observation that yielded nothing is still pending.
- The pad scan and the journal read run on the observer's thread after its
  other checks of the cancellation, so neither starts once it is set, and
  the pad scan takes the flag itself. A refresh past its budget and a drain
  both end the scan.
- A request's gates hand the scan their job's cancellation the same way
  (`Permit::resolve`, `Permit::admits_setter`, `Probes::pad`), which a
  dropped request and the Stop's `Worker::stop` set. A cancelled scan is a
  failed one: the entry refuses, with no row at the request or with its
  Prepared row retired before a setter, and the job thread is free for the
  keyboard release, the fan handback and the exit. The scan checks the flag
  between its enumeration calls (`discovery::scan_hid`), so one call that
  never returns still holds its thread. On the job thread that is the
  mutation worker's limit: the fan handback waits for the job, and the Stop
  ends at its bound with that step and the ones after it not run.
- The status observer scans processes only, so it lists no blocking service
  and always carries the detection warning, which the tray treats as a
  block. Each write still takes its own controller admission. A status
  published before any observation carries managed's null, which leaves
  consumers the name policy (`RazerThermalControllerPolicy`). The managed
  codec refuses blockers that are not a sorted, distinct subset of the
  status's potential controllers, which `blocking` keeps.

`recoverHyperBoostRestore` ports the admission of managed
`RecoverHyperBoostRestoreAsync` (4040-4555) and none of its writes. Managed's
retry re-applies the performance and fan intent its journal saved, against
the recovery baseline that journal recorded, and then retires the journal.
Native never writes that journal (the journal decision above) and has no
restore of its own to retry, so the request reads managed's journal once,
under the operation gate, and answers. It sends no setter, appends no native
row and publishes no status:

| Managed | Journal | Native reply |
|---|---|---|
| 6943-6952 | No probes composed | Blocked, `HyperBoost control is unavailable right now.` |
| native only | The caller is not the active interactive user | Blocked, `The active interactive Windows user is required.` The request reads no journal; the status the dispatcher takes before every mutation has read it, and scanned the pad, for any caller |
| 4082-4091 | Absent | Stored, `There is no saved HyperBoost restore to retry.` |
| 4093-4104 | EnablePending, OwnedConfirmed or Relinquished | Blocked, `The HyperBoost ownership journal is not awaiting a user-authorized restore retry.` |
| 4053-4080, 4108-4555 | RestorePending, unreadable, or a document that names no state | Blocked, the journal-pending reply above |

Native differs from managed here in these ways:

- Managed retries a RestorePending journal once; native refuses it and names
  the previous service, which owns that recovery.
- Managed replies Failed when the journal cannot be inspected and Blocked
  with its own text for an invalid journal; native gives the journal-pending
  reply for both.
- The state is the one the document names (`hyperboost_journal::state`).
  Managed also answers that the journal is not awaiting a retry for a
  RestorePending journal without a restore intent, and its invalid-journal
  text for a document of any state that `IsWellFormed` rejects. Native
  tells neither apart: the first gets the journal-pending reply, the second
  the reply of the state it names. Every one of these is a refusal that
  writes nothing.
- An unsettled native row does not change the answer, and the answer does
  not change the row: the fence stays until the handback, in this process and
  after a restart.

A native retry of an uncertain exit would need a journal row that settles an
earlier owner's unsettled row from a later read. The row format admits none
(a row of another request cannot follow an unsettled one), and adding one
changes the format the package readers and the managed handback read. That
is a separate decision; this stage adds no such row.

Packaging stays refused (`service-hyperboost-v1` by name, in
`native_package.rs` and `WindowsNativePackage.cs`). The status members and
the recovery request above report an owned session and a pending restore.
A package is still blocked by the following:

- The Stop and suspend exits have not been timed on a laptop, so a package
  could leave HyperBoost running through a suspend or a Stop its window could
  not cover.
- The status carries a writable HyperBoost only where the composition has
  the probes: `service-hyperboost-v1` beside the lifecycle triggers (the
  [capability record](windows-rust-development-service.md#capability-record)).
  With a pad connected, a build without `service-cooling-pad-v1` still
  refuses the entry the record admits.
- `validatePadlessHyperBoostLifecycle`, managed's developer validation
  request, is not served.
- A result carries no `HyperBoostRestoredPerformance`.
- A display-off exit needs the lighting policy beside the probes, and there is
  no exit at a start after a crash (above).

`ServiceControlRuntimeTests.NativeHyperBoostOwnedVectors` records managed's
reply and writes for entry and exit from each confirmed state the getter
decodes, on PluggedIn, UsbC and Battery, with the pad absent, plus a present
and an unobservable pad, and on an external source the adapter table cannot
classify
(`tools/openblade-windows-host/tests/data/hyperboost-owned-vectors.json`).
`hyperboost_owned::managed_owned_hyperboost_vectors_replay_through_the_dispatcher`
replays every row and asserts each deviation above literally. Both package
readers refuse the feature and its marker by name ("Owned HyperBoost is not
admitted for packaging."). The feature is source-reviewed only: it has not
been run on a laptop.

### Custom

Custom (5) follows managed `SetCustomPerformanceAsync`
(`ProductionBatteryPort.cs:954-1003`): the selector-4 pair
`performance-custom-channel-1/2`, then the 0D/07 CPU `[1, 1, level]` and GPU
`[1, 2, level]` setters (`custom-performance-cpu-*` and
`custom-performance-gpu-*` in the same fixture), then the final 0D/82 pair read
and the 0D/87 CPU and GPU reads. A protocol test compares all nine level
payloads and both channels with the fixture. Only Custom with Automatic fans
and the requested levels confirms it. Any other final read leaves the row
pending without replay, where managed reports an indeterminate result; the
requested levels never become a confirmation. Custom is an ordinary command, so
battery refuses it, and it leaves HyperBoost directly with the first reading's
class pinned, as the Performance and Silent exits do. Each setter has its own
intent and acknowledgement row, so the row runs progress 0, 1-4, 7-10, then 5.
Prepared reserves that whole chain, the two-digit steps included. Under saved
manual fans on external power Custom defers, and the fan return to Automatic
writes the same four setters (see [Apply on fan handback](#apply-on-fan-handback)).

The admitted range is the RZ09-0581 capability
(`tests/data/profile-capabilities-rz09-0581.json`): CPU and GPU Low, Medium or
High except High/High, and no maximum fans
(`thermal_mutation::Destination::custom`). Request validation follows managed
`CustomPerformanceSettings.IsWellFormed`: CPU and GPU 0 to 3 as canonical
integers, an optional `maximumFans` flag, and optional legacy
`gpuClockOffsets`, which exclude `gpuClockTuning`. A well-formed request
outside the range is stored and replies Blocked with the no-eligible-destination
cause; managed replies with its capability message instead. On unclassified
external power it is rejected before storage, as managed
`ValidateUnclassifiedPerformanceOverride` does. Non-null `gpuClockOffsets`
blocks with the GPU cause unless `service-gpu-clock-tuning-v1` composes the
writer, which applies them as managed's legacy enabled tuning
([GPU clock tuning](#gpu-clock-tuning-service-gpu-clock-tuning-v1)).

Saved and profile Custom use their stored levels. An application profile's
`customPerformance` replaces the power profile's, whichever of the two selected
Custom (managed `ApplicationProfileResolution`). A profile Custom without levels
selects Medium CPU and High GPU, managed's `CustomPerformanceSettings.Default`,
which managed's profile saves store in their place. Managed would try the
confirmed state's levels first; its normalized profiles never reach that, and
native does not consult it. A stored or requested override Custom always
carries its levels: the document reader and the request codec refuse one
without them.

`select` in the installed thermal runtime resolves the saved destination for a
fresh class without storing anything, which lets the
[request-driven reconciliation](#request-driven-reconciliation) of saved
profile intent reuse it.

Performance rows journal the destination's wire value, 0 to 5. The Rust
grammar and the managed `WindowsNativeThermalHistory` and `WindowsNativeHandback`
readers follow each destination's chain (`Progress::chain`): a preset is 0,
1-4, 5 and Custom 0, 1-4, 7-10, 5, and Prepared may retire as 6. A Custom
request carries its canonical `customPerformance`, which the intent digest
covers; a policy-selected row carries no request and no levels. A pending Custom
row hands back as Custom at progress 1-4 or 7-10. Both readers consume the
`presetRows` and `customRows` vectors in
`tools/openblade-windows-host/tests/data/thermal-history-v1.json`. Earlier
readers reject a Custom, Silent or battery row as invalid history, which fences
retirement, upgrade and mailbox custody fail-closed, as the earlier fan-history
extensions do. The row contract string is unchanged.

Status projects a persistent or temporary override as the desired destination
on battery and for Silent. Status metadata reports every external class as the
coarse class 3, where a battery preset is not eligible, so a Battery Saver or
Battery Balanced override on an adapter keeps the default desired slot in
status, while the saved override and the confirmed firmware selector are
reported. A clear keeps the default desired slot, as before. A Custom
destination also projects its requested levels as `desiredState.customPerformance`;
confirmed levels come only from a firmware read.

Status does not project the real class (0, 2 or 3). Its base carries only the
Windows power kind (`service_status.rs` `StatusSnapshot` construction,
`active_power_source`), and the 07/8C class is read only inside a mutation.
Caching that reading would go stale when one adapter replaces another without a
Windows power generation change, so status keeps the coarse encoding.

### Unclassified external power

Native ports managed's ordinary thermal control on unclassified external power
(`f6502f85`) for the setters it implements: Silent, Balanced and Performance,
and Fixed, Maximum and Automatic fans. Power is unclassified when Windows reports
AC online and the 07/8C query completed without a class: either a correlated
FAILED (3) or NOT_SUPPORTED (5) rejection with intact single-report geometry
(`RazerReport::is_completed_rejection`, after managed
`OrdinaryThermalPowerAdmission`), or a successful reply with the same
single-report geometry (`has_single_report_geometry`, managed
`WindowsRazerHidSession`) whose actual level is unmapped or whose recommended
level is unmapped or zero. Any other status, correlation, checksum, length or
geometry failure, and any receive failure, is no reading. The class is source
3; it is never promoted to full or limited power, and battery policy and
temporary full charge keep their classified-only admission.

The commands and the fresh 07/8C read before each setter are the same as on the
classified classes. An unclassified reading needs fresh Windows AC presence. A
performance setter needs it on every external class (`allowBattery: false`), and
so does a fan return to Automatic that carries a saved destination, which
managed applies through `SetPerformanceAsync` or `SetCustomPerformanceAsync`. Other fan setters on a classified class
need Windows AC that agrees with the reading, or Windows battery, where managed
admits them unchecked. Each setter's query is bracketed by Windows samples,
as managed brackets it (`AdmitOrdinaryThermalCommandAsync`): the sample before
the query must admit the command, so Windows battery refuses an ordinary
command and an unknown kind refuses every command before the query is sent,
and the sample after the reply must equal it. A kind that changes and returns
while the query is in flight is seen by neither. The presence a reading
was admitted with must hold at every later checkpoint until that performance
setter's SET is sent, or for a fan operation until its end (managed
`OrdinarySourceUnchanged`), so losing it stops before the command is sent. A
class change between setters, either way
between full, limited and unclassified, continues while the new class selects
the same destination. A persistent explicit override does, and so does a
temporary saved unclassified within one Windows power generation. A temporary
saved on full or limited power does not, because the other class retires it,
and a profile destination does not, because unclassified power selects no
profile. Three transitions stay in their first reading's class: a direct
HyperBoost exit to Performance (after managed
`requireExternalPowerOnDirectHyperBoostExit`), a fan transition that writes
the Performance state pair without carrying a saved preset, owned Stop included
(after managed acPreset with `EnsureThermalWritePowerAsync`), and every fan
recipe under a battery selector. A target-only change under any other selector
has no such pin. Battery stops the pair without replay.
Without presence, an unclassified reading, like a confirmed HyperBoost state on
unclassified power (managed `CanAdmitUnclassifiedExternalControl`), is Blocked
before any intent is stored: `Hardware application was not confirmed. The external power
adapter could not be classified; overrides and control writes are blocked.`

No power profile or application profile applies there (managed
`CreateObservedFallbackProfile`). Explicit Silent, Balanced and Performance
overrides apply; a Battery Saver or Battery Balanced request, or one with GPU
clock tuning, is rejected before it is stored, Failed,
`The requested intent was rejected: This request needs classified power or
includes native overclocking; ordinary external presence does not admit it.`
A performance or fan clear replies Stored, `Override cleared. Power-profile
application waits for adapter classification.` A fan clear first hands an
OpenBlade-owned manual fan change back to Automatic under the observed
selector, without a saved preset (managed `RestoreOwnedAutomaticFansCoreAsync`;
[under a battery selector](windows-rust-native-fans.md#manual-fans-under-a-battery-selector)
it reads both channels again before each setter);
if that handback is not confirmed, the reply is Blocked, `Fan control could
not be handed back to firmware. <cause>`. Owned Stop cleanup needs the same
presence and hands back on any external class, whichever class the owner's
row recorded: the commands are the same, and the rows keep the recorded
source. Status reports `activePowerSource` 3 and, while an explicit override
exists, that override as the desired destination.

A temporary override saved while a class is held for the current Windows power
generation belongs to that class, not to the reading that classified nothing,
as managed's automation source stays there (`State::automation_class`, with
`service-power-observation-v1`). It is kept when that class is read again in
the same generation and expires at the other external class
(`status-observation-vectors.json`, `overrides`). For one saved while no class
is held, a classified reading in the same generation keeps it and makes that
class its source, as managed `PreserveOverridesForExternalClassification` does;
a later different class expires it.

Every temporary override records the Windows power generation it was saved in
and expires at the first reading or agreeing status of a later one, whichever
class that finds (`automation::temporary_after`). Managed expires it as it
handles the power change. Native may take no reading then, because the console
is locked or a competing controller runs, so the generation carries the
boundary to the next reading. The generation advances only when a fresh
sample changes the Windows ACLineStatus kind (managed `windowsPowerGeneration`).
Native samples the kind at every SCM power notice and whenever a request
resolves or checks its destination, so an unplug and replug between requests
expires the temporary, while a lock, an unlock, a suspend and resume or a
notice that keeps the kind do not. A failed sample, an unknown ACLineStatus
included, is not a boundary, and a change is seen only while a sample still
shows it: a replug that completes before the notice's sample is missed. The
status base reports 1 for battery and 3 for any other power, Unknown included.
It is the Windows power the metadata last observed: every 2 s, and once per
lifecycle epoch at the origin tick (see
[Power change after conflicting adapter classes](#power-change-after-conflicting-adapter-classes)),
so it may be older than a read served before that tick. Status reads saved intent at that class only
where fresh Windows power agrees with it, and otherwise at an unknown class
(managed `CaptureControlPowerSource`: a failed read is not a power boundary).
An agreeing status ends the temporaries of the other Windows kind and of an
earlier generation. It never ends one for the external class it shows, since
status reads no adapter.

Fan rows can journal source 3. The Rust `FanRecord` and the managed
`WindowsNativeFanHistory` reader both admit it and both consume
`tools/openblade-windows-host/tests/data/fan-history-v3-unclassified-source.json`.
Readers before this change reject such a row as invalid history, which fences
retirement, upgrade and mailbox custody fail-closed. Performance rows carry no
power source, so their grammar is unchanged.

Native differs from managed here in these ways:

- Where no class pin applies, managed completes a pair whose class changes
  between setters whatever the new class's destination; native also requires
  that destination to be the same, so a profile request stops when the new
  class selects another one.
- Native pins a HyperBoost exit to the reading its destination was resolved
  on; managed pins it to the first command's own reading, taken just after.
- Native checks a pinned fan transition's class at the first setter too.
  Managed skips the pin on its first command, so a class change there gives
  managed one write and an Indeterminate result; native writes nothing, and an
  owned Stop leaves its 31 row pending until a reading finds both fans
  Automatic ([interrupted fan changes](windows-rust-native-fans.md#interrupted-fan-changes)).
- A fan operation requires the presence a reading was admitted with at every
  later checkpoint of the operation; managed requires it only until that
  command's own SET. A Performance entry admitted on Windows AC whose later
  commands see Windows battery completes its four writes in managed and stops
  in native. A performance setter holds it only until its SET is sent, as
  managed does.
- Managed admits a fan command with no reading check while Windows reports
  battery; native still reads 07/8C before each setter. A recipe planned on
  battery needs a battery reading each time, one planned on external power
  stops on it, and both stop on an unclassified reading,
  which needs Windows AC. Managed's Balanced handback there writes both
  setters without an adapter query. Native also stops such a fan command when
  the Windows kind after its reply differs from the one before its query,
  which managed does not check there.
- A fan return to Automatic that carries a saved battery preset needs, in
  native, either fresh Windows AC presence with an external reading or Windows
  battery with a battery reading. Managed applies the carried preset through
  `SetPerformanceAsync`, which admits a battery preset's selectors on Windows
  battery unchecked (`allowBattery: IsBatterySelectorCommand`).
- An explicit battery preset over a fan change OpenBlade owns goes through
  that owner's return to Automatic, which writes the preset's pair as managed
  does at once. The journal holds a fan row under the request instead of a
  performance row, and the return makes its own adapter reading. The saved
  fans stay as they are. A reconciliation on battery leaves the preset for the
  return whatever the fans are, as managed does
  ([Fans on battery](windows-rust-native-fans.md#fans-on-battery)).
- A battery preset's setter on Windows battery: managed admits it without an
  adapter query; native queries 07/8C and needs a battery reading, with
  Windows battery before the query and after the reply.
- On a Balanced HyperBoost exit native re-reads 07/8C before each setter and
  stops on a battery reading; managed reads power once for that exit.
- With manual fans saved and current, native replies with the Stored manual-fan
  deferral; managed has no deferral text there, and its coordinator leaves the
  manual fans in place.
- Managed samples the Windows power kind at every control capture; native
  samples it at SCM power notices and when a request resolves or checks its
  destination, so it sees a kind change only while one of those samples still
  shows it. Without `service-power-observation-v1` native does not track
  managed's separate last classified class per generation.
- An unplug and replug that native samples during low power expires a temporary
  override. Managed handles no power change then and keeps the override when it
  resumes on the class it left.
- `capabilities` is the
  [capability record](windows-rust-development-service.md#capability-record) of the compiled groups. With no
  override its desired provenance stays the profile default; managed reports
  the confirmed firmware state.
- Managed also admits lighting and battery controls on unclassified power;
  those are not native thermal setters and are unchanged.

#### Writes blocked

Managed folds every owner of a block into `WritesBlocked` in one publish step
(`PublishStatusUpdateWithPowerBlock`, `ServiceControlRuntime.cs` 22757) and
keeps the published flag until something else changes it. Time alone never
blocks: a healthy laptop read a minute ago has the flag false, so the Tray's
controls stay usable between readings. Native publishes the same.

Native derives the flag in one place, `service_status/write_block.rs`. The read
source gathers what only it knows (`WriteBlocks`) as the last step of every
publication, after the device verification (`ReadSource::project_device`), and
`Snapshot::blocks_writes` decides from that and from the status's own facts. The
few later steps that change such a fact derive the flag again: a view for
another caller, a saved family that could not be read, and the client's view
while a refresh is late. Nothing else assigns it. A status that no read source
projected, or a composition without a writer, stays blocked.

The flag tells the Tray and the Agents whether to offer a change, and it is one
of the facts that choose the saved settings a client follows on an unnamed
charger (`Snapshot::profile_power_source`, managed
`PowerSourcePolicy.ProfileSource`): the cooling pad, among others, moves to the
plugged-in settings there only while the flag is false. No native write
admission reads it: every write keeps its own fresh exact-device, read, lease,
power, session, controller and journal checks. A test refuses a stale lease and
an unverified device with the flag false, and a guard test fails when a write
path names the flag.

The flag is true when any of these holds:

| Managed owner | Native condition |
|---|---|
| Device not verified (`DeviceVerified`) | `deviceVerified` false |
| Third failed reading in a row of a present device (`PublishVerifiedDeviceObservationFailure`, 18662) | the same count (`Cadence::reads_failed`), until a reading succeeds. The first two only give a transient reason, and a read that the pause after unanswered reads skips is no reading. A write job whose own reading the laptop left unanswered is a failed reading too, once for each job; one that was refused, was canceled or sent nothing is none, and an unanswered setter leaves its row in doubt instead. An observation that its deadline ends after at least 0.5 s of waiting for a read or write worker that does not stop is one as well (`Cadence::draining`): nothing can be read or changed until that worker returns |
| Pending write confirmations (`pendingWriteConfirmations`), `HasWriteUncertaintyOwner` | a mutation record is Fenced or its permit is unsettled (`ReadSource::settled`), or a saved thermal or battery row is unsettled (`Storage::pending`, read through `ReadSource::write_fence`), or a GPU clock submission is not confirmed (`write_doubt::Unrecorded`). A row that its own running job keeps open is not in doubt yet, for as long as the request or step that started the job waits for it: once that is dropped at its deadline the row blocks, also while the job is still in the driver |
| `hyperBoostJournalSafetyBlock`, `hyperBoostRestorePending` | managed's journal is not absent or Relinquished, or cannot be read (`HyperBoostStatus::journal_blocked`, `restore_pending`); an unreadable journal keeps the last answer, or blocks with none |
| `laptopControlExecutor.RequiresReconciliation` | a pending one-shot record (`ReadSource::one_shot_control_pause`) |
| Fan Stop `RequiresRecovery` | the guardian reservation is not Clear (`ReadSource::fan_stop_fenced`) |
| Unconfirmed power, unless unclassified external with fresh presence (18577, 12982) | `activePowerSource` 3, or a retained class, without Windows AC online (`with_external_power_presence`) |
| Unclassified charger beside a transient reason (`PublishCompletedUnresolvedPowerClassification`, 13030) | an adapter round found no class while a missed probe or an earlier failed reading was being repeated, until the laptop is observed again (`Cadence::classless`). The failure of the round's own reading is a new reason, and does not count there |
| Owned HyperBoost on external power (18577-18584, `UnclassifiedExternalPower.cs` 180-183) | native owns HyperBoost (`Storage::owns_hyperboost`, read through `ReadSource::write_fence`) and `activePowerSource` is 3 or a retained class, with or without presence |
| Conflicting adapter classes (`IsUnclassifiedExternalContext` false) | the last round's samples differed ([Periodic adapter classification](#periodic-adapter-classification)), or a step's reading gave a battery class that Windows contradicts (`retain_contradicted_power`) |
| None: managed opens the device anew for each step | a read or write worker did not confirm its stop, so nothing reads or writes the laptop again in this process (`Lasting::reader_lost`, `Lasting::writer_lost`): `controlsOffReason` 6, beside the subsystem of a row that is still open |
| None: managed keeps no owner history | `controlsOffReason` names a cause that lasts for the process, a recovery-only one and a laptop without a native writer included ([restart continuity](windows-native-package-epochs.md#restart-continuity)) |
| None | the caller is another account of the active session, or a saved private family could not be read |

An inactive session's view keeps the Service's own flag, as managed's
`ControlRequestHandler.ProjectStatus` does: its `controlAccess` already says that
it cannot change anything.

Differences from managed:

- Native has no experimental write pause, so there is nothing to map.
- In low power, and once the laptop's control device is opened anew, native
  withdraws the device verification, so the status is blocked until the next
  reading. Managed keeps its last status there, flag included. A session, power
  or suspend notice alone keeps the verification and the flag.
- Without a Windows power reading an unnamed charger blocks at once. Managed
  waits for its next classification.
- A saved row stays pending until the handback, where managed clears its
  unconfirmed write at an independent readback, so the flag stays true longer
  than managed's after an unresolved submission.
- The third failed reading comes later, since native [pauses](windows-rust-development-service.md#phase-10n-ownership-binding)
  its reads for 15 s after the second. With a client that polls every 2 s,
  managed blocks at second 4 of a silent laptop and native at about second 18.
  A change requested in between still takes its own readings, which fail.
- The block also ends later. Managed's next poll reads the laptop that answers
  again. Native's waits for the end of the pause, which after a long silence is
  up to 5 minutes, or for an explicit check of the current state. One or two
  missed replies never block, in either.
- No adapter round is taken during that pause, so a doubt about the charger
  that blocks writes stays until the first round after it.
- An unconfirmed lighting write does not block
  ([Observation members of the status](windows-rust-development-service.md#observation-members-of-the-status)).
  So the one-shot laptop controls also run beside one, where managed refuses
  them. They touch no lighting state.
- A battery request is admitted while only a GPU clock submission is in doubt,
  as in managed; both block the controls that send it.
- A classified power change drops managed's pending confirmations and the block
  they held (`ReleaseWriteBlockHeldByPendingConfirmations`). Native keeps a GPU
  clock submission in doubt over the change, and the block with it, until a read
  settles it. Its thermal writers are refused for the same time.
- A row that was prepared before the request left, with nothing sent, gives
  `controlsOffReason` 4 until the next observation or request retires the job.

A GPU clock submission in doubt has no journal row. Each observation first
tries to end it with the read a thermal writer's fence makes: read-only, at most
one second, beside the laptop's own reading. As in managed, one read after the
submission and one after each power change ignore whether the GPU is active;
every other waits until it is, so an idle GPU is not woken again and again.
No GPU call runs in low power. Only a read that settles the submission ends the
block; a power change alone does not. The doubt is in memory only, so it also
ends with the process. The submission is never sent again.
`write_doubt.rs` is the one place that decides whether a doubt without a row
blocks.

Windows AC presence changes the published flag, so unknown versus unclassified
external power is a new status revision.

Before the first capture, the fence answers from the durable journal, read
once at composition beside the transaction seed and kept, since nothing in the
process writes the journal before a capture. A last row that is unsettled, an
owned HyperBoost entry, an unreadable journal, or a replace stage left behind
(`thermal-mutation.journal.pending`, which makes every store open refuse)
blocks. A failed read is not kept and is read again at the next status. All of
these but the owned HyperBoost entry are also unclean ends, which block for
the life of the process
([restart continuity](windows-native-package-epochs.md#restart-continuity)).
Files of a roll that the journal does not explain are one too. An unfinished
roll that it explains reads as the old journal, and the open run it was cut in
blocks.
The per-user markers (`manual-overrides.json.pending`,
`battery-configuration.commit.json.recovery-required`) cannot be read before a
user is known, so they are not part of the pre-capture answer.

#### Power change after conflicting adapter classes

Managed latches a power-only write block when a reading's adapter classes
conflict with Windows power, and a classified power change releases it,
applies the destination and publishes the classified source (`1a03e358`,
`3f7b3838`, `ChangePowerSourceCore`). Every native step reads 07/8C fresh, and
a reading that conflicts with Windows power (a battery class under Windows AC,
or an unclassified one without Windows AC presence) refuses that step with
nothing submitted. With `service-power-observation-v1` the contradiction is
kept, as a conflicting round's is, until a reading classifies the charger
again: the status shows the class it held as retained, with writes blocked.
The cause stays owed, so the next classified reading applies the destination
as any power-kind change does (see
[Lifecycle reconciliation](#lifecycle-reconciliation)). There is no block to
release: the flag is derived again at each publication.

The native port is the published source. Each origin tick's
`process_power_source` observes Windows power once per lifecycle epoch, before
the tick reconciles (`GuardedStatus::publish_power_source`), so the
destination's publication carries the new source instead of the source of the
last 2 s metadata refresh. An epoch moves on every SCM power, session and
suspend notice. Metadata that repeats the last publication publishes no new
revision. One attempt settles the epoch: a refresh that yields no evidence is
not retried, because each attempt can hold the source lock for the 1 s refresh
budget, and the 2 s subscription refresh publishes the source instead. A tick
whose temporary-charge source event already attempted the observation does
not repeat it. A failed observation closes the feed, as a failed subscription
refresh does. The source admits no thermal write: every step still takes its
own fresh 07/8C reading and Windows power. The Agent's display automation and
display-power admission do act on the published `activePowerSource`
(`session_native/display_query/automation.rs`,
`session_native/installed_monitor.rs`). A rejected or timed-out 07/8C
read at the change writes nothing, still publishes the Windows source, and
the next notice's classified reading applies the destination once the
debt's retry pace has passed.

`power-only-release-vectors.json`
(`ServiceControlRuntimeTests.NativePowerOnlyReleaseVectors`) records the
managed transitions, and `readiness_tests/power_only_release.rs` replays them.
Differences from managed:

- The refused step publishes nothing itself, so the conflict shows at the next
  status refresh, within 2 s, where managed publishes it at once.
- Managed's two release cases differ only in a transient reason their probe
  leaves, so both replay the same native case.
- The block another owner holds is a store fenced by an earlier submission
  that may have reached the device, not an experimental write pause. Its
  source is still published, and nothing is written.
- An unresolved destination submission keeps the store fenced and stays in
  `unconfirmedWrites`, and a read-only observation and a later notice replay
  nothing; managed reopens write authority there.
- An explicit request served before the next tick publishes the source of
  the last observation.
- Managed has a second release path: its periodic 15 s observation
  (`ServicePeriodicObservationLoop`, `RefreshPowerSourceClassificationAsync`)
  also reaches `ChangePowerSourceCore`. Native retries the owed step only at
  a later lifecycle epoch, and the debt settles after `RETRIES` (2) retries
  (`request_triggers.rs`). If the first 07/8C reading after a plug-in
  conflicts and no further notice arrives, native keeps the previous profile
  until the next notice or request, where managed applies the destination
  within about 15 s. With `service-power-observation-v1` native does too
  ([Periodic adapter classification](#periodic-adapter-classification)).

#### Periodic adapter classification

`service-power-observation-v1` ports managed's
`RefreshPowerSourceClassificationAsync` (`ServiceControlRuntime.cs`
12887-13006), the first step of its 15 s periodic pass. It implies
`service-profile-triggers-v1` and `service-fan-stop-guardian-client-v1`: it
sends that client's read-only 07/8C query and applies a change as a lifecycle
cause. Both package readers refuse it by name. Without it, a swap between the
full and a USB-C adapter under unchanged Windows AC is noticed only by the next
step that reads the adapter, and applies nothing.

The origin tick runs it just before the lifecycle reconciliation
(`Runtime::observe_power_class`, `power_class.rs`; the samples are
`power_observation.rs`):

- A round is due every 15 s on Windows AC, and at once for a Windows power
  generation no round has ended under. Two agreeing known samples classify, two
  different ones conflict, and five samples without either classify nothing.
  One sample is one read job, at consecutive ticks.
- The class whose saved intent was last applied at every class is kept with its
  generation (`Runtime::power_applied`, managed's consumed
  `Automation.PowerSource`). Another class is one lifecycle cause, whether the
  round or a request's own step read it first. The same tick's reconciliation
  applies it through its own fresh admission, journal and readback.
- The same class writes nothing. After readings that classified nothing it
  makes a parked cause due again.
- A round without a class writes nothing. The last class stays published with
  `observationReason` 3, thermal convergence sees no current class
  (`Storage::observed_power`). A conflict also sets `writesBlocked`, and so
  does a round without a class while a missed probe or a failed reading is
  being repeated ([Writes blocked](#writes-blocked)).
- With no class read under the current generation the status keeps source 3 and
  reason 0.

It takes no sample in low power, on battery or unknown Windows power, while a
request holds the operation gate or a job holds the read lane, while the Fan
Stop guardian owns the hardware, while the device is unverified or while the
console pair's write capture is refused. A dark display does not stop it, as in
managed. It asks for no live reading, so it never touches the GPU. An
ObserveState that arrives during its read waits for the read lane, as behind any
other job (`ReadSource::own_read`, `ReadSource::enter_observation`).

Managed's other periodic steps already have native counterparts: the keyboard
Driver-mode step, the lighting restore and renderer recovery, and the
convergence loop's own read. Managed's periodic `ObserveAsync` runs only while
a convergence observation or a pending drift is owed, which that loop covers.

`status-observation-vectors.json` records managed's classifications, and
`readiness_tests/power_class.rs` replays them. Differences from managed:

- The samples are 500 ms apart, each with a thermal pair read before it, where
  managed sends up to five queries in one pass.
- A query that is sent and not answered ends its round and pauses the next for
  15 s, doubling to 300 s, because it quarantines its transaction ID. Managed
  samples again at once and at every pass. A failed thermal read ends the round
  too.
- Known limit: a quarantined ID is not used again by this Service process. An
  adapter query that is never answered costs one ID every 300 s, so it uses up
  the 253 IDs in about 21 hours. The pool is shared with the Fan Stop supply
  query, the fan-speed query and the thermal writes, which then refuse until
  the Service restarts. One answered query ends the back-off.
- A reply that names battery under Windows AC counts as unknown. Managed also
  blocks writes in its status; native refuses every write whose own reading
  disagrees with Windows power.
- A locked session, another console user or a competing controller stops the
  rounds, where managed still classifies. A class first read after a controller
  left is taken as applied, so nothing overwrites what the user chose there.
- The first class read in a Windows power generation is applied like a changed
  one. With Fixed or Maximum fans saved, native writes their targets again, as
  every native reconciliation does because no reading confirms them. Managed
  finds manual fans and writes nothing.
- A request's own write runs before the full reconciliation of a swapped
  adapter, which follows at the next round. Managed reconciles first and then
  serves the request.

Resolution uses eligible manual intent, then the current application report's
performance override, then the matching power profile. Desired performance
provenance is the application (source 2) when its override sets the preset,
Custom levels or GPU tuning, as managed `Resolve` does. The managed vector case
"an override of only custom levels or only gpu tuning is an application source"
(`profile-resolution-vectors.json`, `NativeProfileResolutionVectors`) records
it. This intentional parity fix to the status projection came with request
triggers but is not gated by their feature. Application instances have
monotonic sequence numbers and a 15-second lease, use full canonical executable
paths and production Windows ordinal comparison, and cannot supply caller SID or
hardware authority. With `service-profile-triggers-v1`, a report that changes
the active pair applies the saved intent (see
[Request-driven reconciliation](#request-driven-reconciliation)).
It can use the existing managed reporter wire operation;
complete native Session Agent producer parity is separate work. The lighting suppression role is described in
[Native Agent lighting policy](windows-native-agent-lighting-policy.md); the playback mute and the ambient and audio meter inputs are described in
[Native Agent lighting input](windows-native-agent-lighting-input.md); the key-triggered lighting input is described in
[Native Agent key-triggered lighting](windows-native-agent-lighting-reactive.md); the special keys' binding file and the Service requests a bound key sends are described in
[Native Agent special keys](windows-native-agent-special-keys.md). Private profile
and accepted override projection carries a local authenticated SID binding. Final
GetStatus, ObserveState and subscription projection rechecks the live peer;
System, inactive and different-SID callers receive only public hardware fields.
Each projection re-resolves private intent against current public metadata.
Stored-only publication merges onto the latest hardware without renewing a read
witness or timestamp. Late accepted persistence becomes visible on a later fresh
read without replaying a write.

Without `service-gpu-clock-tuning-v1`, configured GPU clock effects are saved
without a thermal pair and reply Blocked with managed's committed-intent prefix,
`Performance override intent was stored. Hardware result: GPU clock handling is
incomplete...`; with it, the explicit requests apply them
([GPU clock tuning](#gpu-clock-tuning-service-gpu-clock-tuning-v1)). Manual fan
application, display, lighting, and other native controls are not implemented
here. Their saved fields are not confirmation. The broad capabilities snapshot
remains null. Applied means this bounded thermal preset was independently
confirmed, with GPU/broad capability incompleteness stated in the result. An
ineligible saved request also replies Blocked with that prefix, even when the
policy-selected preset is confirmed; the hardware result then says that the
policy selects another destination. Requested override, effective
selected value/provenance, and observed state remain distinct. Mutation success
frames contain only the operation result, as required by the unchanged v95
single-body response contract. Status travels separately through GetStatus,
ObserveState and subscriptions.

### Reply parity with managed

Native replies follow managed's status and message shape for saved but
unapplied intent:

| Native case | Reply |
| --- | --- |
| External power (PluggedIn, limited USB-C or unclassified) with current-manual plus desired-manual fans, when a native destination resolves | Stored, `Performance intent was stored and will be applied when fans return to Automatic.` |
| The same manual-fan state with no native destination (for example a clear under a High/High Custom profile) | Blocked, `Performance override was cleared. Hardware result: No supported performance destination...` |
| Battery, an explicit preset over a fan change OpenBlade owns | Confirmed, as without one: the owner's return writes the preset. Otherwise Blocked, `Performance override intent was stored. Hardware result: <the return's cause>` |
| Confirmed HyperBoost and a Battery Saver or Battery Balanced destination, without `service-thermal-hyperboost-exit-v1` | Blocked, `Performance override intent was stored. Hardware result: Leaving HyperBoost for a battery preset needs the HyperBoost restore sequence, which this build does not submit; no thermal setter was submitted.` |
| External power or confirmed HyperBoost, and an OpenBlade-owned fan row whose handback to Automatic is outstanding, without that manual deferral | Blocked, `Performance override intent was stored. Hardware result: OpenBlade still owns a fan change...` |
| GPU effect, ineligible policy, power change, admission, capacity, storage or transport cause after the intent was saved | Blocked, `Performance override intent was stored. Hardware result: <cause>` |
| Saved clear that was not applied | Blocked, `Performance override was cleared. Hardware result: <cause>` |
| Fan intent saved but not applied | Blocked, `Fan override intent was stored. Hardware result: ...` or `Fan override was cleared. Hardware result: ...` |
| Performance or fan clear on unclassified external power, with no owned fan change left | Stored, `Override cleared. Power-profile application waits for adapter classification.` |
| Fan clear on unclassified external power whose owned handback is not confirmed | Blocked, `Fan control could not be handed back to firmware. <cause>` |
| GPU clock tuning, Battery Saver or Battery Balanced requested on unclassified external power | Failed, `The requested intent was rejected: This request needs classified power or includes native overclocking; ordinary external presence does not admit it.` |
| Unclassified 07/8C reading without fresh Windows AC presence, or with confirmed HyperBoost; or a battery reading under Windows AC or unknown power | Blocked, `Hardware application was not confirmed. The external power adapter could not be classified; overrides and control writes are blocked.` |
| Temporary full charge change while local dimming, CPU boost or maximum fan speed is on in the Power Mode Control byte | Failed, `Temporary full charge write was not applied: OpenBlade won't change temporary full charge because it would also change other laptop settings that are on (<settings>).` A cancel starts `Temporary full charge cancellation write` |
| Temporary full charge requested with battery protection off, or while the laptop reports battery power | Failed, `The requested intent was rejected: Temporary full charge requires battery protection to be enabled.` or `... can only be enabled while plugged in.` These are checked before the settings above |
| Fan mode the power source does not admit, or a saved override and fan mode managed's combination check rejects | Failed, `The requested intent was rejected: <managed text>` |

The Stored text is managed's `DeferredPerformanceIntentMessage`. Native
returns it only when the later fan request can apply the intent, so the
no-destination check runs before the manual-fan deferral. The fan request
writes every native destination, as managed's fan return does. A build
without `service-fan-mutation-v2` has no native fan request, so it keeps the
older instruction to submit a new performance request after selecting
Automatic fans.

The temporary full charge refusal comes from the protocol crate's `battery`
module, which defines the Power Mode Control bits for the code that decodes or
sends the byte, guards the full-charge write and names the settings that block
it. The journal record keeps its own literal byte values.
`temporary-full-charge-refusal-vectors.json` pins the text and the reply to
managed for every byte that blocks. Either read of the operation can refuse, and
neither submits anything. The automatic cancel on battery power publishes the
same text in the status message, as managed does. If its first read shows that
the charge is already off, nothing is left to cancel: with another setting on it
writes no row and reports no refusal. A refused one waits,
as above. Two differences remain:

- Managed reports a requested change that is already in effect as unchanged,
  whatever else is on. Native's journal admits only a baseline of `00` or `04`,
  so it refuses that request too, with the same text.
- Once Windows reports battery power, native refuses a request to start a full
  charge because its admission is lost, before it can check the request. It
  replies Blocked, `Battery result lost original caller/owner admission; durable
  evidence remains retained.` Managed replies Failed with the plugged-in text.

### Apply on fan handback

Managed applies the saved performance intent when a fan request returns
manual fans to Automatic. On exact RZ09-0581 (direct manual transitions, no
performance report under manual fans),
`ControlCoordinator.ApplyDirectAutomaticFanTransitionOutcomeAsync` writes the
resolved destination through
`ApplyPerformancePreservingGpuClockManagementOutcomeAsync`: a preset's own
0D/02 pair, which carries the Automatic fan mode, or for Custom
`SetCustomPerformanceAsync`'s selector-4 pair and its 0D/07 CPU and GPU
setters. It does this when the fan mode before the request was manual
(`previous.Mode`), and replies `Fans returned to Automatic with <preset>
performance.` That mode is the saved fan intent or, where no override or profile
sets one, as on unclassified power, the mode it last observed.

Native does the same in the fan request, but only for saved manual fan intent
([the difference on an unread charger](windows-rust-native-fans.md#manual-fans-under-a-battery-selector)).
When a `setFanOverride` clear or
Automatic request leaves saved manual fan intent, the fan worker resolves the
destination as a performance request would (manual override, application
report, then the profile for the freshly read power class) and returns the fans
through that destination's setters instead of the observed selector: Balanced,
Performance, Silent, Battery Saver or Battery Balanced as one pair, or Custom
as its pair and both level setters (see [Custom](#custom)). The setters have
the same codec and bytes as the performance writer's; there is no fan pair
first, no reset and no 210 ms delay (`applyMaximumTiming: false`). The existing fan-path admission applies to each
setter: fresh exact-device, caller, session, controller and lifecycle admission,
a fresh 07/8C read that agrees with Windows AC presence, and unchanged saved fan
settings and destination preset, also for a new class between setters. An
independent final 0D/82 pair must confirm
the destination with Automatic fans, and for Custom the 0D/87 CPU and GPU reads
must report the requested levels; other or unread levels leave the row
unsettled. The reply is `Fans returned to Automatic with
<preset> performance, confirmed by independent paired readback.`

This holds for manual fans under every decoded selector. Managed maps Silent,
Battery Saver, Battery Balanced and Custom with manual fans to
`FanMode.Maximum` (`ProductionBatteryPort.MapThermalState`), and
`CanApplyAutomaticPerformanceFrom` and the Custom setter admit every
destination from `FanMode.Maximum` (`ProductionBatteryPort.cs:810-822` and
`:988-991`). The destination's own pairs are the fixture's Automatic pairs
under each selector (`Rz09_0581_02e0_3_01_BatteryProduction.json`, the
`performance-*-channel-1/2` entries). Without a destination
(`Plan::select_toward`) native has a plan for Silent and the battery selectors
on every power source, the battery selectors
[on an unread charger](windows-rust-native-fans.md#manual-fans-under-a-battery-selector)
with a read before each setter, and for Custom only on battery, where managed
returns Silent and Custom through Balanced. On external power it writes nothing
for Custom: its fan state pair admits selectors 0, 2, 3, 5 and 6 only
(`FanPair::state`). Managed does hand it back there. Its direct transition
(`ProductionBatteryPort.cs:1278-1323`) rewrites the fan state pair under the
observed selector with fan value 0, which is the same bytes as that selector's
performance pair in the fixture. That handback is deferred, not ported. With a
GPU clock effect configured, a return to Automatic carries no destination and
a performance request under manual fans defers to the fan return, so native
leaves such manual fans by neither request.

A saved Custom outside the RZ09-0581 range has no destination. Managed applies it
anyway, and its capability check (`ApplyScopedAsync`, `Unsupported`) refuses it
before any write, so the fans stay manual. Native does the same: the fan intent
is saved, nothing is prepared or written, the owner stays outstanding and the
reply is Blocked, `Fan override intent was stored. Hardware result: Fans could
not return to Automatic with the saved Custom performance intent. Performance
value is not supported by the verified capability table.` (`Fan override was
cleared.` for a clear).

The fan journal row records the destination selector. Manual fans keep
selector 0, 2, 3, 5 or 6. An Automatic row may also carry Custom (4).
The battery selectors (3 and 6) are on unclassified power (source 3) only in an
Automatic row, and a battery row (source 1) admits only the selectors in
[Fans on battery](windows-rust-native-fans.md#fans-on-battery).
Custom (4) has its levels in `custom` (`[cpu, gpu]`, the RZ09-0581 range,
High/High excluded). `custom` is absent otherwise, so earlier rows keep their
bytes and digest, and an explicit null is refused. A Custom row reserves its
four setters, two power readings, the final pair and the level reads. Rust
`FanRecord` and managed `WindowsNativeFanHistory` share
`tools/openblade-windows-host/tests/data/fan-history-v3-destination-return.json`;
readers before this grammar refuse these rows, which fences retirement,
upgrade and mailbox custody. Progress follows the fan chain (Prepared, 10 to
13, 50, or 10 to 17 for Custom). A power change before the first setter settles
as KnownNotSubmitted (6). A later stop, cancellation, rejected echo or readback
mismatch leaves the row unsettled and fences further writes; nothing is
replayed. A native-to-managed handback of such a row names the fan family with
Automatic only. Managed then confirms only whether the fans are manual
(`WriteConfirmationPolicy`) and, recovering from the native run, applies no
profile (`ServiceStartupCoordinator`), so the saved preset stays unapplied until
a later explicit request.

The fans keep the observed selector, and the saved intent stays unapplied, when
the saved fan intent was already Automatic, or when a GPU clock effect is
saved; the reply then says
the GPU effect left it unapplied. The GPU check uses the same class expiry as
the destination, so a temporary override kept for another class does not count.
Managed's trigger is the request's saved fan intent, not an outstanding apply:
after a return refused before any setter (its Automatic intent is already
saved), a retry keeps the observed selector. When an Automatic request confirms
a selector other than the saved preset, whichever native destination it is, the reply adds
`The saved <preset> performance intent was not applied: submit a new
performance request to apply it.` Owned Stop cleanup writes, when it must,
only through the owner's selector: shutdown reaches the firmware handoff
without applying saved settings. When fans already read Automatic, under any
selector, Custom or HyperBoost, Stop writes nothing and closes the owner with
51 (see [native fans](windows-rust-native-fans.md)). Native has no automatic
reconciliation, so fans returned to Automatic by firmware or another
controller do not apply it.

Native replies Failed only for GPU clock tuning on unclassified external
power, which it rejects before storing, as managed does (see the reply table).
These other managed Failed cases have no unambiguous native counterpart, so
native keeps Blocked:

- Uncertain submission by this request. Native leaves the journal unsettled and
  replies Blocked with the reconciliation reason. Managed replies Failed, `<Name>
  write is indeterminate...`, but an unsettled journal also follows a checkpoint
  or ownership stop after the first intent row, which managed reports as
  Blocked. (A stop after Prepared only settles as known-not-submitted.)
- Lease transport error after the intent was saved. Native replies Blocked with
  `Thermal transport or ownership did not complete`. Managed replies Failed for
  read failures, rejected writes and indeterminate writes, and Blocked for
  capability or ownership refusal; the native lease error carries both classes.
- Read or readback failure inside the worker, including a changed final
  readback. The worker returns no observation without an error class, so native
  replies Blocked with the admission or reconciliation reason. Managed replies
  Failed, `could not be read before writing` or `changed before the final
  aggregate readback`.
- Other intent rejected with nothing saved. Native replies Blocked, `Performance
  intent was not accepted...` or `Saved configuration replacement failed...`.
  Managed replies Failed, `The requested intent was rejected: ...`, except
  Blocked for a quarantined configuration. Native saves after the hardware
  observation and uses one refusal path for quarantine, an unsettled journal,
  validation and file errors.
- The same classes in fan replies, which are Blocked whenever the fan intent is
  not applied.

Mapping any of these needs native error classification first; a status change
alone would misreport the other class.

### Performance shortcut (`service-performance-shortcut-v1`)

A Service built with `service-performance-shortcut-v1` serves
`cyclePerformanceShortcut` and `setPerformanceShortcutPreview`, managed
`CyclePerformanceShortcutAsync` and `SetPerformanceShortcutPreviewAsync`. The
feature implies `service-fan-mutation-v2`, so a cycle under manual fans uses
managed's Stored reply. It adds no firmware command: every destination a
cycle selects is one of the preset recipes and the Custom recipe above. The
native Agent sends them from its performance-shortcut role
([Native Agent performance shortcuts](windows-native-agent-performance-shortcut.md)).

A cycle is an explicit performance request whose override is staged inside
`RequestPermit::resolve`, after the fresh 07/8C class and 0D/82 reading and
after that class retires any temporary it ends. The staged override then takes
every check, save, journal row, readback and stop-on-ambiguity path of
`setPerformanceOverride` under the same operation gate. The next preset comes
from the shared domain `performance_shortcut::next`, which replays managed
`PerformanceShortcutSelection` from
`tools/openblade-windows-host/tests/data/performance-shortcut-vectors.json`
(`ServiceControlRuntimeTests.NativePerformanceShortcutVectors`):

- Classified external power (PluggedIn or limited USB-C) cycles Balanced,
  Silent, Performance, Custom, Battery Balanced and Battery Saver; Windows
  battery cycles Battery Balanced and Battery Saver. The cycle starts from
  the preset managed `Automation.Resolve` selects there: the saved override,
  then the resolved profile, then, with no profiles saved, managed
  `ProfileDefaults.CreateSafeDefaults`'s power profile, whose Balanced makes a
  first press on either adapter select Silent. It starts from the confirmed
  preset instead when confirmed drift has marked Performance as changed
  outside OpenBlade.
- Unclassified external power cycles the ordinary presets from the
  confirmed preset, offers Custom only with an admitted ordinary Custom intent
  (the saved override's settings without legacy offsets, then the confirmed
  levels, then managed's default) and stages no GPU tuning. Confirmed
  HyperBoost, or a battery reading under Windows AC or unknown power, is
  Blocked with `Hardware application was not confirmed. The external power
  adapter could not be classified; the performance shortcut is blocked.`
  A fixed maximum confirms no preset and is Blocked with `The current thermal
  state is unavailable for ordinary performance cycling.`
- The staged override lasts until the power source changes
  (`UntilPowerSourceChange`) and replaces the saved performance override, as
  managed's single override slot does. A Custom destination carries the power
  profile's Custom settings, or managed's default.
- An Applied reply reads `The performance button selected <preset>.` or
  `Fn+P selected <preset>.`; a Stored reply under manual fans adds
  ` It will be applied when fans return to Automatic.` Every other reply,
  including a rejected combination (Failed) and the low-power deferral
  (Blocked), keeps the performance request's own text.

A preview stores no intent and reads or writes no firmware, so it takes no
operation gate. The Reader holds one preview and publishes it as
`performanceShortcutPreview` with every active status; inactive projections
omit it, which reads as managed's null. A clear removes only the same
session's same generation, and a preview replaces any preview but a newer
generation of the same session, with managed's three Stored replies. Session
GUIDs compare without case. The codec refuses an undefined source, the nil
session, a generation below 1 and an undefined preset.

Differences from managed:

- Native cycles from the fresh 0D/82 reading on unclassified power and when
  drift marks Performance, where managed uses its cached confirmed state.
- On classified power native stages the resolved tuning, as managed stages
  `current.DesiredState.GpuClockTuning` (`ServiceControlRuntime.cs:2742`,
  `:2818`): the eligible persistent override's, then the eligible temporary
  override's, then the active profile's, then the selected Custom settings'
  legacy offsets as enabled tuning (`Storage::gpu_tuning`, after managed
  `ProfileAutomationState.Resolve`). Without `service-gpu-clock-tuning-v1`
  any of them reaches the GPU refusal.
- Under the low-power gate a cycle reads no firmware and stages from the
  saved intent at Windows battery. Managed also honours its cached
  `ExternalChanges` and `ConfirmedState` there; the native runtime keeps no
  confirmed reading to select from.
- Windows battery with an external 07/8C reading is managed's Battery
  source, where managed cycles the battery presets. The native thermal
  worker refuses every performance request there before anything is staged,
  an explicit one included.
- Native runs no full transition when the shortcut finds a changed power
  source: temporaries expire through the class observation instead.
- The native status message is rendered from status, not replaced by the
  shortcut's reply.
- Without the Reader (no thermal custody) a preview is Blocked with
  `Performance shortcut previews are unavailable.`, managed's
  `IServiceRuntime` default text. A preview from outside the controlling
  interactive session is Blocked before it changes anything.
- Managed queues a preview behind its single user-request gate, so it waits
  for a cycle or other user request in progress. Native applies it at once.
  Both publish the same preview afterwards. The preview publication retains
  no read: the Reader's read witness and retention window stay those of the
  last thermal read.
- The HyperBoost exit to a battery preset follows an explicit request: the
  stored `NoDirectPath` refusal, or with `service-thermal-hyperboost-exit-v1`
  the restore recipe (see
  [the HyperBoost exit](#hyperboost-exit-to-a-battery-preset-service-thermal-hyperboost-exit-v1)).
  A cycle that selects a battery preset under confirmed HyperBoost writes the
  four setters.

Both package readers refuse the feature and its marker by name ("The
performance shortcut is not admitted for packaging.").

### GPU clock tuning (`service-gpu-clock-tuning-v1`)

The feature composes the NVML writer (`thermal_gpu.rs` over
`gpu_clock_offsets.rs`) on RZ09-0581, for its single NVIDIA GPU whatever
that GPU's model (managed PR #1070), into the explicit performance requests:
`setPerformanceOverride` and the performance shortcut, into the exit of HyperBoost,
and into the reconciliations that apply saved intent (a report, a profile save,
the lifecycle triggers, startup and `reapplyChangedSettings`;
[below](#reconciliation-with-a-saved-gpu-tuning)). Its image carries the `service-gpu-clock-tuning-v1`
marker, and both package readers refuse the feature and the marker by name
until a packaging stage admits it. NVML is the display driver package's
`nvml.dll`, never the System32 loader stub, loaded only after the gate
checks its service and adapter driver-store binding, its NVIDIA signer, the
held file's catalog membership and any module already mapped from its path
(see
[the development Service](windows-rust-development-service.md)); a refused
library leaves every GPU call unavailable. There is no durable
journal for GPU offsets (parity with managed). Stop, shutdown and low power
restore nothing, as in managed.

The decisions follow managed `ControlCoordinator.ApplyPerformanceOutcomeAsync`
(`ControlCoordinator.cs:591-698`) and the RZ09-0581 provider's paired and
GPU-only setters (`WindowsVerifiedBladeDeviceProvider.cs:1780-2050`):

- No tuning relinquishes management without restoring the driver (`:2052-2121`).
  An unreadable uncertain submission refuses the step.
- A GPU whose driver refused clock offsets (NVML status 3, or 13 for an
  `nvml.dll` without the offset API, before any range read succeeded) has
  managed's `ObservedOnly` tuning (`WithInstalledGpuClockOffsetSupport`):
  every performance step drops its tuning and relinquishes, as managed's
  `FilterUnsupportedGpuClockTuning` does, the HyperBoost exit drops the saved
  tuning the same way, and `setGpuClockTuning` replies managed's unsupported
  value text. None writes to NVML. The lane probes once, with a read-only
  query, at its first call; every later query and write refreshes the
  verdict, a well-formed reading confirms it, and one refusal after a
  confirmation does not withdraw it.
- A confirmed preset with matching offsets writes nothing; with other offsets
  it takes the GPU-only setter and writes no firmware row
  (`CanApplyGpuClockOffsetsOnly`).
- Otherwise the paired write preflights the offsets against the policy
  envelope before any firmware row: a refused preflight stores the intent and
  replies Blocked with managed's `Performance is unavailable: <message>`
  (`CapabilityRefused`), or Failed with `Performance write was not applied:
  <message>` (`WriteRejected`). A disabled request reuses a confirmed reset
  (`PairedReuse`).
- An NVML failure after the firmware half is indeterminate with managed's
  `The power mode was applied, but GPU clock tuning failed.` detail, and is
  resolved by one fresh read, never replayed (`ResolveIndeterminateWriteByReadbackAsync`,
  `:3172-3268`). Indeterminate and not-applied results reply Failed (status
  3) and an unavailable GPU-only setter replies Blocked, each after the same
  committed `Performance override intent was stored. Hardware result: `
  prefix (`ServiceControlRuntime.cs:14989-14991`).
- While a GPU submission is uncertain, or an NVML write that outlived its request
  is still running, every native thermal writer and one-shot laptop control
  refuses before any row or setter (managed
  `PendingWriteConfirmationTracker.Blocks`), and
  [the status is blocked](#writes-blocked). A read-only NVML call that outlived
  its request refuses the thermal writers alone until it ends. With
  `service-thermal-hyperboost-exit-v1`, the restore recipe that leaves
  HyperBoost for a battery preset is refused with them, before its first row,
  and its battery destination takes the GPU half a direct step to it would. An
  explicit performance step replies `A thermal write requires read-only
  reconciliation before the performance command can be submitted.` A fan
  request, a return to Automatic and owned Stop's handback reply `A thermal
  write requires read-only reconciliation before another command can be
  submitted.`; an explicit fan request stores its intent first and prefixes that
  result as its other hardware results. A reconciliation is refused at its
  admission, before any firmware read, and what it owes is kept, as managed
  keeps its pending transition for after the confirmation resolves
  (`ServiceControlRuntime.cs:16985`, `:18200-18241`): a report replies Blocked
  with its own prefix and that message, a profile save is Stored with `Profiles
  were stored.` and that message, a lifecycle attempt keeps its cause and runs
  again at the first tick after the fence clears, convergence reserves nothing
  and retires a due retry Blocked unrun, and `reapplyChangedSettings` replies
  its pending-confirmation block (`:3842`). In low power a trigger's fence
  starts no GPU call and fences on the recorded state alone, as managed's
  tracker is in memory. Once a read resolves the management, an observation's own
  included, the next report or
  lifecycle retry applies the owed intent. A resume withdraws a confirmed reset,
  and a power change or a change between classified sources (PluggedIn and
  USB-C, `ServiceControlRuntime.cs:18684`) allows one more ungated query
  (`:2123-2180`).

Native deviations:

- The NVML preflight runs on the HID job after the intent is saved and every
  firmware refusal has passed; the NVML submission runs after the independent
  firmware readback and re-checks write admission, where managed submits
  before its final read.
- Resume invalidation and the power-change rearm are applied at the next GPU
  call, from the gate's clear generation, the Windows power generation and the
  power class the explicit step resolved, where managed applies them when the
  event arrives.
- The pending block is the management machine's own uncertain state and its
  outstanding calls, checked on the shared Reader write path
  (`Permit::thermal_fenced`) after one read-only resolution attempt within the
  request; managed keeps a separate `pendingWriteConfirmations` tracker. The
  attempt first crosses the gate and Windows power generations its writer or
  trigger was admitted under, so after a power change the first fence takes the
  rearmed query, where managed rearms at the event. Owned Stop's settle-only and
  handback permits build their fence at Stop, after the change that moved the
  owner's epoch. A lifecycle cause the fence refused is checked against the
  fence at each tick, where managed reruns its deferred transition after each
  observation. A fence resolves no power class and keeps the class last seen, so
  a change between PluggedIn and USB-C within one Windows power generation is
  rearmed only by the next explicit performance step. The writers are released
  only by a finished read that leaves nothing uncertain, never while a call
  runs.
- An explicit fan request stores its intent before the GPU fence refuses it,
  where managed's `ScopedThermalWriteBlockReason` refuses it before storing.
- A reconciliation under a pending GPU clock confirmation is refused before it
  reads anything, where managed's transition reads its pre-write state and
  keeps each subsystem as deferred and not submitted. Its reply names the
  pending confirmation alone, without any step's reply.
- Each NVML call is bounded by what remains of the request less a 500 ms reply
  margin, and by 5 seconds; a paired step reserves 1 second of the pace for
  the submission. A call left less than 50 ms (`MIN_CALL_BUDGET`) does not
  start, since an NVML call could not answer in time. An explicit HyperBoost
  exit reserves nothing: its GPU call runs after the firmware exit, and one
  left no time to start replies the exit's not-fully-restored status 3. A
  call that never started refuses any other step. A call that did not finish
  replies Failed and indeterminate before the deadline, keeps running on the
  worker, and fences every thermal writer until it ends.
- An abandoned call begins no NVML submission. As managed checks its
  cancellation before the NVIDIA write
  (`WindowsVerifiedBladeDeviceProvider.cs:2037-2045`), `Management::submit`
  reads the call's claim (`withdrawal_lane::Claim::abandoned`) after the
  preflight and ends with KnownNotApplied, `GPU clock tuning was canceled
  before the NVIDIA write started.`, leaving the driver and the management
  state unchanged. This covers the paired, GPU-only and deferred exit
  halves. A submission already begun runs to its end and the worker records
  what the driver did. The reply stays indeterminate, because the outcome is
  unknown when it is sent.
- An explicit HyperBoost exit restores the saved tuning with its destination
  ([owned HyperBoost](#owned-hyperboost-service-hyperboost-v1)).
- The thermal convergence loop and the fan handback keep the GPU refusal
  ([below](#reconciliation-with-a-saved-gpu-tuning)). Managed's fan handback
  preserves GPU management
  (`ApplyPerformancePreservingGpuClockManagementOutcomeAsync`).
- Where the GPU refusal remains (`Storage::gpu_incomplete`: a build or worker
  without the lane, the fan step's saved preset and the convergence loop), it
  treats a saved GPU clock effect as one at every power class, where managed
  selects no tuning off external power. The lane itself selects none off
  external power (`Storage::gpu_tuning`).
- The status publishes managed's RZ09-0581 `gpuOverclock` record (core
  -1000..400, memory -1000..3000, `ReadWrite`, enable and disable) beside a
  composed lane, `ObservedOnly` once the lane's driver refused clock offsets,
  and managed's absent-backend record without one: a build
  without the feature, or a worker that did not start. Its
  `confirmedState.gpuClockOffsets` is what the last finished GPU call left
  confirmed (`Management::confirmed`), in managed's encoding
  (`gpu-clock-offset-status-vectors.json`). Nothing is published while a
  submission runs, in low power, or after a resume the management has not
  crossed. Managed refreshes the offsets from the driver on every state read
  while the dGPU is active; native publishes the last call's confirmation and
  reads no driver for a status, so an offset changed outside OpenBlade shows
  only after the next GPU call.
- `setGpuClockTuning` is served by the same feature
  ([below](#setgpuclocktuning)), so the published `ReadWrite` record is backed
  wherever it is published, and a GPU-only change while owned HyperBoost is
  active is admitted.
- Managed reads the support verdict at its first capability read; native at
  the lane's first call, normally the startup reconciliation's observation.
  Until then the record keeps the policy's `ReadWrite`, as managed's unknown
  verdict does, and a step that reaches the lane first probes before deciding.

#### Reconciliation with a saved GPU tuning

A reconciliation applies the saved tuning as managed's
`ApplyFullTransitionAsync` does. Its performance step takes the GPU half of an
explicit request: `Lane::prepare` before the firmware setters and
`Lane::complete` after their readback, inside the same thermal gate and
permit, with the fence, the abandonment check, fresh write admission and
stop-on-ambiguity of every GPU call. A changed class writes the preset and the
offsets as one pair; a preset already confirmed takes the GPU-only setter; a
battery class relinquishes the management with no NVML write, because no
tuning applies off external power. A refused range stops the step before any
row, a failed submission is managed's indeterminate reply and fences every
thermal writer, and nothing is replayed. The reply of a confirmed step under
the lane names the GPU half, as an explicit request's does.
`gpu-tuning-restore-vectors.json` records managed's rows
(`ServiceControlRuntimeTests.NativeGpuTuningRestoreVectors`) and
`gpu_tuning_restore.rs` replays them through the lifecycle tick:

| Path | Managed (recorded) | Native |
| --- | --- | --- |
| Startup, a user's activation | The preset and the offsets as one pair, then nothing | The same |
| An application's report | The pair, then nothing for the same application | The same |
| A class change to battery | The battery preset, then rearm and relinquish, no NVML write | The same |
| A class change to external power | The preset and the offsets as one pair | The same |
| The same class again | Nothing | Nothing |
| A lease expiry, a resume after a deferral | Nothing | The pair when the application's preset or tuning differs from what firmware holds: the lifecycle tick's existing divergences ("Own state at a report and at lease expiry" below, and the resume's), now also writing NVML (`a_lease_expiry_and_a_deferred_resume_write_the_pair_where_managed_writes_nothing`) |
| A report, the lease expiry or a power change over offsets another tool changed (`sameDriftThenOther`, `sameDriftThenLease`, `gameDriftThenOther`) | Nothing written, Performance marked changed outside OpenBlade, the driver left as it is | The same: a reconciliation that preserves drift looks at the offsets once, read-only and only while the dGPU is active, before its drift decision (below) |
| Every reconciliation after that, until the offsets match again: a second report, a lease expiry, an unchanged power source, the first reconciliation after a resume (`sameDriftOtherSame`, `gameDriftOtherGame`, `sameDriftLeaseGame`, `sameDriftOtherPowerUnchangedSame`, `sameDriftOverLowPowerOther`) | Paused each time: it compares the prior and the new desired tuning, which no read replaces | The same: the comparison is with the offsets OpenBlade last confirmed and the new intent's, held by the drift tracker, which no read of the driver, resume or abandoned call changes |
| Offsets the device does not report (`sameNullOffsetsOther`) | Not a change: the tuning is applied | The same: offsets the lane reads as none, such as ones outside its envelope, are not a change |
| A startup, an activation and a round trip through battery over such offsets | Overwritten with the pair | The same |
| A profile save while no application is active | Stored | The same; an active rule whose tuning changed applies it with its preset |
| A profile save that changes the active rule's preset, with the offsets unchanged (`sameProfileSaved`) | Stored, with Performance paused and marked | A named divergence of the save path: it applies the new preset and the tuning (`a_profile_save_applies_the_new_preset_where_managed_pauses`) |
| The same save over offsets another tool changed | Paused | The same (`a_profile_save_over_offsets_another_tool_changed_pauses`) |
| A status read after the driver's offsets changed outside OpenBlade (`startup.observeDrifted`, `sameDriftObserveOther`) | Marks Performance changed outside OpenBlade | Nothing: a status reads no driver; the next reconciliation marks it, and pauses as managed does |
| The unchanged source after such a change (`offsetsDrifted.powerUnchanged`) | Writes nothing, with Performance marked by the state read | Writes nothing, with nothing marked yet (`an_unchanged_source_over_changed_offsets_writes_nothing_and_marks_nothing_yet`) |
| A round trip through battery over a changed preset and offsets (`driftedOverBatteryRoundTrip`) | Paused on the return, the management relinquished | The same |
| `reapplyChangedSettings` after the driver's offsets changed outside OpenBlade | The offsets alone | Nothing until a reconciliation or a preset change marks it |
| `reapplyChangedSettings` after the preset changed outside OpenBlade | Not recorded | The preset and the tuning as one pair |
| The battery-boundary exit of owned HyperBoost | HyperBoost off, the battery preset, relinquish | The same (`hyperboost_lifecycle.rs`) |
| Thermal convergence (Maintain desired state) | The classifier compares the offsets and reconciles them | The refusal stays (D9) |
| The fan handback | The preset without GPU management | The refusal stays: the observed selector is kept |

A reconciliation that preserves drift (a report, a lease expiry, a power change, a
profile save, a resume) first takes one read-only observation of the GPU lane for
its drift decision (`thermal_gpu::Lane::observe`, through
`Transition::decide`, so both steps share it). It reads the offsets as managed
refreshes them on a state read (`Management::read`, only while the dGPU is active,
so an idle one is not woken) and returns them, with no verdict. The drift
tracker judges them (`Tracker::judge_gpu`, managed's
`PerformanceMatchesDesired` over the prior and the new desired tuning): offsets
that match neither the ones OpenBlade last confirmed (`Own::gpu`, set when a
GPU half is confirmed or found already applied, cleared when the management is
relinquished) nor the tuning the step applies mark Performance changed outside
OpenBlade, which pauses both steps with the existing exclusion. The mark is a
flag of its own, which only this comparison and a settled GPU half set and
clear: a preset reading, a settled preset write and a resume hold never clear it,
and a confirmed explicit `setGpuClockTuning` or a relinquish clears it at once, as
managed's confirmed scoped intent does. What the offsets are compared with is not
the lane's own cache, which every read, a resume and an abandoned call replace, so
the pause lasts through every later reconciliation until the offsets match again,
an overwrite or an explicit tuning applies over them or the management is
relinquished. Offsets the device shows none of (none, an idle dGPU's absent
cache, outside the envelope) are not a change, as in managed.

A GPU half that a step dropped at its bound, or that failed after the driver took
it, may have landed. Its target is kept as `submitted.gpu` and settles like a
preset setter's: the next observation that shows it adopts it as OpenBlade's own
(`a_dropped_submission_that_lands_is_not_a_change_outside_openblade`), another
tool's change after it still pauses
(`a_change_after_a_dropped_submission_landed_still_pauses`), and the next settled
half or relinquish clears it.

An observation that could not run (a call outstanding, no time left or a call that
outlived its budget) is no evidence either way, so the one decision refuses both
steps behind the thermal fence (`Exclusion::Unobserved`, the pending-write
message) and marks nothing; a later reconciliation observes afresh. Letting only
the performance step refuse would let the fan step, which runs later, write
beside it (`a_stalled_observation_refuses_both_steps_and_the_fans_do_not_write`).
The observation writes nothing, is bounded by the request, and applies only where
the class has a tuning (battery relinquishes and overwrites, as managed does). The
step that takes the GPU half reads the driver once: a performance-first
reconciliation's decision hands its offsets to the half, but when the fan step
decides first, the performance step has none and reads for itself. A startup, an
activation and `reapplyChangedSettings` overwrite drift and do not observe.

A resume hold covers a preset firmware may still settle into, so offsets alone
create none: GPU-only drift at a resume pauses without a hold, which is safe
because nothing is written either way, and the case is nearly unreachable (the
resume flag needs a power change inside the resume window). A hold that a preset
change created settles on the preset alone, where managed also requires the
offsets to match (`a_resume_creates_no_hold_for_offsets_alone`).

Two paths keep the GPU refusal because porting them needs a mechanism native
lacks. The convergence loop would have to read the driver's offsets in its
classifier and carry them in its ledger and its tombstones
(`gpu_clock_offsets: None` there), where its own write would otherwise be
judged without them. A fan handback carries the saved preset in its 0D/02 pair
and would need a GPU half of its own; managed preserves the management there,
and the reconciliation that follows applies the tuning, so a reconciliation's handback reply leaves out the sentence that the saved performance intent was
not applied when the lane is composed (`fans_first_hands_back_beside_a_saved_tuning`).

#### setGpuClockTuning

Managed `SetGpuClockTuningAsync` is the GPU half of a performance step and
nothing else: it writes no firmware row and no setter. Native runs it as one
thermal step under the gate (`Runtime::apply_locked`, `gpu_tuning_mutation.rs`):
the same caller, custody, fresh exact-device and controller admission, fan
release, write pause, and fresh reading of the pair and the adapter as every
native thermal request, then the GPU lane's own fence, abandonment check,
readback and stop-on-ambiguity. Its NVML calls are `thermal_gpu`'s and
`gpu_clock_offsets`'s; the replies use managed's scoped family with the subject
`GPU clock tuning` (`thermal_gpu::Subject`). The request decodes only a
well-formed `GpuClockTuningSettings` (offsets within the contract bounds) and a
defined lifetime, as managed's codec does.

| Managed (`ServiceControlRuntime.cs`) | Native |
|---|---|
| 2422-2427, power external and unchanged | The job's fresh class is PluggedIn or UsbC, else Blocked `GPU clock tuning requires a confirmed, unchanged external power connection.` |
| pending write confirmations | An unsettled thermal row pauses the request before the job (`write_pause`, its own reply); the GPU fence replies the pending-confirmation text |
| `GpuWriteBlockReason`: HyperBoost state confirmed | The pair is read for the request; a reading that fails is the shared `Current admission or independent readback did not complete` reply |
| active HyperBoost needs ownership | Active HyperBoost is admitted only when native owns it (`Storage::owns_hyperboost`, no later reading outside HyperBoost), else `GPU clock tuning requires confirmed OpenBlade ownership of active HyperBoost.` |
| restoration pending | Managed's HyperBoost journal that is not Relinquished, or that cannot be read, replies `HyperBoost restoration requires read-only reconciliation before GPU tuning.`; a native transition left unsettled is the row pause |
| competing or unverified controller | The capture's typed refusal replies `GPU clock tuning is blocked by a competing or unverified controller.` |
| `ApplyGpuClockTuningOutcomeAsync` | `Lane::prepare` with the firmware unchanged: a GPU whose driver refused clock offsets (managed's `ObservedOnly` tuning) replies Blocked `GPU clock tuning value is not supported by the verified capability table.`, `Matches` replies `GPU clock tuning is already confirmed.`, a submission still pending the pending-confirmation text, and a refusal as the lane reports it |
| 2498-2537, the fresh checks before the NVIDIA submission | The job reads the adapter again once the GPU half is prepared and refuses a class that moved (`Power or exact-device admission changed before GPU tuning.`), then re-runs the fence, journal and ownership checks (`RequestPermit::recheck_gpu_tuning`); the capture's admission is taken once more immediately before `Lane::complete` |
| 2546-2587, commit after readback | Once the readback confirms (an applied or an already confirmed result), the override managed stores: `PerformanceOverride { value: desired performance at this class, lifetime, customPerformance: desired, gpuClockTuning: value }`, through the override store, under the request's own write admission. It becomes the saved intent an owned HyperBoost exit restores. A store that cannot take it replies Failed `Confirmed hardware intent could not be committed: ...` |

The reply and the status publication follow managed: the request's own
publication carries the stored override, the desired performance it selects and
the offsets the half left confirmed, as the next `getStatus` does
(`gpu_clock_request::the_request_publishes_what_the_next_status_read_carries`).
After the submission the request finishes its readback and commit even if its
client disconnects (`serve_mutation` reads nothing while a request runs). The
managed vectors (`gpu-clock-tuning-vectors.json`, recorded by
`ServiceControlRuntimeTests.NativeGpuClockTuningVectors`) are replayed on the
native rig (`managed_gpu_clock_tuning_vectors_replay_through_the_dispatcher`).

Deviations from managed, each with its reason:

- Native writes no HyperBoost ownership journal. Managed replaces
  `RestoreIntent.GpuClockTuning` in its journal; native ownership is its own
  thermal history, and the override this request stores is the restore intent
  an owned exit reads.
- Managed's `Automation.PowerSource`, the class automation last applied, has no
  native counterpart. The class is the one the request's own reading found, and
  a reading that moves before the submission refuses it.
  The consequence: an override can be stored at a class whose saved destination
  is not what firmware holds, and the mismatch lasts until a reconciliation
  that finds a changed class or an explicit performance request applies it.
- No saved policy selecting a destination native can write (an unadmitted
  Custom, or a preset not eligible at the class) refuses the request before any
  write with `No supported performance destination is selected by the current
  power and profile policy.`: the override it stores carries that destination.
  Without a saved aggregate native resolves managed's safe-default presets.
- The status publishes the offsets OpenBlade manages, as for every GPU call.
  Managed also reports the offsets the driver holds while it does not manage
  them (the vectors' `Relinquished` rows); native publishes none then, and a
  `matches` request is judged against managed offsets only, so it needs
  OpenBlade to have managed them first.
- A GPU call that outlives its budget replies Failed and indeterminate before
  the request's deadline and stores nothing; managed has no such budget. The
  call finishes on the worker, the writers stay fenced until it ends, and an
  abandoned call begins no NVML write it had not begun
  (`an_abandoned_call_submits_nothing_late`).
- A client cannot cancel a native request, which runs to its end whatever its
  client does; the job's cancellation is the request's drop (its deadline) or
  Stop. `refusal_before_submission` (unit-tested) gives the cancellation its
  managed text and precedence at the recheck, and a dropped request submits and
  stores nothing (`a_dropped_request_submits_nothing`).
- A stored GPU tuning no longer blocks the next HyperBoost entry or a
  reconciliation: the entry is admitted as managed's is, and a reconciliation
  applies it ([below](#reconciliation-with-a-saved-gpu-tuning)).
- Refusal order differs where a refusal needs no reading. Managed classifies the
  power source first. Native admits the competing controller, the unsettled-row
  pause and the owned Fan Stop release before the job reads the adapter, so with
  a battery adapter and a competing controller the reply is the controller's,
  and with an unsettled row the pause's (`combined_refusals_keep_natives_order`).
  A Windows power kind that is not external, or an adapter that classifies
  nothing, replies the power refusal. Each native text is managed's literally.
- Native-only replies: `HyperBoost ownership changed before GPU tuning.` when
  ownership ends between admission and submission, and, without a composed GPU
  lane, managed's unsupported text before any admission check, where managed
  checks capabilities after admission. A GPU-only half that returns no result
  is reported not applied unless the offsets already matched
  (`half_reply`).
- The lane's own pending reply (`Prepared::Pending`) is reachable only when a
  submission starts between the fence and `prepare`; the fence refuses every
  case a test can reach, so that arm is a guard.
- Native counts an NVML submission as the core and memory sets; the vectors
  compare whether any was made.

## Saved profiles (`service-profiles-v1`)

`service-profiles-v1` adds `updateProfiles` on top of the temporary-charge
lane. It is a candidate source composition like the others: not selected,
installed or published, and exact RZ09-0581 only. Saving profiles writes no
mailbox command.

The typed model, codec and validator are in
`rust/crates/openblade-domain/src/profile_set` (feature `profile-set`):

- `model`, `decode`, `encode`, `json`: the whole managed `ProfileSet`, bound
  and written by `System.Text.Json` rules. The reader keeps member order and
  number text; the writer reproduces `ProfileStore`'s bytes (CRLF indentation,
  default encoder escapes, shortest round-trip doubles, the computed
  `isConfigured` and `effectiveOffsets` members).
- `normalize`, `lighting`, `resolve`: `ProfileStore` normalisation, lighting
  well-formedness and application-override resolution.
- `policy`, `validate`: `ProfileValidationPolicy` and `ProfileSetValidator`
  with managed's messages. The policy is built from
  `Capabilities::rz09_0581()`, the capabilities the managed battery and
  lighting factories admit for that model.
- `document`, `preferences`: `ProfileStore.ReadDocument` and
  `BatteryConfigurationStore.ReadPreferences` for schemas 1 to 29, and the
  documents managed writes back.
- `migrate`: the rewrite `BatteryConfigurationStore.LoadCoreAsync` makes when
  the store opens, for a committed aggregate and for the schema-less legacy
  profile. See [Migration when the store opens](#migration-when-the-store-opens).
- `update`: the intent half of `UpdateProfilesAsync`.

Profile schema 28 adds an optional `coolingPad` to each power profile and
application override. The settings type is `openblade_domain::cooling_pad`;
`profile_set` refuses an entry that is not a `CoolingPadSettings.IsProfileEntry`,
refuses any entry below schema 28, omits an absent one and lets an application's
entry replace the baseline's whole. The native Service reads, keeps, publishes
and writes back these settings; a build with `service-cooling-pad-v1` also
applies them ([cooling pad](windows-native-cooling-pad.md)). A status leaves out
an entry that is refused. The lanes without `service-profiles-v1` keep a schema 28 entry verbatim
without checking its values, as they do for `thxAudio`.

Profile schema 29 and override schema 11 add Custom GPU Boost. A document of an
older schema that holds it is refused as invalid, by level or by name and in
any letter case, as managed `CustomPerformanceSettings.ContainsGpuBoost` finds
it. RZ09-0581 does not offer GPU Boost, so validation refuses to save it there.

A request is handled in managed's order:

1. The frame is decoded and admitted as `IpcMessageCodec` does. A frame it
   refuses closes the connection with no reply.
2. The set is normalised, validated as stored intent, and its changed thermal
   intent is validated against the device. A refusal is managed's `Failed`
   reply, `The requested intent was rejected: <message>`, and nothing is
   written.
3. A set whose status would no longer fit one frame is refused the same way.
   See [Status frame limit](#status-frame-limit).
4. The intended documents are read with the reader this service uses on
   every later request and when it starts. A set that reader would refuse is
   answered `Failed` and nothing is written, so the service never stores what
   it cannot read back.
5. The aggregate is replaced in one recorded transaction: an exact backup of
   each document, then `battery-configuration.commit.json.recovery-required`,
   then profile, preferences and marker, then managed's verification: the
   store holds exactly the intended bytes and they read back as the admitted
   set. The preferences bytes are carried over unless reading them migrated
   something. The record and backups are removed only after the verification.
6. The reply is `Stored` with
   `Profiles stored without automatic hardware application.`, and the saved
   set is published to the owner at the next status revision. A save that
   finished after the frame deadline is answered all the same.

If a replacement or the verification fails, the exact prior documents are
restored and the reply is `Failed`. If the restore or the record removal
cannot be confirmed, the record and backups stay, the store is quarantined,
and later requests are `Blocked`. As in managed, nothing recovers a recorded
transaction after a crash; the record preserves the aggregate until it is
reviewed.

A staging file is different from the record: it is never evidence. The
store's replace writes `<name>.pending` and renames it over the document, and
leaves that file where the rename fails. The transaction takes the stage of a
failed write back itself. Before it starts, and only when no record exists, it
also removes any stage left under a name it is about to write: the three
documents, the record and its backups. A crash between creating the record's
stage and renaming it therefore blocks nothing, as in managed, whose stages
carry the transaction identifier and are only ever deleted. If a leftover
stage cannot be removed, the reply is `Failed` and says so, nothing is
written, and the next request tries again. The store's replace itself is
unchanged: a failed `manual-overrides.json.pending` and a pending journal stay
on disk as the evidence the handback to managed preserves, and the installed
store refuses to discard either.

### Status frame limit

Every status carries every saved profile, and a status over 64 KiB reaches no
client. Managed `EnsureProfilesFitStatusFrameAsync` therefore refuses a save
before anything is written, and so does native
(`service_status/profile_frame.rs`), with managed's message and `Failed`
status. The check only refuses, so it has no feature of its own.

A reply or event that does not fit a frame ends only its own connection, as
managed `WriteServerFrameAsync` does: the Service stays up, a subscriber whose
event does not fit is dropped, and later requests are served, so a smaller
`updateProfiles` repairs the state. Only a value that cannot be serialized ends
the Service. Saved profiles and lighting are published to their owner alone, so
the start's self-probe and every other reader still get a status.

The frame is the status event this service would write, length prefix
included, at most 65,536 bytes less managed's 2,560 byte reserve. It is this
user's current status with the requested profiles, and with what can take more
room later:

- the largest lighting among the saved profiles, application overrides, and
  the current confirmed, desired and overridden lighting, carried as all three
  current ones;
- the largest fan control among the same places, carried as the desired one
  and the temporary override;
- an identified laptop's capability record, where the laptop is not verified;
- in a build with `service-cooling-pad-v1`, the largest `coolingPad` member
  (`largest_status_value`): full curves, every optional value and a message of
  its greatest length.

A set that does not fit is still stored when its frame is no larger than the
saved set's, so a set already over the limit can be edited or made smaller. A
save measures at most twice.

The reserve covers the rest a later status adds: confirmed values, firmware,
battery health, live readings, temporary overrides, the message and the
observation members. Native publishes no `cpuTuning` status. A change that
publishes it, or another large member, must add its largest form to the
measurement.

Deviations from managed:

- The sizes differ, so the two Services do not switch at the same byte. Native
  measures its own status, which holds raw UTF-8 where managed's
  `System.Text.Json` escapes a non-ASCII UTF-16 unit to six bytes, and it has a
  different member set. Over ASCII application profiles the two limits are
  within six profiles of each other: a native status with little in it, without
  a cooling pad, admits four more than managed's.
- Native compares whole frames where managed compares the profiles' JSON plus
  three times the largest lighting.
- Managed's measurement holds no fan control, capability record or cooling pad
  status beyond the current status's. Native's largest pad status is about
  4 KB, so a build that serves the pad admits about three application profiles
  fewer than one without it.
- Saving lighting by hand is not measured, as in managed: an override larger
  than every saved lighting is counted only from the next save. If it no longer
  fits, status reads and subscriptions get a closed connection until the
  override is cleared or the profiles are made smaller, and the Service stays up
  to take either request.

`profile-frame-limit-vectors.json` records managed's answers around its limit
(`ServiceControlRuntimeTests.NativeProfileFrameVectors`), and the native test
replays them.

Managed is the reference, and five shared vector files under
`tools/openblade-windows-host/tests/data` pin it:
`profile-set-vectors-v29.json` (decode, validation, reply and stored bytes),
`profile-aggregate-vectors.json` (loading and migrating schemas 1 to 28),
`profile-migration-vectors.json` (what opening the store leaves on disk),
`profile-ordinal-ignore-case.json` (the comparison that finds duplicates) and
`profile-capabilities-rz09-0581.json`. The managed tests
`ServiceControlRuntimeTests.NativeProfile*` record every expectation from the
IPC codec, the production validator, `UpdateProfilesAsync` and
`BatteryConfigurationStore.LoadAsync`, and verify the same files the Rust
tests read. RZ09-0528 has its own `profile-capabilities-rz09-0528.json`; see
[Native exact-model contracts](windows-native-model-contracts.md#rz09-0528-capabilities-and-profile-rules).
To regenerate after a managed change, set
`OPENBLADE_REGENERATE_NATIVE_PROFILE_VECTORS` to that data directory and run
those tests.

Differences from managed:

- With `service-profile-triggers-v1`, an edit that changes the active
  application profile's intent applies the saved performance, fan and battery
  settings, and its lighting with `service-lighting-restore-v1`, as described
  in [Request-driven reconciliation](#request-driven-reconciliation). Without
  that feature an edit applies nothing.
- Member names are matched exactly. Managed's IPC reader ignores letter case;
  the Tray writes camelCase.
- Duplicate application executable paths and THX rule names are found by
  `ordinal_case::same_ordinal_ignoring_case`, which is managed's `OrdinalIgnoreCase`
  as a table: one character against one, never an expansion (a sharp s is not
  `SS`) and never an ASCII letter for a character outside ASCII (a dotless i
  is not `I`). A managed test records every set of characters the comparer
  holds equal in `profile-ordinal-ignore-case.json`, and the Rust test checks
  every character against it. The table is managed's as of the .NET runtime
  that recorded it. When a newer runtime joins more letters the managed test
  fails; record the vector again and run the domain vector tests with the
  same variable set to rewrite `ordinal_case/folds.rs`. The native driver-trust,
  PawnIO, NVML, display-brightness and THX admission checks compare with the
  same table.
- The saved aggregate's reader and the match of the foreground application
  against a saved profile still use the Windows ordinal comparison, as the
  earlier lanes do. It keeps apart some pairs managed joins (final sigma, the
  micro sign, title-case digraphs, Cherokee, Georgian and letters outside the
  basic plane), so an application profile saved under one of those spellings
  is not matched by the other. A set is refused before it is written if that
  reader would not accept it.
- Two `Failed` replies have no managed counterpart: the set this service's
  reader would refuse, and the leftover staging file that cannot be removed.
- A request that waits longer than the frame timeout behind another mutation
  is closed without storing anything. Managed waits.
- An application override that selects fan Stop without fan settings closes
  the connection. Managed throws a `NativeComponentException` there and sends
  no reply either.
- A keyboard sequence is checked against the six by seventeen grid only.
  Managed also knows three layouts with their own key maps; a set naming one
  is refused as malformed lighting rather than as a different layout.
- Executable paths follow `Path.GetFullPath` as the vectors record it: a
  `\\?\` or `\??\` path is stored as written, a `\\.\` device path keeps
  its prefix and is otherwise normalised like any other. Two cases depend on
  the machine and are not modelled. A path with an 8.3 short name that exists
  on disk is accepted; managed expands it and refuses the path as not
  normalised. A reserved device name such as `NUL.exe` is accepted, as on the
  Windows 11 build that recorded the vectors; an older Windows maps it to
  `\\.\NUL` and managed refuses it there.
- Battery Saver fan stop cannot be newly enabled, because this composition has
  no Fan Stop guardian; `setBatterySaverFanStop` refuses it the same way
  (`service-fan-stop-v1`). Managed allows it once Fan Stop is admitted at
  run time.
- A request from another session, or while a thermal submission needs
  reconciliation, is refused as every installed mutation is (closed
  connection, or `Blocked` with the reconciliation reason). Managed stores
  profiles in both cases after its own session check.
- Each document is staged as `<name>.pending` by the store's replace
  primitive instead of a `.stage` file, the transaction identifier is the
  digest of the change instead of a random GUID, and the record lists file
  names instead of full paths. Only the record's presence is ever read. The
  fixed stage name is why a leftover has to be removed before the next save.
- A failed transaction is reported in native words. Managed's text comes from
  the .NET I/O exception.
- The published status carries no `Profiles stored...` message.

An older aggregate is migrated when the store opens, as described next. An
absent aggregate is still materialised from the safe defaults by the first
save.

### Migration when the store opens

Managed migrates when it loads the configuration, not at the first save.
`BatteryConfigurationStore.LoadCoreAsync` (`BatteryConfigurationStore.cs:349-417`)
writes the aggregate back through `SaveConfigurationTransactionAsync` whenever
`ReadCommittedSnapshot` reports a migration, and always for a legacy candidate.
Native does the same when `Storage::open_with` runs. Called once from
`thermal_storage.rs`, `profile_storage::plan_migration` decides, reading only
the configuration documents and the record, whether the open writes a
migration, and `Planned::write` writes it. Only `service-profiles-v1` has the
call. The other lanes still refuse schema 24 and older and the legacy profile,
and write no profile document.

The open runs its pending checks first: pending override or journal evidence
and a recovery-required record. An open that writes no migration, because the
aggregate is current, absent, refused, or one this service could not read back
once migrated, keeps the order it had before migration existed: the aggregate,
then the override document, then the journal. A refused aggregate is the
answer, and the journal is not read.
`a_refused_aggregate_is_answered_before_the_override_or_the_journal` pins that
on every lane, and
`an_aggregate_no_migration_writes_is_refused_before_the_override_or_journal`
pins it for an aggregate managed would migrate but native refuses.

An open that writes a migration admits the override document and the journal
first, then writes the migration, then admits the migrated aggregate. When
either of the first two is refused, the configuration documents are not
written. Before its first backup, `Planned::write` reads the three documents
again; if another writer changed them after the plan, the open fails with
`The saved configuration could not be migrated to the current schema. It is
unchanged.` and writes nothing, so the transaction never backs up or restores
planned bytes over newer ones, and the next open plans from what is stored
then (`documents_another_writer_changed_after_the_plan_are_left_unchanged`).
A change after that read falls to the transaction's own checks, as a save's
does. That open is not read-only: its journal read is the one every open
makes, and the journal store's read authenticates the rows, can fail fatally on
the owner binding and can publish a pending roll. Managed's `ReadContextAsync`
loads the battery store first and its overrides after, and quarantines an
override document on its own; native refuses that whole open, so migrating
first would only rewrite an aggregate the service still could not use. The
record check also makes the record guard inside `plan_migration` unreachable
from this call site, which holds only while the call stays after those checks;
`pending_override_or_journal_evidence_keeps_an_older_aggregate_untouched` and
`an_override_or_journal_the_open_refuses_keeps_an_older_aggregate_untouched`
pin the placement.

Two sources migrate, through `profile_set::migrate`:

- A committed aggregate at schemas 1 to 29 that `read_aggregate` reports as
  migrated: every schema below 29, and a schema 29 aggregate that
  normalisation changes. This is managed's chain. `ProfileStore.ReadDocument`
  (`ProfileStore.cs:182-310`) rejects lighting and cooling pad members newer than the document
  (`:205-216`) and normalises the battery profile
  (`NormalizeLegacyBatteryProfile`, `:384-437`), taking the protection default
  from the preferences below schema 11 (`:228-234`). It clears Windows power
  modes below 12, migrates the per-profile modes of 12 to 14 and clears any
  left at 15 and later (`:235-252`, `:492-553`). It clears application
  profiles and display brightness below 22 (`:253-256`, `:359-372`), holds
  schemas through 17 to the 50 to 80 percent grid (`:291-294`, `:374-382`),
  clears Battery Saver fan stop below 23 (`:295-303`) and keeps schema 26's
  independent intent (`:304-307`). `BatteryConfigurationStore.ReadPreferences`
  (`BatteryConfigurationStore.cs:573-686`) drops the protection setting, sets
  Maintain desired state with the disclosure pending below 16, defaults Fan
  Stop below 24, derives its cutoffs at 24, and re-enables experimental
  features.
- The schema-less legacy profile: `profiles.json` alone, with exactly
  `pluggedIn`, `battery` and `batteryPolicy` (`ReadLegacy`, `:525-571`). A
  power profile has exactly `performance`, `fans` and `lighting`; lighting has
  exactly `effect`, `color` and `brightness`; a color has any of `red`,
  `green` and `blue`, and an absent one is 0. Every value is a JSON number
  that fits a 32-bit integer, and a color or brightness also fits a byte, so
  `-0` is zero and `"80"`, `80.0` and `8e1` are refused. `temporaryFullCharge`
  must be `false`. The limit must be 50 to 99 for `BatteryPolicy` and then 50
  to 80 in steps of 5. USB-C takes the safe defaults and battery protection
  defaults to on. The preferences are the defaults with Maintain desired state
  and the upgrade disclosure pending (`:354-362`). A lone profile that declares
  a schema is incomplete, or future above 27, as managed reports it.

The documents are the bytes `SaveConfigurationTransactionAsync` writes
(`:696-702`), and they go through the save's recorded transaction above: an
exact backup of each existing document, the record, profile, preferences and
marker, verification, then removal of the record and backups. The originals
stay on disk until the migrated bytes are verified. Managed leaves only the
three documents behind, and so does native; managed's backups and stages carry
a random transaction identifier, native's the change digest and `.pending`.

Everything else is left exactly as stored for the reader to admit or refuse: an
aggregate managed preserves (a future schema in any file, a missing file, a
marker of other bytes, a mixed or an invalid document), a recorded
transaction, an absent aggregate, and one this service's reader would refuse
once migrated.

A crash at each durable step leaves:

- In a backup's stage or backup, or the record's stage: the documents
  untouched and no record. The next open removes the stage, reuses an exact
  backup and migrates.
- After the record lands, through every document replacement and the marker
  (the commit), until the record is removed: the record, exact backups, and
  each document holding its prior or its migrated bytes. The store stays
  closed and nothing is touched, as managed's `CheckRecoveryRequired` does.
- After the record is removed: the migrated documents and possibly some exact
  backups, which nothing reads. The store opens. Nothing collects those
  backups later, as managed's are never collected either.

A failure that does not stop the process restores the prior documents, and
the open fails:

- A migration the store read back as other bytes is managed's verification
  failure. `VerifyIntendedAggregateAsync` throws `InvalidDataException`
  (`BatteryConfigurationStore.cs:914-932`), which `IsRecoverable` admits
  (`:1344-1349`), so `LoadCoreAsync` quarantines the aggregate (`:403-438`).
  Managed keeps the quarantine while that user's context stays active:
  `ActivateUserAsync` keeps an active same-user context and loads the
  configuration again when the user activates after another user
  (`ServiceControlRuntime.cs:1456-1487`). Native refuses the open with
  managed's quarantine text, `OpenBlade preserved an unsupported or invalid
  configuration. ...`, and holds one entry on the service runtime's thread:
  the user's SID and the change, the digest of the stored and migrated bytes.
  A later open of that user's store with the same bytes is refused the same
  way without a write. The hold ends when another user's open succeeds, as
  managed loads the held user's configuration again only after another user
  activates, or when the process exits. Another user's refused open leaves it,
  and a successful one forgets it whether or not it migrated anything
  (`only_another_users_successful_open_forgets_a_hold`). Because
  the change is keyed by content, other bytes in the same store are another
  change, which is attempted and takes the hold's place, and another user's
  byte-identical store is attempted too. The runtime serves one user at a
  time, so one entry needs no cap. `ProtectedFiles::replace` reads back each
  file it writes and fails on a disagreement (`thermal_native.rs:418-420`),
  so on real storage the hold engages only when the transaction's own
  verification then reads other bytes, as when another writer changes a
  document between them.
  `a_migration_another_writer_changed_is_restored_and_held_on_real_files`
  pins that on real files.
- Any other failure, an I/O error before or after the record, fails the open
  with `The saved configuration could not be migrated to the current schema.
  It is unchanged.` Managed's load throws its I/O exception there, and the
  next request tries again: `ControlRequestHandler` activates the user for
  every interactive request (`ControlRequestHandler.cs:211-241`).
- If the restore cannot be confirmed, the record stays: `Configuration
  transaction recovery is required. ...`, and every later open is refused.

Schemas 25 to 27 used to open without a write. Now a migration of them, or of
any older aggregate, that cannot be written fails the open, and every thermal,
fan, battery and profile request answers from that failed open. A failed open
is not kept, so each request opens again and retries an I/O failure, as
managed's next request retries its load. One attempt makes up to 14 durable
writes and leaves the prior aggregate. A stage that cannot be removed, or
another file under one of the change's backup names, fails every attempt the
same way until it is removed. The only failure managed holds, the
verification failure, is held as described above.

`profile-migration-vectors.json` holds 128 cases recorded from
`BatteryConfigurationStore.LoadAsync` by
`ServiceControlRuntimeTests.NativeProfileMigrationVectors`: every schema from 1
to 28, schema 29 left alone and schema 29 rewritten, boundary values, 54
legacy profiles and the envelopes managed preserves, each with the files left
on disk and their digests. Ten rows carry `nativeDifference`: managed's
outcome is still their expectation, and the native readers pin their own
refusal with the files untouched. The domain test `profile_migration_vectors`
migrates every case the payload reader sees. The host tests in `profile_migration_tests.rs` open the
store on every case and compare the files, fail and crash each write, and
repeat the open; four real-file tests run through `ProtectedFiles` with the
injected verifier. Both readers refuse a malformed or unknown row.

Differences from managed:

- An absent aggregate is not materialised at open; the first save does it.
- A migration that `thermal_storage::aggregate` would refuse once written is
  not written, so a schema 24 or older aggregate in that state keeps the store
  closed where managed migrates it. Duplicate application paths are compared
  as managed compares them, so this needs another disagreement between that
  reader and `read_aggregate`.
- A document with a duplicate member that also declares a future schema is
  refused as invalid by the domain reader; managed names it a future schema.
  Both leave the files untouched and the store closed.
- A lone profile with a duplicate member and a schema version is incomplete
  to managed and invalid to `profile_set::migrate`. The host's inspection
  names it as managed does, and both leave it untouched. Pinned by the
  `legacy duplicate member with a schema version` row.
- Some nulls managed reads and then discards or migrates are refused, with the
  files untouched and the store closed:

  | Shape | Schemas |
  |---|---|
  | `applicationProfiles: null` | 2 to 14 |
  | `[null]`, or an entry whose `overrides` or `executablePath` is `null` | 2 to 21 |
  | an entry whose `name` is `null` | 2 to 21 |
  | `windowsPowerModes: null` | 2 to 14 |

  Managed discards application profiles below schema 22 and migrates or
  discards Windows power modes below 15 (`ProfileStore.cs:235-256`,
  `:492-553`), then migrates the aggregate; the native decoder refuses the
  null first (`profile_set/decode.rs:698-705`). From schema 15 managed
  quarantines a null list and null power modes, and from 22 a null entry, as
  native does. Nine `nativeDifference` rows pin the shapes, and ordinary rows
  pin the schema 15 and 22 boundaries.
- The store's own reader (`thermal_storage::aggregate`) refuses a current
  aggregate whose application profile omits `enabled`; managed defaults it
  to `true`. This predates the migration and is unchanged here.

Packaging refuses this composition. `build.rs` gives a build with
`service-profiles-v1` the temporary-charge capabilities followed by
`service-profiles-v1`, and both package readers (`native_package.rs`,
`WindowsNativePackage.RequireCapabilities`) refuse that feature and that
capability by name, whatever else a record claims. A profile-serving image
cannot be packaged, bound or installed, as the temporary-charge composition it
extends or as anything else. Tests on both sides pin the refusal. Admitting it belongs to the packaging stage.

### Active application profile

Resolution of the active application profile is ported. The installed Service
resolves every request's profile layer through it (see below). With
`service-profile-triggers-v1`, a changed foreground report, a report while the
session owes a reconciliation and a save that changes the active
application's thermal intent apply the saved intent
([Request-driven reconciliation](#request-driven-reconciliation)), and the
origin tick applies it after a resume, a Windows power-kind change or lease
expiry ([Lifecycle reconciliation](#lifecycle-reconciliation)).
`openblade_domain::application_context` holds managed `ProfileAutomationState`'s
selection rules over borrowed rules: the first enabled rule whose path matches
a report (`SetApplicationContext`, `ProfileAutomationState.cs:216-236`), the
update that keeps the active pair only while an enabled rule with its id still
holds the reported path (`UpdateProfiles`, `:130-143`), the rule whose overrides
apply (`GetApplicationOverride`, `:632-641`) and the save path's
`activeApplicationIntentChanged` predicate (`ServiceControlRuntime.cs:2116-2119`).
`profile_set::application` binds them to the typed set with managed's
`OrdinalIgnoreCase` table.

`resolve` takes both power sources managed reads and the confirmed firmware
state `Resolve` reads. The state source, `ProfileAutomationState.PowerSource`,
selects the override, `EffectiveLaptopBehavior` (`:99-110`) and
`DesiredBattery`'s protection (`:84-89`). `Resolve` starts from
`observedPowerSource ?? PowerSource` (`:322-344`), and `ResolveAutomationDesired`
passes `ExternalUnknown` whenever `ProjectUnclassifiedIntent` holds
(`ServiceControlRuntime.cs:19483-19490`,
`ServiceControlRuntime.UnclassifiedExternalPower.cs:151-152`), even while an
explicit unclassified override leaves the state source classified. So the
resolved profile follows the projected source and the behaviour follows the
state source. On `ExternalUnknown` that profile is `CreateObservedFallbackProfile`
(`:554-561`) with no override: confirmed performance, fans and lighting, each
falling back to the saved USB-C value, the confirmed Custom settings only, and
`DesiredBattery`'s protection. A USB-C edit therefore changes the desired state
on unclassified power wherever the matching confirmed member is unknown, and
`UpdateProfilesAsync` acts on that change: it skips the lighting restore
(`ServiceControlRuntime.cs:2121-2122`) and pauses an armed fan stop (`:2154`).

`desired_intent` is the profile layer of `Resolve` for every
`DesiredDeviceState` member, with each setting's source. It is the predicate's
desired term only while no manual override, recovered HyperBoost intent or
temporary battery override is active. A save that changes only display, THX
audio or the gaming-mode key policy is no change; removing an override equal
to its base is one.

An active override can hide a profile change or add one. A persistent Silent
override over an edited rule preset leaves managed's desired state unchanged
while the profile layer changes. A persistent Custom override without levels
takes the profile's Custom settings even when the profile preset is not Custom
(`:391-398`), and the legacy GPU offset move runs only after those layers are
chosen (`:400-415`). The wiring slice composes the full term from the profile
layer. It layers performance, fans, fan control, lighting and battery over each
member's `Setting::source`. It takes Custom settings and GPU tuning from the raw
`Resolution::profile`, not from `DesiredIntent`, layers the overrides over them
and then reapplies the move with `gpu_clock_settings`. When neither an override
nor the profile carries Custom levels, the confirmed levels and then managed's
default follow, as `DesiredIntent::custom_performance` does (`:391-398`). It puts
fan control into an override's mode with `with_mode`.

The replay's `application_runtime::Lease` uses the same selection rules, and
`Lease::rule` also requires the pair to be retained by the current rules, so a
caller that changes rules without `Lease::update` gets no overrides.

The installed Service composes over the same resolution.
`thermal_mutation::Runtime` keeps the latest admitted report with its lease as
a `thermal_storage::Foreground`, the active pair the report selected
(`Storage::select_application`, `ApplicationContext::report`, under the
mutation gate). A save retires the pair through `ApplicationContext::update`
(`Storage::retain_application`) and never selects. Each request step reads the
aggregate once into a typed `ProfileSet` (`Storage::profile_layer`), uses the
pair only while the saved rules still retain it
(`ApplicationContext::retained`), and resolves the step's power class with
`application::resolve` (`ProfileLayer::at`). `Storage::desired`,
`gpu_incomplete`, `custom_unsupported`, `desired_fan` and
`desired_manual_fans` take that one `Resolution` and layer the overrides over
it: a persistent performance override (source 4), then a temporary one (3),
then the resolved profile, sourced from the application (2) when its override
sets the preset, the Custom levels or the GPU tuning, as managed's
`DesiredDeviceState.Performance` does, and from the power profile (1)
otherwise. Fan intent
is an unexpired temporary fan override, then a persistent one, then the
resolved profile's fan control, or the legacy default for its mode.

The layer is resolved again only where the step re-checks saved policy:

- A thermal request resolves once, before it stores its override. A
  document the domain decoder refuses then stores nothing, as on the fan
  path.
- A thermal pair resolves again only when the power class changes between
  its setters (`destination_holds`, through `PowerFence::admits`). A profile
  edit during a pair on one class does not stop it, as before.
- A fan operation re-checks saved policy before each setter in
  `FanPermit::authorize`. It resolves again on the first check and whenever
  the policy digest changed, so a profile edit during a fan request stops it.
  Its `destination_holds` also runs only on a class change between setters,
  as for a thermal pair.

The profiles are decoded from the committed `profiles.json` bytes with the
domain's ordered reader (`typed_profiles`), never through a `Value`. This
host's serde_json keeps no member order, so a `Value` writes members
alphabetically. The decoder needs a lighting `kind` discriminator first, as
managed does, so a round trip would refuse every saved Static, Breathing or
other effect with members after `kind`. Schema 26 gets the same
`PreserveLegacyIndependentProfileIntent` on the typed set that `aggregate`
applies to its `Value`. The domain decoder also refuses what managed
`ProfileStore` would not bind, such as an unknown member, so such an
aggregate resolves nothing and every profile read fails closed. The decoder
also binds a number written as a JSON string, as managed does: a saved fan
control with `"fixedSpeedRpm": "03700"` resolves to 3700, where the earlier
reader passed the stored member to `validate_settings`, which refused it.

Native applies no profile on unclassified external or unknown power, where
`Resolve` takes `CreateObservedFallbackProfile`: there only explicit overrides
select a destination, as before. It has no recovered HyperBoost layer either.
It never selects HyperBoost, and a resolved battery preset under confirmed
HyperBoost is refused as `Plan::NoDirectPath` (Blocked, "Leaving HyperBoost
for a battery preset needs the HyperBoost restore sequence, which this build
does not submit; no thermal setter was submitted."), whichever layer selected
it. With `service-thermal-hyperboost-exit-v1` it runs the restore recipe
instead, whichever layer selected it.

As in managed, a save that gives the active rule's path to a new id leaves no
application profile active until the next report selects the new rule.

The active pair keeps the reported spelling of the path, not the rule's. That
is visible only in the state: path comparison ignores case, so no resolved
output depends on it. A case-only change to the rule's path kept the selection
before this port too. What changed in the replay is the next report: it now
renews the lease, as managed's `SetApplicationContext` returns no change, where
the replay used to record a change.

`profile-resolution-vectors.json` pins it. `NativeProfileResolutionVectors`
drives `ProfileAutomationState` through reports, updates, power changes and
the unclassified projection, with and without manual fans on limited power and
confirmed firmware state. For each step it records the profile `Resolve` starts
from (on `ExternalUnknown`, the fallback profile, read through reflection),
`Resolve` with no manual override, and the behaviour. Each update step also
records the save-path predicate over that `Resolve`. Separate rows drive the
real `UpdateProfilesAsync` on classified power, recording its inputs and
whether the full transition ran. On unclassified power that transition never
runs, so the update steps are the evidence there. The Rust reader computes the
desired term with `desired_intent` and checks it against managed's.

Differences from managed:

- A reported path not already in `NormalizeExecutablePath` form is refused.
  Managed's IPC codec refuses the same paths (`IpcMessageCodec.cs:288-291`,
  `:1180-1194`), so this differs only for an in-process caller. The native
  check does not expand an 8.3 short name (`profile_set/text.rs:94-97`), so it
  accepts a short alias that managed would expand when it exists on disk.
- `desired_intent` is the profile layer only. The host adds manual overrides,
  recovered HyperBoost intent and the temporary battery overrides and full
  charge as described above.
- `ChangePowerSource`'s other effects (`ProfileAutomationState.cs:179-200`),
  expiring transient manual overrides and cancelling a temporary full charge
  on battery, are not ported; they belong with the host's overrides. The
  vectors record its return value, which the reader checks.
- The replay matches paths with the Windows ordinal comparison, as noted
  above; the typed binding uses managed's table.

### Request-driven reconciliation

The Cargo feature `service-profile-triggers-v1` composes it. No packaged
composition implies it, and both package readers (`native_package` and
`WindowsNativePackage`) refuse it by feature name and by its `build.rs`
capability marker: no packaging stage has admitted it, and its lifecycle
reconciliation is not validated across a physical sleep and resume.
Without it, `updateProfiles` stores profiles only and
`reportApplicationContext` records the report only, as before the feature
existed.

With it, three requests apply saved intent, as managed
`ApplyFullTransitionAsync` does, for performance, fans, the charge limit and
battery protection (`Runtime::reconcile_locked` in `request_triggers.rs`):

- A foreground report (`Runtime::application`, managed
  `ReportApplicationContextAsync`) that changes the active pair. The reply is
  "The active application profile was recorded." followed by the hardware
  result. A stale sequence of the same reporter replies Stored "A stale
  application context was ignored."; a renewal of a reconciled pair replies
  Stored "The active application profile lease was renewed." or "No
  application profile is active." and applies nothing. A reporter outside the
  active local session is Blocked "Application context requires the active
  local Windows session."
- A report while the pair still owes a reconciliation. A `(sid, session)` owes
  one at every class from Service start and after each change of its active
  pair or saved thermal intent (`Runtime::debts`, `Debt`). A refusal before any
  step (unknown Windows power, a refused admission, a fenced store, a pending
  GPU clock confirmation) reads no firmware and leaves the debt as it was.
  Every reconciliation whose steps ran settles it, as managed attempts each
  change once, with one exception: when each step that needed a change was
  confirmed or was refused for a cause that may clear by itself
  (`Stepped::transient`: the measured pace, an adapter not classified yet, a
  store or profile read that failed, or time or admission that ran out before
  the intent row), no row of it was possibly submitted and the store is not
  fenced, the debt stays owed for at most two later reports (`RETRIES`). One
  change therefore reads firmware for at most three reconciliations, though a
  renewal arrives every 5 s; an unbounded debt would read firmware and draw
  transaction pairs on each one. A fresh Service holds no temporary override,
  so none is replayed.
- A profile save (`Runtime::save_profiles_locked`, managed
  `UpdateProfilesAsync`) while an application profile is active, when the save
  changes the active id or the performance, fan or battery members at a class
  fresh Windows power admits (`SaveIntent::applied_changed`, over managed
  `activeApplicationIntentChanged`). The reply is "Profiles were stored."
  followed by the hardware result. A member an explicit override decides is
  masked, so an edit under that override is no change. With
  `service-lighting-restore-v1` the lighting counts too, and with
  `service-one-shot-laptop-controls-v1` the function-key mode, Gaming Mode and
  startup animation. A save that changes nothing else, such as the Gaming Mode
  key policy, has nothing native applies and replies Stored
  "Profiles stored without automatic hardware application."
  The save owes its changed classes together with any debt from before it. A
  step whose reading finds a class the save did not change writes nothing and
  leaves the earlier debt as it was; otherwise the earlier debt is settled only
  when a step's reading found one of its classes, since the steps there apply
  that class's whole saved intent.

Each trigger takes the mutation gate first and refuses (Blocked, nothing
recorded or stored) when its deadline passed while it waited. It applies only
when fresh Windows power is known and fresh admission holds (managed's
classified `ActivePowerSource`, `DeviceVerified` and `!WritesBlocked`);
otherwise the reply is the stored one. A report to a fenced store replies
Blocked with the store's reconciliation reason.

#### Low-power deferral

Managed `ApplyFullTransitionAsync` checks the `LowPowerGate` before any device
access and returns Blocked "Lighting intent was stored and will be applied
after standby." (`DeferLightingIntentForLowPower`), and each thermal write
checks it again (`ScopedThermalWriteBlockReason`). Native refuses the same
writes through the admission it already has: the trigger's capture
(`WindowsGuard::capture`, which requires an active lifecycle) and
`fresh.authorize()` before any firmware read or transaction pair, each
step's capture and authorization, and each write's
`WindowsGuard::authorize_for`, which compare the pinned epoch with
`epoch_for(WriteScope::Ordinary)`, `None` while the gate is set.
`Runtime::gate` reads `Lifecycle::low_power` (wired by `Runtime::native`);
an exhausted or unreadable lifecycle counts as low power, which managed's
gate has no state for. It never admits a write.

A trigger, save or explicit override that arrives while the gate is set is
refused by the write capture, which requires an active lifecycle, and then
takes the storage-only capture (`WindowsGuard::capture_storage`, through
`Runtime::capture_intent`). That capture admits storing intent and nothing
else. It is an `Identity` without a lifecycle epoch (`StorageGuard`), so it
cannot hold a read or write proof; a `WindowsGuard` always pins one. It keeps
every Windows supplier check of the write capture except the epoch
(`Identity::admits`): origin and package trust, the mutation artifact, the
custody's integrity and health, the same console session unlocked, the same
primary SID and logon LUID, a known AC line status, and fresh
competing-controller absence. It also needs the custody's own
original-identity admission (`ReadCustody::authorize_storage`). It names no
device: the exact HID identity belongs to the mailbox custody, admitted when
the Service opened it, and only a write's own `authorize` reaches that
custody's reader. Every step and write still takes the full capture,
`authorize` and the per-write epoch check, unchanged. The storage capture is
taken only when the gate reads set and the write capture's refusal was not
fatal. A store fenced by an earlier submission (`Storage::pending`) or a
saved document the domain decoder refuses still stores nothing.

The storage capture skips one awake refusal: a Reader that cannot activate
its mutation owner (activation known unpublished, or uncertain and fenced)
refuses the awake request before anything is stored, while in low power no
activation is attempted, so the request stores. The reconciliation it owes
after the gate clears is refused at the same activation, writes nothing and
settles the debt. Storing intent is not a write, so this is kept.

The deferral then runs as it does when the gate sets after the capture:
nothing is read, the debt stays owed with no attempt spent, and the first
report after the gate clears applies the saved intent once. The gate does
real work only when it sets in the middle of a trigger:

- before each step (`request_triggers.rs`, the check ahead of the step's
  request id). That check is the refusal: a suspend after the first step
  stops the second before its capture, reading or pair.
- after a step, when the gate's generation moved during it, so a suspend
  that has already cleared again still counts. A step that was refused
  (Blocked) or did not finish by the bound, with nothing of it possibly
  submitted, no class found unchanged and the store not fenced, is
  relabelled as the deferral. A relabelled step's own refusal is not
  reported for that reconciliation; the deferred step runs again once the
  gate clears. A step that may have submitted keeps its own result and is
  never relabelled. A moved generation proves only that a gate boundary
  arrived during the step: usually a suspend, possibly cleared again, but
  a new resume (more than 2 s after the last boundary, `NEW_RESUME_TICKS`)
  moves it by two without setting the gate. Treating a step refused
  across that resume as a deferral is benign: nothing of it was
  submitted, and the debt stays owed for the next report. A step relabelled
  at the bound is not counted as unfinished, so its reply matches a
  deferral at the step's check; a save, for example, stays Stored rather
  than Failed.
- after the entry `fresh.authorize()` of a report or save refuses, when the
  gate sets between capture and that check. A changed pair on classified
  power replies Blocked "The active application profile was recorded.
  Lighting intent was stored and will be applied after standby."; a save
  replies Stored "Profiles were stored. Lighting intent was stored and will
  be applied after standby." A renewal and a report with no application
  reply as they do without the gate, as managed's do.

A deferred step adds managed's per-write reply, Blocked "The laptop entered a
low-power transition before the thermal command was submitted.", to the
steps that ran, and does not count as a step that ran. A deferral keeps the
debt owed with its attempts unchanged (`Reconciled::deferred`,
`Reconciled::spent`), even after an earlier step that may not be retried, so
renewals every 5 s in low power read no firmware, reserve no pair and never
exhaust `RETRIES`. After an earlier step that may have submitted, the retry
runs that step's class again once the gate clears. It reads firmware
first: while firmware still holds the target, the step confirms without a
setter and journals nothing; if firmware lost it, for example to a reset
in standby, the step applies it again under a new journal id. That is a
fresh application after a fresh read, not a replay of the earlier
submission.

Two debt drops were left by the low-power slice:

- A step that may have submitted and has not handed back by the bound
  ends the reconciliation, as every unfinished step does, so the debt
  settles and a later class is not applied after resume. This is the
  unfinished form of the deferral after a possibly submitted step above.
  It is kept: owing that class again would re-run a step whose
  submission is unknown, and the store stays fenced until the handback, so
  a lifecycle power-kind change, a lease expiry or a later changed report
  owes every class again but writes nothing.
- A fencing notice that does not move the gate generation, such as a
  repeated resume or a power-status change inside a step, refuses that
  step's write admission as lost admission rather than a deferral. Such a
  step, refused with nothing of it possibly submitted while the
  lifecycle's ordinary write epoch moved (`Runtime::admission_epoch`,
  `Lifecycle::active`), now counts as transient: the debt stays owed with
  one of its `RETRIES` spent. A lifecycle attempt keeps its cause and the
  tick retries it under fresh admission once the epoch has moved (see
  Lifecycle reconciliation); otherwise the next report applies it. The
  epoch only classifies a refusal the write's own admission made.

Explicit `setPerformanceOverride` and `setFanOverride` sent while the gate
is set store their intent through the storage-only capture, as managed
stores the override before its write admission refuses
(`Runtime::store_performance_deferred`, `Runtime::store_fan_deferred`). The
request is validated as on classified power (`combination_rejected`,
`override_rejected`) and stored at the battery class, nothing is read or
submitted, the pair owes a reconciliation at every class with no attempt
spent (`Runtime::owe_stored_intent`), and the reply is managed's: Blocked
"Performance override intent was stored. Hardware result: The laptop
entered a low-power transition before the performance command was
submitted." or "Fan override intent was stored. Hardware result: The laptop
entered a low-power transition before the thermal command was submitted.",
with "... was cleared." for a clear. A fan return to Automatic from saved
manual intent names the saved preset first, "Fans could not return to
Automatic with the saved BatterySaver performance intent.", as managed's
`ApplyDirectAutomaticFanTransitionOutcomeAsync` does when its performance
step is refused. Every check and read of the store runs before the save,
including the fan settings it leaves (`Storage::plan_fan_save`), and the
save and the debt are recorded together: a request that fails before the
save stores nothing and owes nothing, and nothing after it can fail. The
awake fan request reads the same plan before its save, so profile fan
settings the domain decoder refuses (a fixed speed above 5400 RPM, for
example) store nothing there either.

An explicit request whose write capture and authorization passed, but which
the gate overtakes after its store, is the same deferral. Its final
authorization (performance) or its unconfirmed result (fans) is refused, and
`Runtime::overtaken_by_gate` applies the rule a reconciliation step uses:
the gate generation moved since the request's own authorization, nothing of
it can have been submitted (`submission_possible`: no journal row of the
request past a known-unsubmitted intent, and no fence that may hide a
submission), and the store is not fenced. The request then replies as one
stored while the gate was set and owes the same reconciliation. A request
that may have submitted keeps its own result and is never relabelled. The
request's Prepared row settles as KnownNotSubmitted through the custody's
retirement append, as fan and battery rows do; unlike a plain journal
append, that append needs no live lifecycle epoch, so neither the gate nor a
stop that ends the request leaves its store fenced. A fan reply that is not
Blocked, such as a clear Stored on unclassified power, keeps its reply.

Four differences from managed remain:

- Native declines the adapter reading in low power. Production Windows
  reports AC to managed only as `ExternalUnknown`, so managed samples the
  adapter from firmware while its gate is set; when that reading
  classifies, managed stores the override, and when it does not, managed
  stores nothing and replies with the same Blocked "Hardware application
  was not confirmed. The external power adapter could not be classified;
  overrides and control writes are blocked." that native gives. The
  recorded `pluggedIn` rows come from a test double that classifies the
  adapter. Native admits no firmware read while the gate is set, so on AC
  it always takes the unclassified reply and stores nothing; only Windows
  battery classifies power without a reading. This fails closed and is
  kept.
- A fan request while OpenBlade still owns a fan change that has not been
  handed back stores nothing and replies Blocked "Fan intent was not stored:
  OpenBlade still owns a fan change that has not been handed back to
  firmware Automatic, and the laptop is in a low-power transition." The
  handback it owes needs a write, which the gate refuses.
- When the last transition ran on AC and the laptop is unplugged after the
  gate set, managed's next `ApplyFullTransitionAsync` is interrupted by the
  gate and does not store an explicit override that arrives then
  (`ServiceControlRuntime.cs:14483-14489`, `:16360-16364`). Native classifies
  the request at the Windows battery reading, stores it and owes the
  reconciliation. Storing is not a write: the stored intent is applied only
  after the gate clears, through a fresh capture, a fresh adapter reading
  and every per-write admission. There is no safety reason to drop it, so
  native keeps it.
- The stored intent is applied by the lifecycle tick after the gate clears,
  or else by the next report, at most one 5 s lease renewal later. Managed
  reconverges after resume through its convergence loop (below).

Under the default `ThermalControlPolicy.MaintainDesiredState`
(`BatteryAutomationPreferences.cs:18-19`), managed reconverges thermal intent
after resume: `ServiceSessionPowerTransitionCoordinator.cs:334` calls
`HandlePowerSourceChangedAsync` (`ServiceControlRuntime.cs:12321`), whose
observation reaches `EvaluateThermalConvergenceObservationAsync`
(`ServiceControlRuntime.cs:17599`, `:19943`), and the 15 s periodic
observation (`ServicePeriodicObservationLoop.cs:7`) repeats it. Only Strict
waits for a power-source change, which runs `ApplyFullTransitionAsync`.
Without `service-thermal-convergence-v1` native has no convergence loop; the
lifecycle tick after the gate clears reconciles a deferred debt in its place
([Lifecycle reconciliation](#lifecycle-reconciliation)). A deferral leaves the
attempts unchanged, so that retry spends none of the budget.

`low-power-trigger-vectors.json` pins the replies.
`NativeLowPowerTriggerVectors` records managed's reply sequence of one
reporter in low power (a change, a renewal, leaving the rule, no
application) and after the gate clears, a save, the startup transition, the
per-write refusal, and explicit requests in low power on AC and, after a
source change with the gate clear, on battery, with the setters each
submitted. `request_triggers_low_power.rs` replays the report rows over the
rig's default `Fresh`, which does not pin the lifecycle at capture, and
again under the production-modelled capture (`CapturedFresh`, falling back
to `CapturedStorage`), where they match managed's replies too. The battery
explicit rows are replayed under the production-modelled capture with
managed's messages; the AC rows keep managed's status and setters and reply
as unclassified power.

The steps are the explicit request's permits in reconcile mode: they store
nothing and validate no override, and they keep every per-write admission,
`destination_holds` re-check, independent readback, journal record and stop on
ambiguity. Before accepting, a step checks the override document as a save
would (`Storage::verify_overrides`): a document changed outside the Service
fences the store and the step replies Blocked "Saved configuration changed
unexpectedly; storage reconciliation is required. ..." before any submission.
A step that saved intent alone refuses at every class fresh Windows power
admits reads no firmware and reserves no transaction pair
(`refused_by_saved_intent`): a performance policy with a GPU clock effect and no
composed GPU lane ([GPU clock tuning](#gpu-clock-tuning-service-gpu-clock-tuning-v1)),
or no eligible destination, and fan intent with no native plan (ManualCurve
without `service-fan-curve-v1` or on battery). It replies the refusal the step would reach after
its reading. A read at one class ends no temporary override kept for another,
so one saved on the limited adapter is still selected at that class after the
full adapter's class was read.
A step whose own adapter reading finds unclassified power writes nothing
(Blocked, `UNCLASSIFIED_BLOCKED`); a step whose reading finds a classified
class the trigger did not change writes nothing either (`Classes`,
`Stepped::unchanged`). A failed step is recorded by its permit and never
replayed or retried. After a hardware result, a store that cannot be read for
the status projection fences writes and is reported (`after_write_unreadable`)
rather than ending the Service before the reply.

Each step journals under its own id (`step_request`): the first 16 bytes of
SHA-256 over `OpenBlade.ReconcileStep.v1`, the lowercased trigger id and the
step name, written as a version 8 GUID. The journal keeps one row chain per id
and refuses a second chain with another fan record, so the two steps of one
trigger cannot share the trigger's id. Version 8 keeps the ids distinct from
the version 4 ids managed clients send.

Fans go first only when the confirmed fans are manual (the last thermal
observation's fan mode, retained between observations as managed retains its
confirmed state, or an owned fan change not yet handed back) and every
class the trigger applies at returns them to Automatic (`fans_first`, managed
`DeviceSubsystemOrder.ForTransition`). That fan step reads firmware's manual
fans and carries the saved preset in the same pair, as an explicit return to
Automatic does; the performance step that follows finds it confirmed.
Otherwise performance goes first. The battery step follows both, and the
lighting step follows that (`service-lighting-restore-v1`,
[Lighting that follows power and apps](windows-native-lighting.md#lighting-that-follows-power-and-apps)).
The laptop-control step comes last (`service-one-shot-laptop-controls-v1`). Every step
runs unless the store becomes fenced. The reply status is managed's `ToOperationResult(intentStored)`
(`operation_status`): Applied when every step ran and each one that needed a
change was confirmed, else Stored for a save, else Failed when a step's
journal row was not known unsubmitted or the fence may hide a submission
(`Storage::submission_possible`), else Blocked. A performance step deferred
under manual fans is not counted as applied. The step messages are joined and
a message two steps return is said once.

The battery step (`battery_step.rs`) is the explicit battery request's own
operation: one fresh capture, the adapter, policy (07/92) and full-charge
(07/8F) readings, one journaled 07/12 setter and its independent readback. It
decides from those readings, not from the retained status:

- An adapter class the trigger did not change needs nothing.
- A policy that already matches the saved limit and protection is recorded as
  OpenBlade's own and leaves no journal row.
- A policy that is neither the saved one nor the last one OpenBlade confirmed
  was changed outside OpenBlade. It is kept and published in
  `externalChanges`, once the temporary full charge can be read too, with
  managed's "Automatic battery profile application is paused because the
  setting changed outside OpenBlade." A user's activation applies over it, and
  so does that user's battery startup. After a Service restart nothing is
  OpenBlade's own until a reading matches or a setter is confirmed.
- A user's battery startup lasts until OpenBlade has matched or confirmed that
  user's policy once (`Started`), or until a competing
  controller drops the reconciliation the user was owed. It is kept apart from
  the startup of performance and fans (`Startup`), whose steps can go on
  without a comparison after the battery policy was confirmed, and whose end
  does not wait for a refused battery step. So a startup step that applied
  nothing, for its pace, a full charge or a limit the laptop does not offer,
  leaves the next trigger to apply the saved policy.
- A temporary full charge that is on, or cannot be read, is never written
  over. The user's own charge over the saved policy needs nothing. On battery
  the Service cancels that charge first (`battery_source_event`), and the
  saved policy follows on a later tick.
- Any other difference is one change: the protection, which carries the whole
  policy, or the limit when protection stays on.

The step shares the reconciliation's deadline. When the pace it measured
cannot finish the setter and all nine confirmation reads, it is refused
before the setter (`Permit::follows`). While HyperBoost is owned, it is refused
before its first row when the journal has only the space kept for the exit
(`EXIT_RESERVE`). Either refusal is owed for two retries, like a thermal step's;
after them the next trigger decides again from its own reading. A lasting refusal of
this step does not hold back a thermal retry, and its own retry never repeats
a thermal step that may have submitted. A save that makes a temporary limit or
protection the saved one ends it (`Storage::retire_battery_overrides`, managed
`ProfileAutomationState.UpdateProfiles`).

The laptop-control step (`controls_step.rs`, managed
`ApplyProfileLaptopBehaviorAsync`) applies the function-key mode, Gaming Mode
and startup animation that the active application rule or the power profile
saves, in that order. It uses the explicit laptop-control request's own
operation, with its durable record, setter and readback, each under a fresh
capture:

- It runs only at the class an earlier step read, and only when every step
  before it ended safely. Otherwise it replies "Laptop behavior was not
  applied because the preceding transition did not complete safely." A
  lighting write in doubt holds it back for as long as it holds automatic
  lighting back. After a device read that got no answer in an earlier step it
  replies the same and reads no control, as managed leaves them once a device
  read failed. A setting that no profile saves is neither read nor written.
- A control that the laptop's capability record does not name
  (`Snapshot::one_shot_admitted`) is neither read nor written, as for the
  explicit request, and one the host manages is left to the Session Agent.
- It reads the saved controls first and writes only those that differ. A
  control it could not read is not written, and the change stays owed.
- A getter that did not answer is not asked again before its wait ends
  ([battery and laptop-control readings](windows-rust-development-service.md#battery-and-laptop-control-readings)),
  since each such request keeps its transaction ID out of the pool. The other
  controls are applied meanwhile. The user's own profile save asks regardless.
- There is no pause for a value changed outside OpenBlade, as managed has
  none for these controls: the next change applies the saved value again.
- An open entry in the pending record pauses the whole reconciliation until
  the entry is read back. A setter whose result is uncertain ends the step and
  leaves such an entry. A setting that the record keeps as unconfirmed is
  never sent automatically again; only the explicit control asks for it
  again. The other controls are still applied.
- A setter the firmware rejected leaves no entry and does not hold back the
  others. The reply names the controls that were applied. A control needs at least one second before the deadline; a later one
  waits for the retry, which reads first and sends only what is left.

`request-trigger-vectors.json` pins the parity. `NativeRequestTriggerVectors`
records managed's `ToOperationResult` over every combination of its inputs,
`ForTransition` over every confirmed and desired fan mode, and the reply
sequence of one reporter through a change, a stale report, a renewal, leaving
the rule, a report with no application and a caller outside the session.
`request_triggers.rs` replays them against the native runtime.

Differences from managed:

- Lighting is applied only with `service-lighting-restore-v1`.
- A temporary full charge that OpenBlade did not start is left on. The
  first trigger after it ended decides from its own reading, under the rules
  above. Managed cancels the charge.
- A competing controller refuses the battery step, as it refuses every native
  write. Managed writes the battery policy beside one.
- The laptop-control step reads its controls itself, since the published value
  can be minutes old, and never writes one it
  could not read; managed writes a control whose value is unknown. A control
  that is known not to have been changed, refused before its setter or
  rejected by the firmware, does not hold back the others, where managed stops.
  As in managed, each write knows its source only as external or battery, so
  the controls of one external source can still be written just after another
  replaced it; the notice of that change applies the other's.
  Without `service-one-shot-laptop-controls-v1` none of them is applied.
- A battery policy that firmware still shows as OpenBlade last confirmed it is
  followed at every trigger, a save and the first trigger after a save that
  was only stored included. Managed reads its own previous value there as a
  change outside OpenBlade and pauses, as for performance (its source says so;
  it was not run for the battery policy). Nothing set outside OpenBlade is
  overwritten by the difference.
- A battery step refused for a passing reason is retried twice, each time
  with a fresh capture and its own readings; managed waits for the next
  transition.
- A battery setter that may have been submitted and was not confirmed fences
  every later write until the handback to managed resolves it. Managed reads
  the policy back and goes on. A battery percentage between the setter and
  its confirmation does not end it there (`InFlight`). An unplug, a suspend, a
  lock, another user or any other lost admission does.
- A user's battery startup stays open until the saved policy was matched or
  confirmed, so a step that was refused or skipped leaves it open. A policy
  set outside OpenBlade after such a step is overwritten once, at the next
  trigger. Managed ends its startup with the first transition, whether or not
  the battery policy was written, and would keep that policy.
- The status base reports 3 for any power but battery, and only a step's own
  adapter reading tells the two classified external classes apart. On AC a
  save is compared at both and reconciles at the classes it changed; a step
  whose reading finds the other class writes nothing, and the save replies
  Stored as managed does when its active class is unchanged.
- A report that cannot read the saved profiles keeps its sequence and the
  pair already selected and replies Blocked with the reason. Managed holds its
  profiles in memory and has no such case.
- A deferral in low power is retried by the lifecycle tick after the gate
  clears, or else by the next report. Managed reconverges after resume under
  its default MaintainDesiredState policy and reapplies only on a
  power-source change under Strict
  ([Lifecycle reconciliation](#lifecycle-reconciliation)).
- The margin bounds a step, not the wait for the mutation gate. A trigger
  queued behind owned fan cleanup (`stop_fans`) or a battery power-source
  event (`battery_source_event`) waits for that work, as every mutation
  does, and refuses before it records or stores once its deadline has passed.
  Its reply can then arrive after the Agent has stopped waiting.

#### Lifecycle reconciliation

With `service-profile-triggers-v1`, the serving loop's 500 ms origin tick
(`serve_connections`, after `process_power_source`) also runs
`StatusSource::reconcile_lifecycle`, which calls
`Runtime::reconcile_lifecycle` (`lifecycle_triggers.rs`). It applies what the
console pair owes after four lifecycle transitions, as managed runs
`ApplyFullTransitionAsync` after them without an explicit request:

- A gate boundary: the gate generation moved through a resume, a new resume
  or a DisplayOn that cleared a set gate (managed `ProcessNativeAsync`, which
  `WindowsServiceLifecycleEventSource.cs:354-364` also dispatches for that
  DisplayOn). A boundary owes nothing by itself. It runs a debt the pair
  already owes, such as intent deferred or stored in low power.
- A Windows power-kind change, AC to battery or back
  (`Lifecycle::observe_power_kind`, sampled on every SCM power notice and
  once when `Runtime::native` starts): the pair owes every class, as managed
  `HandlePowerSourceChangedAsync` applies on a changed source. A change
  while the gate is set is owed and applied after the boundary that clears
  it, as managed skips `PowerChanged` in low power and compares the source
  again on resume.
- The 15 s application lease (`APPLICATION_LEASE`) expiring with an
  application profile active (managed `ExpireApplicationContextAsync`): the
  reporter's foreground is cleared and its pair owes every class, so the
  power profile applies.
- A console user other than the last one activated, including the first one
  after the Service starts. Managed `ActivateUserAsync` applies a new active
  user's profile at that user's first admitted request
  (`ControlRequestHandler.cs:210-220`, `ServiceControlRuntime.cs:1668-1677`),
  which the Tray sends once it starts after logon. The pair owes every class.
  Managed compares only the SID with its last active user, so the same user
  in a new session, as after a logoff and logon, owes nothing new. Its
  Service start applies the machine configuration
  (`ReconcileStartupProfileAsync`); native keeps no machine profile, so the
  console user's activation at the first tick is the start-up application.

The pair is the console session's interactive user. It is the latest
admitted reporter when that reporter reported from the console session, and
otherwise the console user itself (`Runtime::console`,
`thermal_native::console_user`), with the Service's own process recorded as
the steps' caller. Managed's transitions need no report, and by default no
application rule exists, so neither reporter ever sends one. After a switch
to another session, the latest reporter is not the console user.
`console_user` reads the console session's primary token. It classifies the
token's logon with the request path's own `token_context`, and it names only
an interactive one: a token carrying the remote-logon group (S-1-5-14) is
refused, as a remote-interactive request is. The probe names a candidate
only. The attempt's `WindowsGuard::capture` proves it afresh before any read
or write: the same console session unlocked, the same primary SID and logon
LUID, known Windows power and competing-controller absence. The tick reads
the console user at its first pass, after the write epoch moved (every
session notice fences it), and every 3 s (`UNNAMED_POLL`) while no user is
known, so it queries no token on most ticks and still sees a logon without a
further notice. In low power it reads none: no attempt runs there, and the
notice that clears the gate also moves the epoch, so the first tick after it
reads the console user.

The tick takes the mutation gate only when it is free. Otherwise it keeps
its state, updating only its time, for the next tick. An attempt runs
`reconcile_locked` as a report does: the capture, then fresh admission and
health checks before any firmware read (`admit_trigger`, shared with the
report path), then each step's capture, authorization, per-write epoch
check, journal id, readback and stop on ambiguity. In low power the tick
records the cause, renews the lease and takes no capture. The tick's
reconciliation id is a fresh `OpenBlade.LifecycleReconcile` string, and each
step journals under its own `step_request` id as a report's does.

A cause stays pending until an attempt's steps leave nothing owed, a
competing controller drops it, or a newer cause replaces it. The retry
budget is the debt's own, as a report's is:

- A capture refused because fresh competing-controller absence is not
  confirmed drops the cause and settles the pair's debt. `Identity::admits`
  reports that refusal as its own typed error (`competing_controller`), and
  only its controller check returns it. A detection warning or an inventory
  slower than 1 s confirms no absence and is treated the same, as managed
  treats a detection warning as a controller. Strict thermal control stays
  advisory (Architecture rule 5): nothing is queued for after the controller
  leaves, which would overwrite what the user chose in it. Managed matches:
  its power change applies nothing with a controller present and nothing on
  a later unchanged source once it leaves. The next cause or changed report
  owes afresh.
- An attempt refused before any step for any other reason spends nothing.
  Causes include no console user, a refused capture (such as a locked session
  at resume, or a per-user store the native Service cannot open), a fenced
  store, a pending GPU clock confirmation and unknown Windows power. Such an
  attempt reads no firmware and takes at most one capture per epoch move.
  Unrelated notices, such as a battery-level power notice or another session's
  notice, therefore cannot use the cause up before an unlock. A fenced store
  keeps the cause because the fence is OpenBlade's own unsettled journal row or
  a document changed outside the Service, not another controller; a pending GPU
  clock confirmation keeps it for the same reason. A missing per-user store
  directory keeps it because the native Service never creates one: only a
  Service switch, which starts a new runtime, provides it.
- An attempt whose steps leave the debt owed has spent the debt's budget
  through `Reconciled::after`: a deferral spends nothing, a transient
  refusal spends one of `RETRIES`, and every other outcome settles the
  debt. Only a step with nothing possibly submitted can leave it owed. Such
  a step was overtaken by the write epoch, or refused transiently at an
  unmoved epoch, for example by a USB-C adapter whose class is not settled
  yet.
- Either kind is retried only once the ordinary write epoch has moved, as
  an unlock's session notice or a later power notice moves it. Ticks at an
  unmoved epoch take no capture. A retry after steps also waits 2 s
  (`PACE`) after them, and epoch moves within that time only mark the cause
  due, so a burst of notices takes one retry and cannot use up the debt's
  budget before an adapter classifies.
- A fenced store stays fenced across those retries until the handback, so a
  possibly submitted step never runs again.

A boundary, low power, or a gap of at least 5 s since the last tick
(`SLEPT`) renews the lease instead of expiring it. Windows `Instant` counts
time asleep, which is not reporter absence, and Modern Standby on this host
can sleep without a suspend notice, so only the gap shows it. A reporter
that stops while the ticks keep running expires as before. The tick stamps
its time after an attempt, so an attempt is no gap. A tick that finds the
gate held stamps it too, so a long request is no gap, unless the gap since
the last stamp already reached `SLEPT`: a request that takes the gate at a
wake does not erase the sleep before it.

`lifecycle-reconcile-vectors.json` pins managed's outcomes, recorded by
`NativeLifecycleReconcileVectors` over the native fixture's saved
performance: lease expiry, a renewed Game report, an unchanged power source,
battery and back to AC, the gate's Enter and Exit around a deferred report
followed by `HandlePowerSourceChangedAsync` on the unchanged source, a
change to battery with Razer Synapse's engine present followed by the same
source once it has gone, and a user's activation on battery followed by the
same user's again. Drift rows add a performance or fan change outside
OpenBlade met by each trigger, an observed HyperBoost, a resume whose
firmware settles within the observation window, and an activation over
drift. Every row records the confirmed fans and `externalChanges`. The resume
row models only that part of managed's resume. It does not run the full
`ProcessNativeAsync` (lighting invalidation and restore, resume validation)
or the later convergence. `request_triggers_lifecycle.rs` replays the rows.

Native tracks confirmed thermal drift as managed does (`thermal_drift.rs`;
managed `ConfirmedStateDriftTracker` and `ResolveAutomaticWriteExclusions`,
`ServiceControlRuntime.cs:16655-16720`). The baseline is in memory, and the
first reading after the Service starts only sets it. A value a reading leaves
unknown is no evidence. OpenBlade's own state is kept per subsystem and only
as a readback confirmed it: a step's or explicit request's readback of its
own write, a fan readback that already shows the request and the
destination it carries, a reconciliation reading that shows the new intent,
and a reading that settles a resume hold. A performance pair written over
manual fans also returns them to Automatic, and its readback confirms both
subsystems (managed `ConfirmedCoupledWrites`,
`ServiceControlRuntime.cs:14932-14938`). An overwrite whose intent has no
destination, such as a GPU clock effect, writes no preset and owns the one
it leaves in place, so a later intent compares with it. Saved intent that
native cannot apply is not OpenBlade's own. A fan intent with no native recipe
(manual fans under Custom, under Performance or Silent on battery or a battery
preset on unclassified power, a curve on battery, and every
ManualCurve without `service-fan-curve-v1`; `Plan::enters`) is projected onto the fans firmware reports, as managed
`ResolveExperimentalFanHardwareDesired` does
(`ServiceControlRuntime.cs:19616-19636`): Automatic fans read as that
intent, and manual fans still mark the change. A setter whose step was
dropped at its bound or deadline, or failed after its intent, has no
readback of its own. The next reading settles it: it is OpenBlade's own
write if that reading shows what was written, and nothing of OpenBlade's
otherwise. Its unsettled journal row still fences writes.

Before any write, an automatic reconciliation compares its fresh reading
with the new intent and with OpenBlade's own confirmed state. A subsystem
matching either is not a change. With no own state for a subsystem, only
the new intent is compared; with neither, as for an intent whose GPU clock
effect leaves it unresolved, the reading is no evidence and the recorded
change stays as it is. Either subsystem changed, or an observed HyperBoost,
excludes both from that reconciliation. The excluded steps write nothing
and reply with managed's paused or deferred message, and the debt settles.
Under manual firmware fans with a fan intent that has no native recipe, such
as Custom with Fixed fans on both sources, an unplug and a replug therefore
both write nothing and report `externalChanges` [1] until the fans read
Automatic. An unplug to a battery preset with Fixed or Maximum fans has a
recipe and reports nothing.

A battery preset that a reconciliation leaves for the return to Automatic is
compared too: firmware that shows it with Automatic fans is no change outside
OpenBlade. Under manual fans the preset they run under stays OpenBlade's own
beside it. Under Automatic fans neither the preset firmware keeps nor those
fans are OpenBlade's own any more: unless the fan step enters the saved fans,
the next reconciliation reports both, and `reapplyChangedSettings` then
writes the battery preset and enters them. Managed compares with the prior
saved intent and reports the same.

A user's startup and a user activation apply over drift (managed
`preserveObservedExternalChanges: false`). Startup is keyed on the SID, as
managed keys activation, so the same user in a new session is not starting
again. Managed ends startup after one transition on classified power and
keeps it pending on unclassified power
(`ServiceControlRuntime.cs:18218-18233`). Native ends it once a starting
reconciliation has compared a fresh reading and a debt of that user then
settles. A debt that settles with nothing compared, such as refusals on an
adapter not classified yet or saved intent that reads no firmware, leaves
the user starting, so its next reconciliation still overwrites instead of
pausing over an intent native never confirmed. An observed HyperBoost that
OpenBlade does not own compares nothing either, so it also keeps startup
pending: the first comparing cause after it still overwrites, including a
change recorded in between, where managed would compare. Startup is not a
debt's own state: only the starting user's reconciliation, or the
activation itself, overwrites.

A capture that a competing controller refuses, at a report, a save or a
lifecycle cause, drops the pair's debt and ends startup
(`Runtime::drop_for_controller`). This is native's stricter write
admission, not managed parity: managed's `ApplyFullTransitionAsync` and
`ScopedThermalWriteBlockReason` have no controller clause, so its startup
under a controller writes the saved profile. A controller-detection
failure, or an inventory slower than 1 s, returns the same denial with no
controller present. With nothing of OpenBlade's own confirmed, the next
power change then compares only its new intent. Unless firmware already
shows it, the user sees `externalChanges` [0] although nothing changed
outside OpenBlade. That heals when a later intent matches firmware;
otherwise it stays paused until an explicit request. Only captures drop a
debt this way: a step whose own authorization a controller refuses inside
`reconcile_locked` spends a retry instead.

A power change within one minute (`RESUME_WINDOW`) after the last gate
boundary, in low power or after the resume, is a resume change. When its
reading matches neither the new intent nor OpenBlade's own state, and
OpenBlade has own state to compare, the change is recorded and held for one
minute from that reconciliation (managed `PendingResumePerformanceDrift`,
`ServiceControlRuntime.cs:19029-19087`). Only a fresh device reading clears
it, and only one that shows the held destination within the window: a
published status read settles nothing, and a fresh reading of anything
else leaves the change recorded. The hold compares no competing-controller
evidence; every write keeps its own admission. The next boundary, a power
change, low power, a reconciliation toward another intent, or OpenBlade's
own write ends the hold. The status publishes `externalChanges` in managed's
order. Exclusion only removes writes: every remaining write keeps its
exact-device, competing-controller, power, session and readback admission
and stops on ambiguity.

Native differs from managed in these ways:

- Battery. Between reconciliations the battery policy and the temporary full
  charge are compared with their last readings only, so a value that already
  differed when the Service started is not reported. The battery step compares
  the policy with the saved one: it applies the saved policy, or keeps a policy
  set outside OpenBlade and reports it. It compares no temporary full charge,
  and leaves one that OpenBlade did not start on, unreported if it was on at
  the start. Managed reports that one and cancels it.
- Convergence. Managed's convergence loop reconverges confirmed drift under
  MaintainDesiredState (above). Without `service-thermal-convergence-v1`
  native has none, so a subsystem stays excluded until a reconciliation
  reads OpenBlade's intent again, an explicit request writes it, or the
  Service restarts. With it, the loop reconverges it
  ([Convergence loop](#convergence-loop)).
- Own state at a report, at a profile save and at lease expiry. Managed publishes the new
  desired state before the transition reads it as the prior one, so a
  report that leaves a rule (`otherReportedWithOwnPreset`), a save that changes the
  active rule's preset (`sameProfileSaved`) and the lease
  expiry (`leaseExpired`) all pause over OpenBlade's own preset, and
  managed's convergence loop repairs that later. Native compares OpenBlade's
  own confirmed state and applies at once. This is a permanent, declared
  divergence, kept when native gains its convergence loop: managed's repair
  spends the one convergence claim for that destination and policy revision
  on OpenBlade's own preset, and under Strict, where nothing converges, the
  pause strands OpenBlade's own Fixed fans until an explicit reapply. The
  vectors keep managed's rows, and
  `a_report_over_its_own_preset_applies_where_managed_pauses`,
  `a_profile_save_applies_the_new_preset_where_managed_pauses` and
  `an_expired_lease_applies_the_power_profile_once` pin native's outcome.
  A reconciliation deferred or retried before any submission keeps its
  prior state, as managed's `PendingTransitionContinuation.PriorDesired`
  does, and a destination one confirms before a later step is retried is
  OpenBlade's own from that readback.
- Narrower readings. Native reads the selector pair and the manual-fan bit:
  fans compare as manual or Automatic, so Stop and Fixed both read as
  manual, and a reading carries no GPU clock offsets (a reconciliation
  compares them through its GPU lane, [above](#reconciliation-with-a-saved-gpu-tuning)).
  HyperBoost unknown has no
  native reading; an undecodable reading resolves nothing and writes
  nothing. A competing controller refuses the capture before any reading,
  so native records no external change there where managed does
  (`powerToBatteryWithController`, whose [0] is drift against the desired
  state managed published first, not a controller gate). An excluded
  step's own reading reaches
  `confirmedState` only at the next status reading.
- Resume on an unchanged source after a deferral. Managed's
  `HandlePowerSourceChangedAsync` submits nothing then; its convergence loop
  reconverges later under MaintainDesiredState. Native applies the deferred
  debt at the tick after the boundary.
- Activation timing. Managed activates a user at its first admitted request.
  Native activates the console user at the first tick that reads it, and
  only the console session's user, whose capture must prove it unlocked.
- Controller and save admission. Managed's startup and ordinary thermal
  transitions have no competing-controller clause; its controller gates
  cover fan-curve maintenance, fan recovery and convergence only. Native
  refuses every write while fresh controller absence is unconfirmed, which
  drops the cause and pauses the next power change as described above.
  Managed also stores profiles without device, power or controller
  admission, while a native save outside low power takes the write capture
  and is refused under a competing controller, a locked session or an
  unknown AC status. If saves are relaxed later, a controller refusal of a
  step's own authorization inside `reconcile_locked` does not take
  `Runtime::drop_for_controller`, so it needs its own handling.

Offline evidence covers the tick's logic through injected probes only. The
native wiring is compile-only, and no offline test reaches it:
`Runtime::native`'s start-up power-kind sample, the
`thermal_native::console_user` probe with its token classification, and
`WindowsGuard::capture`'s typed competing-controller refusal, which the rig
models with its own flag. They need a physical logon, lock, unlock,
Synapse and sleep/resume validation.

Remaining residuals:

- A cause refused before its steps for a reason other than a competing
  controller is retried at every epoch move for as long as it stays
  refused, one capture each time, until a newer cause replaces it. There is
  no separate ceiling, since such a refusal reads no firmware.
- A controller that appears after the attempt's capture refuses a step's
  own authorization instead. That step spends one of the debt's `RETRIES`,
  and the next attempt's capture drops the cause if the controller is still
  present.
- Steps from the console pair record the Service's own process as their
  caller.
- The first tick after the Service reports RUNNING can write. The readiness
  self-probe's status read creates the status feed's publisher before the
  serving loop starts (`readiness.rs` `Ports::probe`, `StatusSource`
  `observe_since`), so no client is needed, and that tick activates the
  console user. Managed also writes at start
  (`ReconcileStartupProfileAsync`).
- The gap heuristic does not help if the Service keeps ticking through
  standby.

Not ported:

- Managed's display-off work is not part of this slice. The display report,
  its lighting suppression and the HyperBoost exit come with the lighting
  policy (`observe_console_display`, [Owned
  HyperBoost](#owned-hyperboost-service-hyperboost-v1)). Display-off never
  sets the gate in either.
- A swap between the classified external classes, full and limited adapter,
  under an unchanged Windows AC line status. Detecting it needs a firmware
  adapter read on a notice and a record of the last applied class; the next
  report, or a step's own adapter reading, finds it instead.
- Sessions other than the console's. A disconnected session's debt is kept
  for its next report or for when it is the console session again.

#### Thermal control policy and convergence status

With `service-profile-triggers-v1`, native stores the thermal control policy
and serves the convergence status member. Without
`service-thermal-convergence-v1` it has no convergence loop, so neither policy
adds a write.

The policy and its upgrade disclosure are the managed preferences members
`thermalControlPolicy` (Maintain desired state 0, the default, or Strict 1)
and `thermalPolicyUpgradeDisclosure` (not required 0, pending 1,
acknowledged 2). Migration below schema 16 stores Maintain with the
disclosure pending, as `BatteryConfigurationStore.ReadPreferences` does, and
keeps both from schema 16 on. `Storage::thermal_policy` reads them and
`Storage::save_thermal_policy` changes them. A preserved aggregate, or a
configuration this service failed to replace or saw change, is quarantined
(`configuration_quarantined`), as managed quarantines its configuration. A
thermal-journal or battery fence leaves the configuration admitted: the
policy reads as saved and is pending reconciliation, and a change is stored.

`setThermalControlPolicy` and `acknowledgeThermalPolicyUpgradeDisclosure`
(`thermal_policy_mutation.rs`) follow managed `SetThermalControlPolicyAsync`
and `AcknowledgeThermalPolicyUpgradeDisclosureAsync`. The request frame is
validated strictly: a policy other than 0 or 1, a non-integer, a missing or
extra member, or another version closes the request without a change. A
change that leaves the preferences as they are writes nothing. Otherwise the
preferences and the saved profiles are committed as one aggregate through the
recorded transaction above, after the staged documents reopen through this
service's reader, and the reply follows the readback. A failed write that is
restored replies with the restored text, one whose restore cannot be
confirmed quarantines the aggregate, and a quarantined configuration refuses
both requests with managed's recovery texts. Each request runs under the
thermal recipe budget (`mutation_budget`), since it waits for the operation
gate a thermal request holds. No IPC protocol member changes.

`thermalConvergence` (`service_status/thermal_convergence.rs`) is published
in the owner's private projection only; other views skip the store reads.
`thermal_mutation::convergence` derives it at each publication from the
saved policy, the admission facts managed's evaluation reads, and the
confirmed state against saved intent, in managed's order
(`ResolveThermalConvergenceClosureReason`, then
`ThermalConvergenceClassifier`):

| Condition | State | Reason |
| --- | --- | --- |
| Configuration quarantined | Paused | ConfigurationQuarantined |
| Strict | Paused | StrictPolicy |
| Maintain with the disclosure pending | Paused | UpgradeDisclosurePending |
| Low power, or the lifecycle unreadable | Paused | LowPower |
| No settled power class | Paused | PowerUnsettled |
| A possible competing controller named | Paused | CompetingControllerPresent |
| A thermal write not settled, or a journal or battery fence | Paused | PendingReconciliation |
| HyperBoost confirmed active | External, both components | HyperBoostActive |
| A contradiction managed would converge | Paused | InternalStateUnavailable |
| Manual fans on both sides, not OpenBlade's own | Paused, Fans, explicit reapply | ManualFanReadbackAmbiguous |
| A reading or saved intent native cannot resolve | AwaitingObservation | AwaitingFreshObservation |
| Confirmed state matches saved intent | Matched | None |

The projection that carries the member needs a write capture, which needs
the lifecycle's ordinary epoch (`WindowsGuard::capture`). So the LowPower
row follows managed's order but is not published natively: the member is
absent instead (below). Low power is
read from that epoch (`Lifecycle::active`), never from the gate probe, which
belongs to the reconciliation and whose checks the trigger tests count.
Managed's CompetingControllerUncertain reason has no row: the fresh capture
the projection takes has already confirmed controller absence, or refused.
Manual fans are OpenBlade's own only when this user's exact fan write was
confirmed and nothing changed since (`thermal_drift`).

Status reports any external power as the coarse class 3, and the status's
own saved intent stays at that class. For the member only, under AC
presence, the class this user's own last step classified from its adapter
reading (`Storage::observe_power`) stands in for it while the Windows power
generation is unchanged (`convergence_power`). So the member classifies on
PluggedIn and USB-C as that step read them, and a fan request's own
publication and the projection it retains agree. Before any such step, and
after a change of the Windows power kind, AC is PowerUnsettled. A swap
between full and limited adapters under unchanged AC presence is not seen
until the next step, or with `service-power-observation-v1` until the next
round ([Periodic adapter classification](#periodic-adapter-classification)).

Native differs from managed in these ways:

- No loop. Where managed publishes Converging with the affected components,
  native publishes Paused with `InternalStateUnavailable`, and the drift
  stays excluded as described above. Managed's Converging, Suppressed,
  RestorePending and ReconciliationUnavailable states, and its budget,
  tombstone and HyperBoost-journal reasons, need that loop and are never
  published. Strict stays advisory either way.
- Power. Without that feature AC is classified only from this user's last
  step, as described above; managed reads the adapter itself.
- Absent member. The member is absent, where managed publishes a Paused
  row, whenever the projection's write capture is refused or no longer
  current: in low power, under a locked session, an unknown AC line, a
  competing controller or a fence held by another user, and for a
  preserved aggregate, since the saved-intent reads before it fail.
  The projection a fan request retains keeps its capture. Once that request
  journaled a setter, a notice that changes nothing leaves it present; a
  suspend, a resume or another Windows source ends it until another request
  retains a projection. The battery projection a policy or temporary-charge
  request retains behaves the same. The member is also absent until a thermal request
  or startup retains this user's policy.
- AwaitingObservation. Managed publishes it after a policy change until its
  next observation; native derives what that observation would give from
  the confirmed state the status already carries.
- Admission. A native change takes the request capture as a profile save
  does, so a competing controller, a locked session or an unknown AC status
  refuses it with the saved-configuration text, and in low power the
  storage capture stores it; managed admits the active session and an
  admitted configuration only. A caller outside the control session is
  closed without a reply, where managed replies Blocked; a SYSTEM caller
  receives the session text. A store failure, including a store read
  before the transaction, replies Failed with the store's reason, where
  managed's exception ends the request without a result; fatal evidence
  still ends the Service.

`tests/data/thermal-convergence-vectors.json` holds managed's statuses and
replies, recorded by
`ServiceControlRuntimeTests.NativeThermalConvergenceVectors.cs`.
`thermal_convergence_tests.rs` replays each status through the strict codec
and checks that native classifies the same components where managed
converges. `readiness_tests/thermal_policy.rs` replays the replies through
the framed dispatcher. `tests/data/profile-migration-vectors.json` carries
managed's Strict and Acknowledged rows that survive migration.

#### Shared convergence ledger

With `service-thermal-convergence-v1`, which implies the lifecycle triggers,
the store also reads the user's convergence ledger. Native shares managed's
`thermal-convergence.json` (`ThermalConvergenceStateStore`): the same
per-user directory, schema 1 and members. `openblade_domain::thermal_convergence`
ports the document, its validation and managed's ledger transitions
(`ThermalConvergenceLedgerTransitions`: refresh, reserve, complete), and the
revision hash byte for byte: SHA-256 of the default PascalCase serialization,
read as a .NET `Guid`. The feature has its own package marker and both
package readers refuse it by feature and by marker, so no package carries it
yet.

`tests/data/thermal-convergence-ledger-vectors.json` holds the revisions,
documents and transition states, recorded through managed's own transitions
and store by `NativeThermalConvergenceLedgerVectorsTests`. Its native rows are
documents the Rust encoder wrote, which managed loads.
`thermal_convergence_vectors.rs` replays all four sections.

The store reads the ledger once, when it opens, and fails closed
(`thermal_convergence_ledger.rs`). A file that is unreadable, unparsable,
duplicate-keyed, of another user, invalid or of a newer schema closes
convergence for this user, and the store never writes over it. So does any
write it cannot confirm, since a reservation that may be durable must never
be mistaken for one that is not. A closed ledger stays closed until the store
opens again, at a user switch or a Service restart, as managed reloads it
only at activation. A write is a compare-and-swap on the bytes the store
holds, through its own atomic `Files::replace`, so a ledger changed outside
the Service is never overwritten. An empty state is never written, as managed
never persists one.

The status reads the ledger at each publication:

| Condition | State | Reason |
| --- | --- | --- |
| Ledger not authoritative, after a quarantined configuration | Paused, policy published as Strict with the saved disclosure | ConfigurationQuarantined |
| A reservation, power settled and not low power, under either policy | AwaitingObservation, its declared components | AwaitingFreshObservation |

A reservation comes before the Strict, disclosure, controller and pending
rows, as managed reconciles one whatever the policy
(`ThermalConvergenceReconciliationAdmitted`).

Native differs from managed in these ways:

- Revisions. Native's intent comes from its own resolution: Custom
  performance never carries `maximumFans`, and GPU clock tuning is never
  set. Where that differs from managed's `ResolveHardwareDesired`, the
  revisions differ, so a switch between the managed and native Service
  starts a new budget generation once, at most.
- Record equality. Managed compares the ledger's lists by reference, so a
  loaded tombstone never equals a new one; native compares them by value.

#### Convergence loop

`thermal_convergence_loop.rs` ports managed's observer and executor
(`EvaluateThermalConvergenceObservationAsync`,
`ExecuteThermalConvergenceAsync`). It runs after the lifecycle tick, under
the mutation gate, and evaluates each reading the mailbox published once, as
managed evaluates an observation. A reconciliation step's own baseline read
or readback is no evidence, so a status that publishes a step's snapshot is
not evaluated again. Every 15 s while Maintain is admitted the loop asks for
its own reading through the same admitted read path, with no optional
reading (D5); Strict reads nothing. That read is bounded by its deadline,
and a failed or late read is no reading: the tick goes on with its low-power
and lifecycle work. A due D7 retry asks for a reading once per 5 s until one
is evaluated. A tick with none of these reads no console user and captures
nothing.

An evaluation needs an authoritative ledger, the console user's settled pair
with no lifecycle cause owed or pending, no low power, settled power, no possible
competing controller, no unsettled journal row, Maintain with no pending
disclosure, and a safe HyperBoost journal. Managed's journal,
`ProgramData\OpenBlade\hyperboost-ownership.json`, is read read-only through
the protected path checks. It is safe when it is absent, or Relinquished in a
schema managed recognizes with the members that schema requires. Anything
else, including a read that fails, publishes RestorePending with
`HyperBoostPending` and spends no claim (D8). While the user is starting or
a lifecycle cause is owed or pending, the status shows Awaiting with
`AwaitingFreshObservation` rather than Converging, since the lifecycle's
reconciliation runs first. Each status projection reads the journal again,
a small protected-path read, so the status never shows a stale journal.

A contradiction refreshes the ledger to current intent. Its tombstone or a
spent budget suppresses it; otherwise it reserves one claim, persisted before
any setter. The attempt runs the lifecycle's typed steps for the
contradicting subsystems only, overwriting drift. Each step's journaled
intent is admitted afresh: the ledger still holds the reservation, the
HyperBoost journal is unchanged and safe, the policy is still Maintain and
the Service is not stopping. Once one write is refused, no later write of the
attempt is admitted.

| Attempt outcome | Ledger |
| --- | --- |
| Every step confirmed by readback | Tombstoned Confirmed |
| A possible submission whose journal row still fences the store | Tombstoned ReconciliationUnavailable |
| Every submission settled, and the last step was refused before submitting | Tombstoned Blocked |
| Every submission settled, and a readback showed another state | Tombstoned External |
| Refused before any submission, for a cause that may clear | Reserved for one retry (D7) |
| Any other refusal, or a retry refused or changed | Tombstoned Blocked |
| Stop during the attempt | Reserved, reconciled read-only |

A reservation this runtime did not make, or one a stop left, is reconciled
read-only from the next reading: a match retires it Confirmed and a confirmed
contradiction External. An unknown HyperBoost state or an incomplete reading
keeps it. A journal row that still fences the store keeps it too, also after
a restart: the reservation stays until that row settles, its claim stays
spent, and nothing is replayed.

Native differs from managed in these ways:

- D7. A reservation whose steps were all refused before any submission is
  kept and retried once, at least 5 s later, from a fresh reading under fresh
  admission, with the claim it already spent. If the contradiction, intent,
  policy or destination changed, it is tombstoned (Confirmed when the
  reading now matches, Blocked otherwise), and so is a retry refused again.
  Managed attempts once.
- D9. A contradiction native has no recipe for is refused before reserving,
  with no claim spent: for performance, no saved destination, an incomplete
  GPU clock policy (any saved GPU clock effect: managed's classifier compares
  the driver's offsets with the saved tuning, `ThermalConvergenceClassifier.cs`
  90-105, and native reads no offsets for it, so the loop could neither detect
  a GPU contradiction nor judge its own write; a reconciliation applies the
  tuning instead) or an owned fan change still to hand back, unless the
  attempt leaves the preset for the fans' return to Automatic (manual fans
  saved on battery); for fans, fan
  intent native has no recipe for (ManualCurve without the curve loop or on
  battery, Stop, or Fixed and Maximum under a destination whose selector
  enters no manual fans on that power class) or an owned fan row no live owner
  holds; for either, no saved fan intent. Before reserving, a fan contradiction
  over an owned fan row also needs the
  continuity the fan step itself checks (`Runtime::holds_fan_continuity`:
  the live owner, its proof generation, custody and authentication), so the
  attempt is never reserved only for its fan step to refuse it. Managed
  projects unsupported fan intent onto a confirmed Automatic reading, and so
  does native, so such intent contradicts nothing then and a performance
  drift still converges. A return to Automatic carries the saved preset in
  its 0D/02 pair, as managed's fan setter carries a performance selector, so
  a fans-only attempt may write that preset.
  The lasting pause over offsets another tool changed raises the cost of the GPU
  refusal: offsets the driver reset (a hibernate, a driver restart) or left mixed
  by OpenBlade's own failed submission park automatic Performance and Fans until
  they match again, the management is relinquished, or a reapply or an explicit
  request writes them. Managed pauses there too, but its convergence loop repairs
  it.
- The no-settle ambiguity. Native's steps cannot tell a possible submission
  that did not settle by readback any further than its journal row does:
  ReconciliationUnavailable while the row fences the store. Once every
  submission settled, the attempt takes its last step's disposition, as
  managed's does. Nothing is replayed, by the running Service or a restarted
  one.
- A reservation whose persistence fails closes the ledger, so the status
  reports `ConfigurationQuarantined` where managed reports
  `InternalStateUnavailable`.
- Native does not track a device reconnect, so its refresh never invalidates
  the device authority; a changed model is still a new one.

`readiness_tests/thermal_convergence_loop.rs` drives the loop over the rig's
store, lifecycle and scripted device: a drift converged once and its tombstone
holding; Strict, an unsafe and an unreadable journal; a journal change, a
competing controller and Strict arriving between two writes; Stop before and
after a submission with a restart; a suspend and a lock refusing an attempt,
then its retry, including one an external change resolved; an ambiguous
submission and a restart with its row outstanding; a spent budget; and a
damaged and a newer ledger, running and restarted. It also pins the review
fixes: ManualCurve on AC and Fixed on battery projected onto Automatic while
a performance drift converges; no evaluation from a reconciliation's own
readings; the console probe, captures and frames over idle ticks under
Strict and Maintain; a due retry asking once per interval, a retry refused
again, and Strict retiring one unread; an unsettled row, a refused admission,
a ledger changed between writes and one refusal refusing every later step;
the fan step's convergence, mid-step refusal and Stop; the drain stopping
the loop; a left reservation retired Confirmed; a tombstone holding without
its budget; a failed and a stalled periodic read; an owned fan row a crash
left without its live owner spending no claim; a step's own read retiring a
publication as evidence; and a last step refused after a confirmed one
retiring Blocked.

#### Explicit reapply

A tombstone or a spent budget suppresses its contradiction, and the status
publishes Suppressed with its components, `Tombstoned` or `BudgetExhausted`
and `explicitReapplyRequired`, as managed does. With
`service-thermal-convergence-v1`, native serves managed's
`reapplyChangedSettings` at protocol 95 (`thermal_reapply.rs`), its only
exit. It needs no wire change: the request carries only its version and
request ID, and the reply is an ordinary operation result with the status
the request published.

Under the operation gate, in managed's order (`ReapplyChangedSettingsAsync`):

| Condition | Reply | Ledger |
| --- | --- | --- |
| An unsettled journal row (managed's pending write confirmation) | Blocked, confirm the current laptop state | Kept |
| A reservation in the ledger | Blocked, reconcile the reserved transition | Kept |
| Tombstones or budgets, and the replacement fails | Blocked, the suppression could not be retired | Kept; a failed write closes the store |
| Tombstones or budgets | Rearmed, then the rows below | Tombstones, budgets and the terminal result cleared |
| No drift | Stored, no settings changed outside OpenBlade | |
| Drift | Applied, or Blocked or Failed with what is still changed | |

The rearm is a compare-and-swap on the bytes the store holds
(`Storage::replace_convergence_ledger`), so a ledger the store no longer
holds as read, or one the encoder refuses, is kept without closing anything.
A failed write, including one refused because the file changed under the
running Service, closes the store, which the status then reports
quarantined. Once a rearm is attempted, the status
is republished from the ledger at once, before any step runs, as managed
publishes `AwaitingObservation` right after its rearm, so a request that Stop
aborts, or whose step is dropped past `RECONCILE_MARGIN`, still leaves the
rearmed status published; a client disconnect drops nothing. After a
rearm the next evaluation of the same drift reserves a fresh claim.
The drift reapply is one reconciliation scoped to the drifted
subsystems native tracks, performance, fans and the battery policy, ordered as
managed's transition order and overwriting the drift. Each step keeps its own capture,
write admission, readback and stop-on-ambiguity path, and spends no claim.
Manual fans on both sides of a performance reapply block both, with
managed's per-subsystem reasons; a changed battery policy is still reapplied. The reply names what was reapplied and
what is still changed, with each remaining subsystem's reason.

Native differs from managed in these ways:

- A temporary full charge that OpenBlade did not start is left on. The reply
  then names Battery as still changed with the battery step's reason, and the
  saved policy is not written. Managed cancels the charge.
- A caller outside the control session is closed without a reply, as for
  every mutation, where managed replies Blocked.
- The request capture precedes the pending and ledger checks, so a
  competing controller, a locked session or an unknown AC status refuses the
  request before them, as it refuses a policy change.
- Unknown Windows power blocks with managed's unclassified-adapter reply.
  An adapter only a step's own reading finds unclassified is that step's
  refusal.
- A power class changed since the last reconciliation is the lifecycle
  tick's, so no full transition runs first. A reapply that targets
  Performance or Fans pauses armed automatic Stop with `ModeChanged`, as
  managed's does ([Automatic Stop eligibility](#automatic-stop-eligibility-slice-7b)).
- The manual-fan bridge is stricter than managed's. Native counts an
  outstanding fan row as manual fans and treats saved manual fans at either
  AC class as manual, because the step's own adapter reading is what tells
  the two classes apart. Managed reads the confirmed fans and the class it
  resolved. Native therefore blocks every performance reapply managed
  blocks, and may block one managed would apply.

`tests/data/thermal-reapply-vectors.json` holds managed's replies, the
ledger each leaves and whether it wrote, recorded by
`ServiceControlRuntimeTests.NativeThermalReapplyVectors.cs`.
`readiness_tests/thermal_reapply.rs` replays each row through the framed
dispatcher over the convergence rig, and pins a rearm followed by the same
drift converging again with a fresh claim, a rearm that cannot persist and
its immediate quarantined publication, the pending and in-flight blocks
writing nothing, a rearm published before the first step of a reapply whose
client disconnected, which then converges the drift, a Stored reply after a
rearm, unknown Windows power, a performance-only reapply running no fan
step, and the manual-fan bridge on both power sources. `thermal_reapply.rs` checks the
three reply summaries.

## Fan Stop without its guardian (`service-fan-stop-v1`)

Managed's production composition wires `GuardianFanStopBackend` over
`WindowsFanStopGuardianClient`. When that client cannot verify the guardian it
reports `GuardianUnavailable` with no message of its own, so
`FanStopController` publishes Unavailable and refuses Stop and Automatic when
its startup disposition is Clear (see the startup fence below). The
`service-fan-stop-v1` feature serves the four Fan Stop requests as managed
does in that state. It implies `service-profiles-v1`, adds the
`service-fan-stop-v1` capability marker, and both package readers refuse it
by feature and by marker (`native_package.rs`, `WindowsNativePackage.cs`), so
no packaged composition implies it. Nothing in it touches hardware: the
guardian, its EC mailbox and its ownership lease are planned separately.

- `setFanStopMode` replies `Blocked` with the published status message for
  both modes: the unavailable message on exact RZ09-0581, and the
  no-evidence message without it. Automatic first pauses automatic Stop
  (`ManualAuto`), as managed's `SetFanStopModeAsync` does before it
  dispatches. Managed's source answers Automatic with `Blocked`, not with a
  stored "no ownership" reply; the vectors record that.
- `resumeAutomaticFanStop` replies managed's `Blocked` refusal and arms
  nothing; with the guardian controller it follows managed's checks
  ([Automatic Stop eligibility](#automatic-stop-eligibility-slice-7b)).
- `setFanStopSettings` takes managed's codec checks
  (`FanStopSettings.IsWellFormed`, members optional over managed's
  initialisers, unmapped members refused), then managed's session and
  configuration checks, then stores the settings in the preferences
  document through the profile store's aggregate transaction
  (`Storage::save_fan_stop_settings`). Equal settings are not written
  ("already saved"). Saving them disables, arms or leaves automatic Stop as
  managed's eligibility does. An enable arms only if no boundary was raised
  since its ingress; otherwise it is stored and replies managed's "Fan Stop
  settings saved; Automatic Stop remains paused after a concurrent control
  boundary."
- `setBatterySaverFanStop` refuses a preserved configuration first, then
  enabling, because RZ09-0581 has no Battery Saver fan stop
  (`SupportsBatterySaverFanStop` false). Turning it off stores the Battery
  profile's `stopFansInBatterySaver` with the committed preference bytes,
  only when it changes (`Storage::save_battery_saver_fan_stop`).

Both saves share `Storage::commit` with `save_profiles` and the thermal
policy save, so a failed write restores the prior aggregate, a stage that
cannot be removed refuses the save without writing, an uncleared record
quarantines the store, and a restart reads only what is durable
(`profile_storage_tests.rs`, `fan_stop`).

On exact RZ09-0581 host metadata the status publishes managed's
`fanStopStatus` with reason `GuardianUnavailable` and the unavailable
message, and the capability record of an identified status carries
`hasFanStopTrialEvidence` and `hasFanStopSourceEvidence`. `supportsFanStop` stays false. A composition
without the feature keeps the no-evidence status and both flags false.

`ServiceControlRuntimeTests.NativeFanStopVectors` records managed's replies
and statuses for each case through the real runtime and the v95 codec into
`tests/data/fan-stop-vectors.json`, and the evidence flags from the
production factory's own predicates. The native readiness tests replay every
row through the framed dispatcher (`readiness_tests/fan_stop.rs`) and the
capability tests compare the record in every lane.

The automation eligibility the requests change is the domain's
`fan_stop::eligibility` (managed `AutomaticFanStopEligibility`, its
generation, unconditional and if-armed pauses, compare-and-swap arm and
projection), and `fan_stop::thermal` ports `FanStopThermalPolicy` for the
guardian (the `fan-stop` domain feature). `FanStopDomainNativeVectorsTests`
records both through managed into `tests/data/fan-stop-domain-vectors.json`,
and `openblade-domain/tests/fan_stop_vectors.rs` replays every row.

`fan_stop::automatic` ports the automatic Stop cool timer and cool predicate
of `MaintainAutomaticFanStopAsync` (`ServiceControlRuntime.FanStopAutomation.cs`)
from its epoch check on. `CoolTimer::reset` is `ResetAutomaticFanStopTimer`;
`CoolTimer::observe` takes one acquisition (reading, start and completion
ticks, whether its deadline fired) and the current eligibility generation.
It resets the timer when the generation differs from the one it belongs to,
resets it on a sample `IsValidSample` refuses, restarts the cool interval
when the sample started before the last one completed or more than 2 s
after it (the read's own latency is never counted as a gap), and reports `Due`,
resetting itself, once valid samples have been cool for
`secondsBelowLimits`. Cool is CPU below its limit, GPU below its limit
unless powered down, and, in the Auto end mode, an inactive GPU. The host
keeps every precondition (settings, eligibility, power, admission, session,
lifecycle) and calls `reset` where managed resets; the Service's monitor is
[Automatic Stop](#automatic-stop-slice-7e). Two differences in shape, not behaviour: managed's separate
epoch check before the read is folded into `observe`, which is equivalent
because the eligibility must be unchanged across the read for `observe` to
run at all; and the sample's age is computed from the acquisition's ticks,
so the host passes no age of its own.
`ServiceControlRuntimeTests.FanStopAutomaticNativeVectors` drives the real
runtime through the automatic Fan Stop harness (one `MaintainFanCurveAsync`
pass per step, manual clock, scripted temperatures, each row in its own
configuration directory) and records the timer's private state after every
pass into `tests/data/fan-stop-automatic-vectors.json`;
`openblade-domain/tests/fan_stop_automatic_vectors.rs` replays every row.
Managed resets the timer whenever it arms, so the rows reach its epoch
check by replacing the eligibility with an armed one of the next
generation; the canceled-read row waits for managed's real 2 s sample
deadline.

### Startup fence

Managed computes `StartupDisposition = store.InspectStartup()` even when the
guardian is unavailable (`WindowsFanStopGuardianClient.cs`): any
`<machineData>\FanStopGuardian` entry named `pending.json` in any case, a
directory included, makes it Unresolved, and an inspection that throws makes
it Unknown (`FanStopGuardianTransport.cs`). The domain's
`fan_stop::reservation` ports that store: the inspection, the reservation's
exact bytes and strict decode, and the reserve, read, finish and abandon
transitions over an injected file store. `FanStopReservationNativeVectorsTests`
records managed's store into `tests/data/fan-stop-reservation-vectors.json`,
and `openblade-domain/tests/fan_stop_reservation_vectors.rs` replays every row
over a memory store, with the crash points between the durable steps.

The native Service reads the store once, read-only, when it starts
(`fan_stop_startup.rs`): it pins `<ProgramData>\OpenBlade` and verifies it
and its ancestors as every installed record under it is verified, opens
`FanStopGuardian` relative to that root without following a reparse point,
verifies it with the plain directory policy and managed's rights check (no
Allow rule, inherited or inherit-only, grants a principal other than SYSTEM,
Administrators or TrustedInstaller a mutation right), and enumerates its
entries. While
the disposition is not Clear, as managed's `RequiresRecovery` and
`BlocksOrdinaryHardware`:

- status publishes managed's RecoveryRequired `fanStopStatus` ("Fan-stop
  startup ownership is unresolved; commands remain fenced.", state 4, neither
  Stop nor Automatic allowed) on every device, and `writesBlocked`;
- `setFanStopMode` replies Blocked with that message for both modes,
  `setFanStopSettings` replies managed's recovery refusal after its
  configuration check, and `resumeAutomaticFanStop` its usual refusal;
  `setBatterySaverFanStop` is unchanged, as in managed;
- every native writer pauses with that message before the one-shot pending
  record: `ReadSource::laptop_control_pause` and `write_pause` over it cover
  the thermal, fan, battery, display-brightness, keyboard owner, lighting,
  lighting stream, one-shot, temporary-charge and profile-trigger writers,
  the lifecycle triggers included. Display brightness refuses a release
  too, as managed does;
- a one-shot request replies before it reconciles anything, as managed does:
  the record's pending message while it requires reconciliation, otherwise
  "This laptop control is unavailable right now.";
- mailbox observation reads nothing, as managed `ObserveAsync` returns while
  its guardian blocks ordinary hardware, and the origin tick owes no one-shot
  reconciliation, so the record's getters send nothing;
- the keyboard maintenance step returns before it neutralizes the
  display-brightness usage or reads the keyboard, as managed
  `MaintainDriverModeAsync` does;
- the owned HyperBoost exit at Stop and at a low-power boundary is refused
  before it reads, as managed `SetHyperBoostCoreAsync` is Blocked: nothing is
  sent and the journal keeps the ownership for the next start. Once a
  capture in this process has loaded that ownership, Stop reports the exit
  as not made. The owned cleanup lane refuses every other
  cleanup but the fan handback as well (`ReadSource::mutate_cleanup_in`);
  managed's fan handback has no such check, and no fan is owned while fenced.

A Clear startup changes nothing. The one-shot record's own reconciliation
and status keep the one-shot pause alone. The readiness tests pin the replies
through the recorded Fan Stop vectors (`startup` rows) and one test per
writer (`a_fenced_startup_*`).

Nothing reconciles the store in this composition, so the fence lasts for the
process, as managed's does: its guardian client inspects the store once, when
it is created, and nothing clears a disposition that was not Clear.

### Deviations from managed

- The store directory must pass the plain directory policy; managed accepts
  any directory whose owner and mutation rights are trusted. An inherit-only
  grant of GENERIC_ALL or GENERIC_WRITE counts as a mutation right, which
  managed's `FileSystemRights` mask does not name. A stricter refusal gives
  Unknown, which fences, so it can only fence more.
- Native knows owned HyperBoost only from a capture of the owner's store in
  this process. Until a request captures that store, a fenced Stop finds
  nothing owned, exits nothing and succeeds, where managed reports its exit
  Blocked. Nothing is sent either way and the journal keeps the ownership;
  only the Stop's reported outcome differs.
- At stop, managed refuses the mailbox handoff while the fence holds
  (`RequireMailboxGuardianQuiescent`); native's transport retirement is
  unchanged.
- A caller without the control session while the configuration is
  quarantined: managed checks `ConfigurationIsAdmitted` first
  (`ServiceControlRuntime.cs`) and native checks the session first
  (`fan_stop_mutation.rs`). Only the reply message differs.

- Evidence comes from the matched host metadata (`RZ09-0581`), not from a
  device observation, and the capability record carries it only once a
  confirmed state identifies the model.
- The caller's saved settings and automation state are projected only after
  that caller's own Fan Stop or thermal request has captured the store.
  Before then, and in another user's view, the status shows the managed
  defaults. `batterySaverFanStopStatus` stays absent.
- Once that request has retained the pair's policy, a status read shows the
  saved settings and automation state in low power too, as managed does
  (`ProjectAutomaticFanStop` reads the preferences whatever the write
  admission). The write capture is refused there, so the read takes the
  storage-only capture, which succeeds in low power alone
  (`Runtime::capture_saved`, with `service-profile-triggers-v1`), or the
  write capture's own `Ok` that no longer authorizes
  (`project_fan_stop_read_only`). The projection only reads: `canStop` is
  `false`, the user binding redacts another pair's view, and every write
  keeps its own admission. The storage-only capture it may take is not free
  of effects: it opens the user's store when none is cached (which may write
  a pending migration), evicts another user's cached store, registers the
  Fan Stop power sink and updates `captured`, and it also succeeds once the
  lifecycle is exhausted. A later slice replaces it with an identity-only
  preference capture, which has none of these effects. A locked session and a competing controller refuse the
  storage-only capture as well, because it keeps every check of the write
  capture but the lifecycle epoch, so the status shows the defaults there,
  where managed shows the saved settings. Reading them needs a capture
  that skips the lock and controller checks; the later preference-capture
  slice adds it for every saved-preference member and replaces this deviation. The
  same applies to the other saved members (profiles, overrides, convergence):
  they stay at the public view outside an admitted capture, where managed
  shows them, because their projection changes store state
  (`Storage::observe_windows_power` ends temporary overrides).
- Automatic Stop pauses at managed's mode, session and lifecycle
  boundaries here too, so the published pause reason follows managed's.
  Without a guardian and the automatic monitor nothing can enter automatic
  Stop, and without a guardian the power,
  recovery and completion pauses, which only a guardian's maintenance pass
  raises, are not taken
  ([Automatic Stop eligibility](#automatic-stop-eligibility-slice-7b)).
- A caller outside the control session is closed without a reply, where
  managed answers its session refusal. A store failure replies `Failed` with
  the store's reason, where managed's exception ends the request without a
  result. A refused request capture (competing controller, locked session,
  unknown AC status) replies `Blocked` with the capture reason, where managed
  stores the settings.
- A preserved aggregate found while serving answers both saves with
  managed's preserved-configuration replies, and a settings save pauses
  automatic Stop for a safety condition. Managed's first save over an
  aggregate that changed since it loaded instead raises its quarantine
  exception, which pauses it the same way. The quarantined store then
  projects managed's defaults, so the pause does not show in status.
- The settings decoder is stricter than managed's web defaults: member names
  must be exact camelCase and numbers must be JSON numbers.

### Direct-duty journal and operation (domain only)

The guardian's durable record and its write sequence are ported to
`openblade-domain` behind the `fan-stop` feature, without I/O and without a
caller. Nothing in the Service composes them; the guardian process, its
mailbox transport and byte port are planned separately.

- `fan_stop::journal` ports `So6120DirectDutyJournal`: the three formats
  (`OBSO6120J1` owned two-fan Stop, `J2` attended planned trial, `J3`
  three-fan), the exact frame bytes (little-endian length, body, SHA-256 of
  the previous hash and the body), the 8 MiB, 256 KiB and 4096-record
  bounds, the record bodies byte for byte as managed's `JsonSerializer`
  writes them, and the strict decode. The decode refuses what STJ refuses even
  inside a member it skips: a repeated name after unescaping, an undecodable
  name and nesting deeper than `MaxDepth` 32. Every append is checked against
  managed's transitions before its bytes are written, and a failed append
  faults the journal for good, whatever reached the file. The host supplies
  the file through `Files`.
- Inspection reports what the records establish and nothing more:
  `Inspection::recovery` is `Complete` only for an uncorrupted journal whose
  handback completed; every other journal, a fenced one included, needs
  read-only reconciliation. A torn or corrupt tail counts as unresolved work
  with a possibly published permission write.
- `fan_stop::duty` ports `So6120DirectDutyCoordinator` and
  `So6120DirectDutyAutoExit`. Effects are typed `Boundary` calls (claim,
  read, record an intent, admit, submit one owned field, record a
  non-submission, checkpoint or fence), never port or mailbox commands. An
  intent precedes every submission; a write is confirmed only by its
  transaction and a full snapshot; a write known not to have been submitted
  is recorded and stops without a fence; anything unresolved fences, after
  which nothing is submitted; entry and exit are each attempted once.
  `enter_prepared` takes a planned trial's duties and its two PWM looks
  from the plan, as managed's `EnterPrepared` does; `enter` takes no plan.
- The session's pure rules are ported beside it: `known_unsubmitted`,
  `transfer_outcome`, `CommandEvidence`, the owned Stop's 45 s entry and
  60 s Auto budgets, coast observation and owned-Stop verification.

`FanStopJournalNativeVectorsTests` (`OpenBlade.Capture.Tests`, regenerated
with `OPENBLADE_REGENERATE_NATIVE_FAN_STOP_JOURNAL_VECTORS`) records managed's
journal and coordinator into
`tools/openblade-windows-host/tests/data/fan-stop-journal-vectors.json`:
journals built through the public API with injected write faults, single
bodies framed after a valid prefix (decode strictness, read-only and ignored
members, every transition refusal), damaged frames, and coordinator runs over
a scripted controller whose fault list overrides any call. Each row records
every body, whether it was accepted, the file's hash and the inspection, or
every boundary call and result. `openblade-domain/tests/fan_stop_journal_vectors.rs`
replays every row and adds the crash points managed does not record: a
record before submission, a published write without its result, a readback
without its checkpoint, a torn record, a failed append whose bytes landed,
and a reservation that could not be finished.

Deviations from managed:

- An intent whose payload names no mutation is refused as corrupt; managed
  dereferences null.
- `DutyOperation::restore` restores from the operation's latest checkpoint;
  managed's `Restore` takes the checkpoint as an argument.
- The session's transfer journaling (prepared requests, publication and
  their results) is not ported here. The mailbox reports each transfer to
  its `Ledger`; the guardian session will record them in this journal.

### Safety sampler and Stop admission (domain only)

`fan_stop::sampler` ports the decisions of `So6120ServiceSafetySampler` and
the pure conditions of `So6120ServiceAdmissionPolicies`,
`So6120ServiceDutyPlatform` and `FanStopPowerTransitionPolicy`, without the
worker, clock or suppliers. The host reports each cycle's timestamps and
readings, and the sampler decides:

- A cycle is a proof only when its whole duration, from its start to its
  completion, is within the two-second bound, it was not canceled, volatile
  admission held, and the entry or continuation thermal rules admitted it.
  An in-flight entry cycle stays an entry sample after the owned handoff.
- `read_fresh` returns the current proof only while it is admitted and at
  most two seconds old, measured from its cycle's start. Anything else ends
  the sampler with a safety condition, and every end is sticky: a later
  valid cycle never revives it, and the first end reason wins.
- Volatile admission needs chronological metadata within the bound, the
  bound non-interactive console session, a known AC line, no competing
  controller, and the original Service as the only OpenBlade writer; the
  process identity check runs last. A session change is its own end reason.
- Power: managed's adapter classification, the transition policy (an
  upgrade or an unknown source requires Auto, a lower source keeps Stop
  only after readback), the two-second reuse of a typed power read, the
  cached entry check, the continuation rule (USB-C or battery) and the owned
  power monitor between native operations. An ownership verification that
  does not confirm a read is an error, as managed's throw is:
  `OwnedStopStep` maps it to `RecoveryRequired` without Auto, and only a
  confirmed refusal to `ReturnToAutomatic`.
- The entry power gate admits only a resolved USB-C source, as managed's
  does. That is evidence scope, not a firmware contract: the attended trials
  and the caller-loss validation cover exact RZ09-0581 at USB-C Balanced
  only (`docs/so6120-fan-stop-crash-recovery.md`), and managed's `EnterCore`
  and `FanStopController` describe the captured selector and adapter as
  experiment scope. No reviewed source makes the Stop or Auto commands
  depend on the adapter. The port keeps the gate for parity; widening it
  needs attended validation and an owner decision.

`openblade-domain/tests/fan_stop_sampler.rs` drives these with explicit
timestamps against the expectations of managed's
`FanStopServiceSafetySamplerTests`, `FanStopOwnedPowerMonitorTests`,
`FanStopPowerTransitionPolicyTests` and `So6120ServiceAdmissionPolicyTests`.
No real sensor, session, power or process supplier runs. The host adapter
behind `service-fan-stop-v1` is not added: it needs guardian suppliers
(sensor, session, power and process reads) that do not exist yet.

Deviations from managed:

- Managed's policy reads its clock inside `Observe`, just after the cycle's
  completion stamp; the port passes that stamp.
- A refused volatile admission carries the detail `stage=Volatile` instead
  of managed's full metadata text.

### EC host mailbox (domain only)

`fan_stop::mailbox` ports `So6120HostMailboxTransaction` with the transfer
and snapshot rules of `So6120DirectDutySession`, and `fan_stop::contract`
ports the ten `FanStopModelContract` entries. Both sit in `openblade-domain`
behind `fan-stop`: the transaction is pure framing over an injected port, and
it produces the journal's `MailboxResult` and the `duty` dispositions, which
`openblade-protocol` cannot depend on. The unsafe InpOut edge will implement
`BytePort` in `openblade-platform-windows`, which already depends on the
domain, and hold nothing else. Nothing opens `\.\inpoutx64` yet.

- A `Mailbox` owns one `BytePort` for one catalog `Contract` and offers only
  `read_duty`, `stop(StopStep)` and `auto(AutoStep)`. The port can address
  only the six mailbox fields (`90`-`94`, `A0`); the register-level
  transaction is private. Stop steps write zero staging, FE, or the captured
  override with bit 6 set and bit 5 clear. Auto steps restore a profile's
  normal selector, an override with bits 5 and 6 clear, or a saved staging
  byte. Any other step is refused before a record or a port call.
- The transaction keeps managed's framing and bounds: idle check, fresh
  status, descriptor and payload staging, rereads before and after the
  publication admission, the command byte last, polls paced across one
  deadline of at most 5 s, then fresh `80` status, an unchanged descriptor
  and, for a write, a distinct confirming A0. Cancellation and the deadline
  are checked around every call. A command counts as possibly submitted once
  its publish byte may have reached the device: a raised call, a success, or
  any effect other than not performed.
- Each transfer begins and finishes through the session's `Ledger`, and the
  `Prerequisites` admit and record each request. A transfer that is neither
  completed nor known unsubmitted fences the mailbox, as does a failed
  ledger record or a changed RZ09-0483 board identifier after a possible
  write. The first reason is kept and nothing is submitted afterwards.
  `read_duty` reads the board identifier first where the contract has one,
  then the thirteen fields in managed's order within the 30 s snapshot bound.
- An unwind out of the transfer also fences the mailbox. One out of the
  ledger's `request_id`, `begin` or `finish` around the transaction leaves
  `JournalUnresolved`, as their errors do. One inside the transaction, from
  the port, the prerequisites or the pacing, leaves `CommandUnresolved`.
  The transfer stays in flight from its begin record until its result
  record and fences are applied.
- The port is released exactly once, by `close`, which returns the close
  evidence, or by `Drop`, which discards it.
- The Stop and Auto steps bound which bits change; the other bits of each
  whole byte are preserved only because `DutyOperation` computes the values
  from its confirmed checkpoint, the outer owner's obligation in managed.
- `BytePort` is a raw mailbox channel by necessity. The future InpOut
  adapter must stay private to its crate, and its callers must be able only
  to build a `Mailbox` from it.

`FanStopMailboxNativeVectorsTests` (`OpenBlade.Capture.Tests`, regenerated
with `OPENBLADE_REGENERATE_NATIVE_FAN_STOP_MAILBOX_VECTORS`) records the
managed catalog and 125 managed transactions over a scripted controller into
`tools/openblade-windows-host/tests/data/fan-stop-mailbox-vectors.json`:
framing for reads and each owned write, refused fields, busy bytes at each
check and during polling, replacement commands, the poll limit, each
deadline point, including a poll wait rounded up from a sub-millisecond
budget, cancellation at each step, port failures and raised calls before, at
and after the publish byte, and malformed status and descriptors.
The crate's mailbox tests replay every row through the mailbox's own
transfer path and check its ledger, fence, command evidence and single
release. `openblade-domain/tests/fan_stop_mailbox.rs` compares the catalog
and drives the direct-duty Stop and Auto through the public mailbox.

Deviations from managed:

- A transaction is consumed when it runs, so `AlreadyUsed` cannot occur.
- `Prerequisites::request_id` supplies request identifiers; the domain has
  no random source.
- Port calls name a typed field and receive the remaining deadline;
  managed's adapter refuses other indices at run time and takes no deadline.
- A raised port call records the type name its adapter reports rather than
  a .NET exception type.
- Every prerequisite refusal counts as the session's soft refusal. The trait
  requires that a refusal submitted nothing, which is when managed's
  `Prepare` and `AdmitPublication` return false. `Prepare` refuses before
  its record; `AdmitPublication`'s second session check refuses after
  `RecordPublication`.
- Before any publication, `Interrupt::Cancelled` from `prepare` or
  `admit_publication` ends the transfer as `Cancelled` and known
  unsubmitted, without a fence. Managed's `FreshAdmission` fences
  `AdmissionRefused` on any exception, including cancellation. After a
  write's command may have been published, a cancelled confirming read is
  unresolved and fences `CommandUnresolved`; managed fences there too, with
  its deferred `AdmissionRefused` as the first reason.
- The mailbox fence holds only the mailbox's own reasons. Session reasons,
  such as that `AdmissionRefused` or managed's `Reassess` refusal, cannot
  be injected into it until the session is wired in (slice 5).
- Writes are narrowed to the owned Stop and Auto bytes; the transaction
  keeps managed's own allowlist, including Manual, as a second gate.
- Managed has no unwind; a Rust panic fences the mailbox instead. Around
  the transaction this matches managed's journal-exception fence. Inside it,
  an unwind from a prerequisite's journal write is classified
  `CommandUnresolved`, where managed's `Store` would record
  `JournalUnresolved` first: the panic cannot say which callback write
  failed, so the command reason is kept.

The InpOut `BytePort` and its handle are below (guardian port), and so is
the owner that wires the session's `Ledger` to the journal, and the
guardian process that composes them. The Service backend is below (the
Service's owned Fan Stop).
Admission is below.

### Guardian admission (domain and readers)

`fan_stop::admission` in `openblade-domain` (`fan-stop`) ports the Service
owner's admission: the stages of `So6120WindowsSupervisedMetadata`,
`So6120SupervisedAdmission.MatchesDriver`, the decisions of
`So6120NativeAcquisition.PinDriverFile`, `So6120ServiceModelAdmission`
and `So6120ServiceDutyPlatform.Assess`. Each stage reads through a small
trait. `openblade-platform-windows` implements all six readers (Host,
Smbios, Hid, ConsoleAndPower, Driver and Controllers) and the driver file
pin behind its `fan-stop-admission` feature. Every reader is a query: none
changes a setting or controls a service, the only device it opens is a
HID interface with no access rights to read its identity, and nothing
opens `\\.\inpoutx64`. The owner that runs the stages belongs to slices 5
and 6. The contract table stays `fan_stop::contract`.

- Capture runs managed's stages in order: Platform (Windows, x64
  process), Host, Smbios, Hid, ConsoleAndPower, Driver, Controllers. The
  first failing read names its stage and error code. A malformed SMBIOS
  table is not a read failure: it yields no EC version, which the model
  check refuses.
- Host: x64 Windows 11 client (10.0.22000 or later), then the manufacturer
  and the exact product name in `HARDWARE\DESCRIPTION\System\BIOS`, then in
  `SYSTEM\CurrentControlSet\Control\SystemInformation`, from the 64-bit
  registry view, unexpanded. The first failing read is the refusal, with
  managed's reason and wire value. SKU and BIOS version are read
  best-effort as diagnostics and never refuse.
- Smbios: the boot's raw `RSMB` table, 8 bytes to 1 MiB, parsed by a pure
  function. A header length that disagrees, a structure shorter than its
  header or past the table, an unterminated string set, a second Type 0, a
  Type 0 too short for the EC fields or reporting `FFh`, or no four-byte
  Type 127 yields no EC version.
- Hid: the present HID interfaces, each target opened as managed's
  `MetadataOnlyHid` (no access rights, share read and write) for its
  attributes and caps only. The contract's exact vendor and product, usage
  page 1, usage 2 and 91-byte feature reports. The HID firmware version is device metadata and
  is ignored, as managed since 59e98a48 (0.79.2): exact RZ09-0581 units
  report a nonzero one.
- ConsoleAndPower: the AC line status, the process session, interactivity
  and the active console session.
- Controllers: every process and every Win32 service in any state.
  `OpenBlade.Service` processes are writers; a known controller process,
  or a service whose key or display name is a controller alias and that is
  not stopped, is detected. Like managed, the SCM enumeration omits a
  service whose security descriptor denies this caller status access.
- Driver: the `inpoutx64` service's `ImagePath` names
  `%windir%\System32\Drivers\inpoutx64.sys` (or its `\SystemRoot\`,
  `%SystemRoot%\` or relative form); the service is a running kernel
  driver (type 1, status 4); the file is not a reparse point, is exactly
  15008 bytes and has the reviewed SHA-256; and the DOS device targets
  `\Device\inpoutx64`. This is raw hardware admission, not the
  installed-driver API compatibility policy: another InpOut build is
  refused until it is reviewed.
- Assessment refuses in managed's order: unresolved power, stale metadata
  (run, ordering and the 5 s age), the model (journal identity, host, EC
  version, HID), session, driver, controllers, then handoff. Firmware
  selection and the initial and acquire refusals keep managed's messages.
- Fresh per submission: an owner captures again before every command. Once
  the driver file is pinned it reuses only the boot EC version, because the
  table is the boot's, and the pinned digest, because the share-read pin
  prevents writes. The Driver stage still rereads `ImagePath`, the SCM
  type and status, the reparse attribute, the DOS target and the pin's
  length. Every other stage is read afresh.
- The pin checks the path rule first, then refuses a reparse point at every
  component below the root, opens the file share-read without following a
  reparse point, and requires the held handle to be a regular file whose
  normalized final path is the expected one. Only then does it compare the
  held file's length and SHA-256. While held, the file cannot be written,
  renamed or deleted. The caller passes a Windows directory read afresh
  for each pin, as managed rereads it inside `PinDriverFile`.
- Managed `Assess` also requires the stamp's clock to be the owner's
  (`ReferenceEquals(stamp.Clock, clock)`). The native stamp carries no
  clock, so using one monotonic clock for capture and assessment is the
  owner's contract (slice 5).

`FanStopAdmissionNativeVectorsTests` (`OpenBlade.Service.Tests`,
regenerated with `OPENBLADE_REGENERATE_NATIVE_FAN_STOP_ADMISSION_VECTORS`)
records the managed host identity reads, SMBIOS parsing, HID path parsing
and targeting, driver path rules and metadata, model assessment, firmware
selection and refusal messages into
`tools/openblade-windows-host/tests/data/fan-stop-admission-vectors.json`.
`openblade-domain/tests/fan_stop_admission.rs` replays every row and pins
the capture, assessment and acquire orders from managed's source, which
cannot run offline. The platform tests drive the readers' decisions with
scripted values and the pin against private temporary files, including
junctions, a leaf symbolic link where one can be made, non-canonical
Windows directory spellings, and wrong length, digest and path. No test
reads the registry, firmware tables, SCM, power or session state.
`FanStopPlatformNativeVectorsTests` (regenerated with
`OPENBLADE_REGENERATE_NATIVE_FAN_STOP_PLATFORM_VECTORS`) records the HID
stage's exception HResults, the controller names and their comparisons,
and managed's alias and process lists into
`fan-stop-platform-vectors.json`; the HID and Controllers sequences run
over scripted suppliers against those rows.

Deviations from managed:

- Path and digest text compares without case for ASCII letters only. A
  non-ASCII case variant that `OrdinalIgnoreCase` would accept is refused.
- The pin and the reader's file open are stricter, as above. Managed checks
  only the leaf's reparse attribute and follows a leaf replaced afterwards.
- A HID interface list containing a lone surrogate is refused, and a
  registry value containing one decodes to U+FFFD, so neither can match.
  Registry strings lose one terminating NUL, as managed's `GetValue` does;
  any other NUL is kept.
- Failures carry HRESULT codes rather than .NET exception types. Most are
  `HRESULT_FROM_WIN32` of the failed call, so a missing driver service
  reports `ERROR_SERVICE_DOES_NOT_EXIST` rather than managed's
  `InvalidOperationException`. The codes are diagnostic; every failure
  still refuses.
- The OS architecture is `IsWow64Process2`'s native machine, as managed's
  `OSArchitecture`, so an emulated x64 process on Arm64 is refused. A
  machine managed does not name fails the platform read rather than
  reporting a mismatch; both refuse.
- The Windows directory is the system directory
  (`GetSystemWindowsDirectoryW`), from which the kernel loads drivers,
  rather than a per-user known folder.
- Managed's `RegistrySourcesMismatch` checks cannot fail on the
  model-scoped path, and the developer exact-version identity is not part
  of the Service's admission; neither is ported.
- The domain owns the SHA-256 dependency, so the platform feature adds
  only Windows SDK modules, plus the domain's pure `profile-set` rules for
  managed's `OrdinalIgnoreCase` name comparisons.
- The HID probe opens only a `\\?\hid#` interface path. Any other path is
  refused as its candidate's failure (`ERROR_INVALID_NAME`) without an
  open; managed opens whatever the enumeration returned.
- The service list is read to completion with the resume handle. Managed
  ignores its second `EnumServicesStatusEx` result and can admit a list
  cut short by a service registered between its two calls.

### Guardian port (InpOut)

`fan_stop_port` (`openblade-platform-windows`, `fan-stop-port`) ports
`So6120InpOutBytePort`, `So6120OwnedInpOutHandle` and
`So6120NativeAcquisition.OpenDevice`. Its one entry, `open_mailbox`, takes
the held driver pin, opens `\\.\inpoutx64` with no access rights and
returns the domain `Mailbox` over the port, which exposes nothing else.
The port issues only the reviewed byte IOCTLs on the fixed `0x300`/`0x301`
pair, with managed's encodings and result mapping
(`fan-stop-platform-vectors.json`). It holds its own share of the pin
until its handle closes; a release that is not known clean keeps the pin
for the process.

Deviations from managed:

- One port at a time per process. Opening takes a process latch before the
  device, as managed takes its `Global\OpenBlade.SO6120.SupervisedDirectDuty`
  semaphore, and refuses with managed's "already active" message while a
  port is open. A failed or unresolved release keeps the latch for the
  process, as managed retains an unresolved owner. The latch is
  process-wide, where managed's semaphore is machine-wide.
- The device is opened overlapped, so a request the driver stack pends is
  bounded by its budget: it is cancelled and drained for 250 ms. One that
  still has not completed reports `MayHavePerformed`, keeps its buffers for
  the process, and fences the port: later calls are refused as by a
  disposed managed port, and the release fails. Managed blocks instead.
- That bound covers only pended requests. The reviewed driver completes
  its byte IOCTLs in dispatch (`so6120-host-mailbox-contract.md`), so a
  stall there blocks the call as it blocks managed: the budget is not a
  watchdog for the guardian.
- A request whose event or buffers cannot be allocated is reported not
  performed. The port never raises.

The port's tests drive its sequences over a scripted device and its
overlapped machinery over a private temporary file opened as the device
is: an immediate refusal, a synchronous completion, a request that pends
and completes, one cancelled after its budget, and one abandoned. No test
opens `\\.\inpoutx64`.

### Guardian owner composition (slice 5b)

`fan_stop_owner` in `tools/openblade-windows-host`, behind the
`service-fan-stop-guardian-v1` feature that no Service or Agent build may
enable, composes the owner the separate guardian process hosts for one
owned Stop. It ports `Program.ExecuteOwner`, `So6120ServiceDutyPlatform`
(acquisition, per-command admission, the entry and continuation hooks and
the power reads), `So6120ServiceStopProgress`, and
`So6120DirectDutySession` with `So6120OwnedStopSession`. The decisions stay
in `fan_stop::duty`, `mailbox`, `journal`, `admission` and `sampler`; the
owner only composes them. Every operating-system effect crosses the `Host`,
`Clock` and `Safety` seams: the admission readers, the driver pin, the
typed mailbox factory (slice 5a's `fan_stop_port::open_mailbox`, which
never hands out its InpOut port), the adapter-power query, the journal
files, the sampler worker, the stop signal and the `ReturningToAutomatic`
publication.

- Order: the caller's stop, firmware selection, the identity, the stop
  again, the developer marker, the first admitted capture, the sampler's
  first proof, the stop again, the pin, a second admitted capture with the
  pin held, the mailbox, the stop again, the USB-C read, the journal, the
  journaled direct-zero entry, the coast, then held Stop or Auto.
- Every command captures and assesses afresh on the owner's one clock;
  every write has a durable intent and transfer record first; any refused
  admission, failed record or unresolved transfer fences at once, and Auto
  is attempted at most once, never after a fence.
- The terminal rule is managed's catch: no possible mutation, no pending
  native command and a confirmed release refuse; anything else is
  `RecoveryRequired`, which keeps the mailbox, the pin and the journal.
  The mailbox and the pin are released only explicitly: dropping a held
  owner or a recovery, or unwinding through one, leaks them rather than
  closing the port or releasing the pin with FE active.
- A held owner offers `hold`, `auto` and `caller_lost`. The owned-Stop
  verification read stays crate-private: `hold` already runs managed's
  power-transition verification, so the process shell has no caller for it.
- Terminal texts are cut at managed's 1024, 900 and 640 UTF-16 code units.

Deviations from managed:

- An existing journal in the run root is inspected before acquisition.
  Managed refuses it only at journal creation, after opening the port; the
  owner reports a pending one as recovery and a complete one as refused,
  with nothing opened. A present journal it cannot open, check or read,
  such as one a live owner holds unshared, is also recovery: it may record
  a submission, so it is reconciled read-only rather than refused as
  managed's failed `CreateNew` open is (`Program.cs` 219, 322-345). A
  store or run root it cannot verify, before any journal is found, is
  refused with its cause, as managed refuses.
- A caller's verification read is admitted only while the held Stop's
  remaining verifications and Auto stay journalable. The journal is
  bounded (4096 records, 8 MiB) and each snapshot journals about 53
  records. The reserve counts Auto's records from the restore's shape
  (`DutyOperation::restore_calls`) plus two held verifications (only a
  power downgrade verifies, and an upgrade ends Stop), and prices bytes
  from the largest snapshot, write and record already appended, doubled.
  The doubling rests on Auto's time budget: its transfers are declined
  after 60 s and each further poll waits 16 ms, so the slowest Auto the
  budget allows adds less than one more Auto at the fastest EC. A test
  derives that Auto from the two constants. A declined read sends
  nothing, reports that the reserve declined it, and leaves Stop held.
- The owner's own verifications (at most four in the coast and one per
  power downgrade) are not reserve-gated, as managed's are not. At the
  slowest EC whose entry and Auto fit their budgets, Stop holds through
  all of them and Auto completes.
- The coast's one-second wait reads the caller's stop every 100 ms, where
  managed's wait returns as the stop is raised.

The capture readers recheck the SYSTEM identity at every capture, as
managed does; slice 5c-2's Windows host supplies them. The USB-C entry gate
and the Balanced baseline are kept for parity with managed and document its
evidence scope; they are to be revisited after attended RZ09-0581
validation. The guardian performs the reviewed 07/8C adapter-power query
itself, under the Service's delegated lease, as managed does (AGENTS.md
rule 6).

### Guardian process shell (slice 5c-1)

`fan_stop_process`, behind `service-fan-stop-guardian-host-v1` (the
owner's feature with the Windows host below), is managed
`OpenBlade.FanStop.Guardian`'s `Program` around the owner engine, built as
the `openblade-fan-stop-guardian` binary and installed, like managed's, as
`OpenBlade.FanStop.Guardian.exe`. Both package readers refuse the feature
and its marker by name in a Service or Agent image, and the library refuses
to build it beside either entry. The guardian has a package role of its own;
see [three-role packages](windows-native-package-epochs.md#three-role-packages).

- Roles: the **proxy** (`--proxy <pipe> <operation> <store>`) is the
  Service's direct child. It joins a private job that kills its members
  when its last handle closes, starts the owner in its own hidden console
  broken away from that job with exactly three inherited handles (the
  control pipe's read end and query handles to the job and to itself),
  writes the owner's identity frame to standard output and sends the
  Service's liveness (1, or 2 once the Service has exited) every 500 ms
  until the owner exits. The **owner** (`--owner ... --control --job
  --caller`) verifies that isolation, connects to the Service's pipe and
  checks its server against the reserved Service process, waits for both
  channels' first heartbeat, then runs the engine. It alone holds the
  exclusion, InpOut, the pin, the journal and the duty session, and it
  outlives the proxy and the Service.
- Before acquisition: the caller's stop and the reserved policy, the
  `Starting` status, LocalSystem in session zero, then
  `Global\OpenBlade.SO6120.SupervisedDirectDuty` taken without waiting. A
  second owner, managed or native, is refused there as "An SO6120 owner is
  already active." before its host exists. The exclusion goes with a
  confirmed release and stays held after an unresolved outcome.
- Held loop: the caller's Auto, the caller's loss or the Service's own exit
  ends Stop through the engine's one Auto; otherwise one admission step, a
  `Stopped` status whenever the confirmed power source changes, and a
  500 ms wait that a stop ends early. Losing a channel during the coast
  also ends in that one Auto. `ReturningToAutomatic` is published before
  Auto's first write.
- Caller channels: each lease lapses after 5 s, or 10 s before its first
  heartbeat; byte 1 renews, byte 2 asks for Auto, anything else, an end of
  stream or a malformed or foreign command is a loss, and the first reason
  wins. Statuses go out through a one-slot queue that keeps the newest,
  each write within 2 s; a failed write loses the Service channel. The
  terminal status is sent before the owner exits.
- Terminal result: `Completed` and `Refused` are recorded in
  `owner-result.json`, created new and written through, before they are
  published. A recording failure, an earlier owner's result included,
  publishes `RecoveryRequired` and parks; so does an unresolved engine
  outcome, with the exclusion, port, pin and journal held for the life of
  the process. A Service pipe that does not connect within 10 s or whose
  server is not the reserved Service is recorded as managed's startup
  refusal, before anything is acquired.

`FanStopGuardianShellNativeVectorsTests` records managed's statuses, Service
commands, lease steps, owner-result records and identity frame
(`fan-stop-guardian-shell-vectors.json`); the domain's status builders and
codecs and the host's leases and store replay them. The scenarios run the
real engine over its fakes and count Auto's EC selector handbacks. No test
creates a process, job, pipe or semaphore, or opens InpOut or a HID device.

Deviations from managed:

- The proxy writes the identity frame without a deadline of its own on
  standard output. The Service's client bounds its read of that frame and
  the pipe connection together at managed's 15 s
  (`WindowsFanStopGuardianClient.cs` 154); the 5 s there is
  `FanStopController.ConfirmationBudget`, which is not this bound.
- The installed image and its directory are checked over the rules that
  apply to them: an inherit-only rule, such as Program Files'
  `(A;OICIIOID;GA;;;CO)`, grants nothing on the object, and managed, which
  ignores generic rights, admits it too. An effective grant of a write,
  delete, ownership or permission right, generic ones included, to an
  untrusted principal is refused. The store keeps reading every rule, as
  the Service's startup read does: Setup creates it with a protected
  SYSTEM and Administrators DACL, which carries no template.
- The owner connects to the Service's pipe at the identification level,
  as the other native clients do, so the Service can read its token. It
  still checks the pipe server's process.
- A panic after the exclusion is taken publishes `RecoveryRequired` and
  parks with the exclusion and everything the engine holds; the engine
  keeps its pin and port through an unwind. Managed refuses an exception
  it can prove sent no EC command; a panic carries no such proof. The
  guardian builds with `panic = "unwind"`, the default for this crate.
- The exclusion is taken after `Starting`, where managed first selects the
  firmware contract, reading the host family and firmware metadata
  (`Program.cs` 206-211); here that read follows the exclusion, inside the
  engine. Neither opens InpOut or a HID device before the exclusion.
- A `Refused` whose recording fails reports the recording's failure and no
  progress reason; managed reports the original admission failure.
- The store path is admitted only already normalized, where managed
  normalizes it; the Service's image path is compared exactly, where
  managed ignores case; and session zero is read from the process token.
- A lost observation of the Service process counts as its exit: the hold
  ends in Auto, and the proxy stops its pump.

Kept from managed, or more conservative than it:

- An unresolved engine outcome keeps the exclusion held, including a
  journal found incomplete after a confirmed native release, where managed
  has already released it in `acquisition.Dispose()`.
- Any process that can create `Global\OpenBlade.SO6120.SupervisedDirectDuty`
  first, a standard user's included, makes every owner refuse Stop. Managed
  has the same exposure; it denies Stop and cannot start one.

### Guardian Windows host (slice 5c-2)

`fan_stop_host` in `tools/openblade-windows-host`, behind
`service-fan-stop-guardian-host-v1` (the owner's feature plus slice 5a's
`fan-stop-port`), is the guardian process's `Host` and `Clock`. The process
shell (slice 5c-1) builds one per run from the request's operation, the
clock it also gives the owner, and a `Shell` of closures: the stop request,
the delegated reservation and the original Service's liveness. The host
performs no I/O for any of them. The shell publishes `ReturningToAutomatic`
itself, through its own wrapper of the host.

- Admission readers, the process facts, the driver pin and the typed
  mailbox are slice 5a's, unchanged. `SharedPin` shares the pin with
  5a's `open_mailbox`, which keeps its own share and its process latch;
  `OwnerActive` and a failed device open keep managed's exception types and
  messages.
- The journal lives in the run root `<ProgramData>\OpenBlade\FanStopGuardian\<operation N>`.
  The store is pinned and verified as the Service verifies it at startup
  (`fan_stop_store`, shared with the Service). The run root is opened or
  created relative to the store without following a reparse point, and
  must be a plain directory that passes managed `VerifyProtectedPath`'s
  owner and DACL rules. The file is created new and unshared with
  write-through, rechecked, and every write is flushed before it returns.
  Reads while the writer is held go through its handle. A read reports
  not found exactly when the store, the run root or the file is absent;
  any refused check reports another error.
- The 07/8C query is the protocol crate's codec under managed
  `FanStopAdapterPowerReader`'s policy: only the eight reviewed models, each
  with its own gate; strict controller exclusivity before the open and again
  immediately before submission; transaction 1 and a 5 s deadline; a
  correlated, successful two-byte reply only, with no unclassified-response
  allowance; and a state outside Synapse's classified set reads Unknown.
  The query reaches the control-collection channel only as a report type
  nothing else can build.
- The production channel, `WindowsAdapterChannel`, runs that report over
  the shared control HID transport (`openblade_platform_windows::control_hid`,
  feature `control-hid-feature-report`), which the Service's firmware and
  matrix leases also use. Each exchange selects the contract's one control
  collection under the admission HID rule and opens it as managed's control
  opener does: read/write, or with zero access when Windows denies that
  open (`ERROR_ACCESS_DENIED` only), since feature reports need no data
  access. The Service's firmware lease opens the control collection the
  same way; its matrix leases stay read/write only, as managed's matrix
  writer does. Either handle must describe the contract's identity: the
  exchange requires it, rechecks exclusivity on the opened collection
  before the set and the identity before the get, and keeps managed's 30 ms
  settle and 3 s exchange timeout. As managed does, it checks its deadline
  immediately before the set and the get and issues neither once the
  deadline has passed. A report that does not drain within
  managed's 5 s cleanup window keeps its handle for the process lifetime.
- Every owner capture first requires the process token to be LocalSystem's
  primary token in session 0 (managed `RequireSystemSession`,
  `So6120ServiceDutyPlatform.cs` 204, 400-405), read afresh through
  `Host::system_session`.
- A failed `CoCreateGuid` yields the empty GUID. The owner refuses an
  empty controller session identifier before acquisition, and the journal
  refuses an empty request or transfer identifier before recording it.
- The safety sampler is the domain's `SafetySampler` on a worker thread,
  with each observation (volatile admission, then the temperature read)
  on a reader thread that owns the temperature source. A cycle outliving
  the maximum sample age ends Stop; its read is cancelled and awaited, never
  retried or overlapped, and the source is dropped only after its last
  read returns.

Deviations from managed:

- Creating a journal refuses a missing store; managed creates it. The
  Service and setup own the protected store, and the guardian creates
  nothing above its run root.
- The run root's owner and DACL are verified when the journal is created,
  before any hardware command; managed verifies them only when it records
  the owner result.
- Machine data is resolved from the ProgramData known folder, not passed
  by the shell.
- A driver pin that cannot be read is refused with its Windows error as an
  `InvalidOperationException`; managed raises the read's own exception.
- The RZ09-0581 and RZ09-0528 query gates are the guardian process's own;
  managed shares them with that process's other feature commands, which
  the guardian does not send.
- A sampler preparation that outlives its 10 s bound, or that a stop
  request ends, is left to finish on its reader thread, and no cycle
  starts. The stop request is polled every 50 ms; managed's token cancels
  the wait at once.

Deviations considered and kept at parity:

- Every query uses transaction 1, as managed's fresh `ValidationRunContext`
  per read does. A reply that an earlier exchange left in the firmware's
  mailbox after timing out, in this owner or an earlier one, carries the
  same transaction and would pass correlation; the Service avoids that with
  its process-wide transaction pool. Within one owner a failed exchange
  leaves the power path unresolved, and no later query is sent. Managed has
  the same exposure, so the guardian keeps parity until physical validation
  shows whether the firmware retains such a reply.

The owner seams changed with this slice: `start_safety` takes the run's
volatile-admission binding, which the owner and the sampler both observe
through `observe_volatile_admission`, `query_adapter_power` takes the
run's admitted contract, and `Host::system_session` is new.

The host takes its temperature source as an injected `TemperatureSource`.
The production source is the next section's.

The tests run the journal in a temporary directory, with a junction for
the reparse refusals, and the query, sampler, pin adapter and host signals
over scripted channels, collections, interface lists, sources, clocks and
pins. Managed `FanStopAdapterPowerNativeVectorsTests` records the 07/8C
query, states and level decoding that the protocol crate's tests compare.
No test opens InpOut, a HID device, PawnIO, NVML or the real guardian store.

### Guardian temperature source (slice 5d)

`fan_stop_host::temperature::Temperatures` is the production
`TemperatureSource`: managed `SafeWindowsFanTemperatureSource` as
`So6120ServiceDutyPlatform.CreateTemperatureSource` builds it. It reads
through the readers the Service's live readings use.

- CPU: the installed `OpenBlade.CpuTemperature.exe --worker` helper in its
  kill-on-close job, behind the read-only PawnIO admission before every
  launch, under managed's reader (`cpu_worker::Supervisor`,
  `InstalledLauncher`, `pawnio::admission`). `prepare` is `PrepareAsync`:
  the Ready exchange within 10 s, never a temperature. A sample is one
  exchange within 1 s, aged from its own request
  (`Supervisor::sample_fresh`, which the Service's reader also uses).
  Nothing is cached. The admission also takes the layout of PawnIO setups
  before 2.1.0, as managed's guardian does through the same helper (see
  [Installed CPU temperature](windows-rust-development-service.md#installed-cpu-temperature)).
  PawnIO is only this read: the fan duty goes through InpOut, whose own file
  pin is unchanged.
- GPU: NVML behind the workload and D-state reads (`gpu_sampler`), through
  `ReadAsync`, or `ReadForFanStopAsync` in the Custom end mode. The sampler
  takes managed `ReadCoreAsync`'s three flags as its reader:
  `ReadForFanStopAsync` reads an idle D0 GPU at once and never renews the
  NVML session, borrowing a lease another reader holds and ending a session
  it opened itself. A sample also reports managed's `GpuInactive` (the
  counters report no workload) and `GpuPoweredDown` (D3 and no reported
  workload; a D-state that changed under the read is Unknown, not D3).
- Each reader runs on a thread the source owns. The supervisor's runtime
  keeps observing its helper between samples, and the GPU thread ends a
  held NVML session at the end of its lease, as managed's timer does. A
  read asks both readers at once and returns when both have replied. A
  source whose readers could not start keeps the cause, and its
  preparation and every read fail with it.
- Both readers watch the cycle's own cancellation flag, which the sampler
  shares with its source. It stops the GPU sample after the step it is in.
  A started CPU sample keeps its own 1 s bound. A cancelled read is no
  reading.
- Dropping the source ends both threads after the read they are in: the
  NVML session ends, and the helper's job closes, which ends a helper that
  still runs. The CPU thread first waits for a launch still in flight. The
  owner's thread never reads a sensor or waits for one, so no reading
  delays the return to Automatic.
- No value is judged in the source. An incomplete, implausible or stale
  reading is the domain thermal policy's to refuse, and a cycle past its
  bound is the sampler worker's.

One implementation, two hosts. The Service is hosted by its binary and the
guardian by the library, and the two never build together. The shared
readers (`driver_trust`, `pawnio`, `nvml_library`, `gpu_sampler`) are
private modules declared at both crate roots from the same files; the
helper transport (`cpu_worker`) is the library's. A build therefore
compiles each reader once, into the crate that hosts its process. The
Service's own modules keep only its scheduling: the wait of an observation
for its sample and what it publishes (`installed::gpu_temperature`,
`installed::cpu_temperature`). `service-fan-stop-guardian-host-v1` gains
`driver-api-trust` and D3DKMT for the readers. It still does not imply
`installed-service-candidate`.

Test isolation follows from that layout: each crate's test build compiles
its own copy of the readers, so `cfg(test)` decides what exists in it. A
library module linked by a binary's tests would not see that binary's
`cfg(test)`. No test build of either crate compiles:

- the NVML loader's Windows side, its process-wide gate and its `load`,
  which returns no library there;
- WinVerifyTrust and the trust cache (`driver_trust::windows`);
- the PawnIO machine: its SCM, registry, driver-file and device-node reads;
- the Windows GPU probes and the NVML calls behind them;
- the production sources that compose these: `Temperatures::installed`
  and the Service's installed CPU reader and GPU sampler.

So a test cannot reach those suppliers however it names them. In the
library's test build the installed helper's directory also does not
resolve, so a launcher a test builds for it, by its constructor or field
by field, launches nothing.

Two names stay guarded by text alone, because a test target that links
the library is not the library's own test build: `InstalledLauncher::new`
from the Service binary's tests and the integration tests, and
`Temperatures::installed` from any target built with the guardian host
feature. `fan_stop_host::temperature`'s tests scan every source file of
the host crate and pin the exact files that may name each way in and how
often, that each exclusion above is in place, and that the readers are
private modules of the two crate roots only. `Temperatures::installed` has
one caller, the process shell's production composition (below), which no
test build compiles; the test build's twin of it refuses.

Deviations from managed:

- The CPU and GPU reads of one cycle run side by side; managed reads the
  workload, the CPU and then the GPU in turn. No value differs.
- The cancellation of a cycle does not interrupt a started CPU sample,
  which ends within its own 1 s bound and keeps a healthy helper; managed's
  token cancels it and retires the helper. A cycle is cancelled only once
  it has timed out or the sampler stops, so nothing uses that sample.
- A refusal of the NVML gate is not recorded: the guardian has no
  diagnostics sink yet, where the Service records it in its history. The
  GPU temperature is then absent, as for a missing library. Recording it
  is left to slice 6.
- The native gates stay stricter than managed's, as for the Service: the
  NVML library is admitted by its own gate, PawnIO is also checked before
  each launch, and a session whose lease ends within 250 ms ends before a
  sample starts.

Managed `ServiceControlRuntimeTests.NativeGpuTemperatureVectors` records
the sampler rows for all three readers, with both flags, and the native
replay compares them step by step. The source's tests run the real
supervisor, sampler, reader threads and sampler worker over in-memory
helpers and a fake NVML.

### Guardian integration (slice 5e)

The owner role runs the engine over the real Windows host: the process
shell's three signals become the host's `Shell`, `WindowsAdapterChannel`
runs the 07/8C query and `Temperatures::installed` is its temperature
source. `fan_stop_process::host` builds the host from the request the
engine runs and returns the one `MonotonicClock` both use, so the host's
run root and the engine's operation and clock come from one place. The
caller's stop is the sampler's stop request, so a stop ends the sampler's
preparation too. Nothing else changes: the order, the one Auto and every
terminal rule are the engine's.

- `Host::run` names the run whose root holds the journal. `stop` refuses a
  host for any other run, before it looks for a journal or acquires
  anything.
- The shell runs only over the fixed guardian store,
  `<ProgramData>\OpenBlade\FanStopGuardian`, where the host keeps the run's
  journal. A `<store>` argument naming another directory, even a
  protected one, is refused as an invalid argument (exit 2), before
  anything is read or recorded. Managed admits any protected directory
  named `FanStopGuardian`; the guardian is deliberately stricter, and
  slice 6 passes the fixed store.
- The store is checked by one rule, `fan_stop_store`'s, which the Service
  also uses: every ACE counts, inherit-only ones included. The image and
  its directory keep slice 5c-1's effective-rule check, and the
  reservation file (`pending.json`) keeps managed's owner and DACL rule.
- An earlier journal in the run root is published as the engine decides
  it, and none of them acquires anything:
  - a complete one as `Refused`, recorded while no earlier
    `owner-result.json` exists;
  - a pending, truncated or unreadable one as `RecoveryRequired`, parked
    with the exclusion held and nothing recorded;
  - a store that cannot be verified as `Refused` with its cause, recorded;
  - a run root that cannot be verified as `RecoveryRequired`, parked with
    the exclusion released: recording the refusal creates and checks the
    same root and fails, as managed's does (`FanStopGuardianTransport.cs`
    148-150, `Program.cs` 332-359).
- The binary requires `service-fan-stop-guardian-host-v1`. That feature
  still does not imply `installed-service-candidate` and cannot build with
  a Service or Agent feature. The image carries the
  same `.obid` build identity section as those two, with role `guardian`
  and the capability `service-fan-stop-guardian-host-v1`. Both package
  readers know the guardian role and take no other features or capability
  for it. The Service and Agent roles refuse the guardian features by name.
  Production still refuses a package with a guardian. It also refuses this
  image for its imports: the GPU sampler uses `pdh.dll` and `dxgi.dll`,
  which neither reader's list of reviewed system DLLs has. See
  [three-role packages](windows-native-package-epochs.md#three-role-packages).

The composition tests run the owner role over the host's own constructor
with fakes below its seams: a channel and a temperature source that touch
no device. They check the shared clock and operation, the refusal of a
host for another run, a caller's stop ending the sampler's preparation,
and a lost caller ending in exactly one Auto.

The Service's backend is the next section. Its launcher and bounded read
of the identity frame are the Windows client's (slice 6b); a diagnostics
sink for the NVML gate's refusals is still to do.

## The Service's owned Fan Stop (slice 6c)

`service-fan-stop-guardian-client-v1` (which implies `service-fan-stop-v1`
and neither guardian feature) ports managed's Service side of an owned Stop:
`IFanStopGuardianClient`, `GuardianFanStopBackend`, the guardian paths of
`FanStopController`, and `ServiceControlRuntime.FanStop.cs`. Both package
readers refuse its feature and its capability marker by name.

| Module | Managed source | What it owns |
| --- | --- | --- |
| `fan_stop_client` (library) | `FanStopGuardianClient.cs` | The client trait, `Admission`, `Submission`, the pump's `Continuation`, the `Unavailable` client and a scripted client for tests. |
| `fan_stop_backend` | `GuardianFanStopBackend.cs` | Operation identity, the hardware lease, monotonic evidence, the permanent fence, one Auto per operation. |
| `fan_stop_controller` | `FanStopController.cs` 392-417, 446-657 | The status, a manual Stop or Auto, the owned handback and its reconciliation. |
| `fan_stop_service` | `ServiceControlRuntime.FanStop.cs` | The request, the maintenance pass, the lifecycle releases, the power boundary and what the pump reads. |
| `fan_stop_firmware` | `FanStopFirmwareAvailability.cs` | Whether a reviewed contract exists for the host and its EC firmware. |
| `fan_stop_entry`, `performance::fan_stop_entry` | `ServiceControlRuntime.FanStop.cs` 176-198 (`ReadFanStopServiceAdmissionAsync`), `ServiceControlRuntime.cs` 17701-17868 (`ResolveCurrentPowerSourceAsync`) | The entry admission's reading: its permit, and the read-only 0D/82 and 07/8C job the mutation Reader runs. |
| `fan_stop_startup` | `WindowsVerifiedBladeDeviceProvider.cs` 3195-3250 | The startup fence, the delegation flag and a fence raised later, shared by every writer. |

The production composition (`status_source.rs`) builds the controller over
the Windows client (`fan_stop_client::windows::installed`, slice 6b). Its
firmware availability reads the host identity and boot SMBIOS through the
guardian's admission readers (`WindowsAdmissionReaders`), opening no device.
The Service inspects the guardian store once at start
(`fan_stop_startup::load_windows` over the shared `ReservationStore`); the
status, every writer and the client share that disposition, as managed's
client reads it once at construction. When the epoch has no guardian, or the
client's installation checks fail, it reports the guardian unavailable and
starts nothing ([The guardian image](#the-guardian-image)).

Entry reading. A Stop request reads the device afresh under the operation
gate, as managed's `ReadFanStopServiceAdmissionAsync` does before
delegation: the thermal pair (`ReadPerformanceFanStateAsync`) and then the
supply (`ResolveCurrentPowerSourceAsync`). It runs one read-only job through
`ReadSource::mutate`, under the request capture's fresh exact-device
admission before each exchange, serialized with every other HID job, and
bounded by the request's deadline, both the wait for the lane and the job.
The request runs the job only on Windows AC: Windows battery or unknown
power refuses the Stop whatever the device reads. The job reads the 0D/82
pair without the Custom level getters (0D/87), as the fan recipes read
their confirmations, within the 3 s every observation's pair read has; only
a Balanced pair is followed by one shared typed 07/8C query
(`Attempt::read_power`). The entry takes the device and the Balanced preset
from that pair (`fan_stop_service::entry_admission`), so a preset another
connection's write changed while the request waited for the gate refuses
the Stop. The 07/8C reply decodes to managed's `PowerSource`: a full
adapter is `PluggedIn`, a limited one `UsbC`, and one that classifies
nothing, or reads battery against Windows AC, `ExternalUnknown`. Windows
battery by the end of the job makes the supply `Battery`. Only `UsbC`
admits the Stop. The job sends no setter and records no class, and a
Windows change while the query is in flight leaves no class. A failed,
timed-out or malformed 07/8C read classifies nothing, and the Stop is
refused with managed's admission reply. A job that brings back no pair (a
failed or late pair read, a job that fails to retire, one past the
deadline, or one whose admission was lost) refuses it as unobserved,
managed's reply when its read throws (`FanStopController.cs` 535-537).
Neither is retried or fenced. Fatal admission evidence the job finds ends
the request. The reading is not issued while recovery is required or the
hardware is delegated.

Hardware delegation. `ReadSource::delegate_fan_stop` sets the delegation
flag first and then waits for the serialization every read and job holds,
joins a mutation a cancelled caller left running, and stops the reader.
While the flag is set every writer pauses with managed
`GuardianHardwareBlockedMessage` (`laptop_control_pause`), observation
returns without a read, the lighting stream writes no frame, and `mutate`
and `mutate_cleanup_in` refuse every permit, the owned fan handback
included. The reader is rebuilt only by the first observation after the
lease drops. A job that cannot be joined, a settlement left unresolved or a
reader that does not confirm its stop refuses the delegation in doubt:
nothing is replayed, nothing is dispatched, and Fan Stop requires recovery
for the rest of the process. The backend drops the lease only on the
owner's released receipt.

What the writers' pause does not reach is refused by name. A lighting
request is refused before the read-only resolution of a latched doubt, the
keyboard maintenance step returns before it reads or neutralizes anything,
and the display-brightness release at a boundary replies managed's
guardian-blocked message and stays owed. Both boundaries return the owned
Stop to Auto before they release the keyboard and the brightness usage, so
a release still refused is one the owner did not finish in time.

The fence is one state on the handle the startup read already shared:
Clear, delegated, or recovery required. Recovery is required when the
startup disposition was not Clear, and from any fence raised later (an
unresolved dispatch or Auto, evidence that regressed, an unowned operation,
an expired Stop confirmation, an unresolved transaction at a Stop request,
which includes a latched lighting doubt, as managed's pending write
confirmation does).
Nothing in the process clears it.

Returning to Auto. A Stop or Auto request waits for the owner under
managed's bounds (45 s for the Stop confirmation, 60 s for a handback), so
`setFanStopMode` is not cancelled at the request deadline. Each of these
ends in one latched Auto request, never repeated:

- a Performance or Fans write, and a profile transition
  (`release_fan_stop_for_write`), within what the write's deadline leaves;
- Service stop (`Ports::retire`), before the bounded drain and under its own
  60 s, after which the client is closed and its run waited for so the
  handback is archived. The Stop wait hint is extended while the hardware
  is delegated (`scm_host::stop_wait_hint`);
- a low-power boundary (`prepare_for_low_power`), in what the notice window
  holds beyond the keyboard's share after the keyboard lighting Off, which
  runs first with `service-lighting-restore-v1`; a handback left no time
  still latches the owner's Auto;
- the maintenance pass, when the capture of the pair that started the Stop
  no longer admits it, or the Service is stopping, or the low-power gate is
  set;
- a dropped Stop request, as managed's cancelled one.

A power boundary to battery, or to a supply only the owner may classify,
keeps the Stop: the lifecycle trigger's debt stays paused by the delegation
and runs once the owner releases. For a known supply the next maintenance
pass publishes managed's deferral message as the status message of one
publication. A known stronger supply releases first.

Deviations from managed:

- The pump's admission is published by the maintenance pass every 500 ms
  and refused when older than 3 s; managed reads volatile fields at each
  beat. The Service's stop and the low-power gate are read on the pump's
  thread.
- The entry's adapter query reads once, as every native class decision
  does, where managed takes up to five samples and needs two agreeing known
  ones: one failed query refuses the Stop, and one USB-C reading admits it.
  The owner classifies the adapter itself before it acquires anything.
- The device is read only on Windows AC, once the request's status
  verified it and every condition that needs no reading holds, and the
  adapter only after a Balanced pair; managed reads first and refuses those
  with the same reply.
- The status must carry a confirmed preset, or the reader must keep a
  fresh `canStop` supply class (below), for the entry to read the device:
  both are left only by a read of the exact verified device, and the class
  only by one of a Balanced pair. Managed's `exact` is `DeviceVerified` with
  the Fan Stop evidence (`ServiceControlRuntime.FanStop.cs` 181), and it
  reads the pair under the gate whatever preset the status holds (182-186).
  A device whose status had no preset, such as Balanced with manual fans,
  and that is Balanced Automatic by the time the gate is taken is refused
  here unread where managed admits the Stop. This fails closed: the next
  status that confirms Balanced admits it.
- `canStop` projects the preset from the status and the supply from a
  fresh adapter reading on the read lane. Managed's maintenance
  (`MaintainFanStopAsync`, `ServiceControlRuntime.FanStop.cs` 258-310)
  reads both through the same admission (`FanStopController.RefreshAsync`,
  104-118; the refresh at 300-306). Natively the installed read source adds
  the already-admitted 07/8C exchange (`Attempt::exchange_power`, which the
  write steps reach through `read_power`) to its own observation job, after
  the thermal read, as `Queries` carries the fan
  speed and MCU version reads (`performance::fan_stop_supply`,
  `mailbox_read::fan_stop_supply`). The reader is never stopped for it and
  no mutation-lane job is added. It classifies as the entry reading does
  (`fan_stop_entry::classify`), and only builds with
  `service-fan-stop-guardian-client-v1` send it. The Stop request still
  reads the adapter afresh under the gate; the projected class never admits
  a Stop. What differs from managed:
  - Scope. Two observations carry the query: one that serves an
    `observeState` (`StatusRequest::scope_observe_state`), whether or not
    it asks for live readings, since its status carries the projection the
    tray reads; and the Fan Stop maintenance pass's own read for it
    (`fan_stop_supply::scope_fan_stop_supply`), which asks for no live
    reading. The convergence loop's periodic read carries none.
  - Cadence. Managed's maintenance runs every second from
    `ServiceFanCurveLoop`, once at startup (`ServiceStartupCoordinator.cs`
    91) and on each guardian snapshot notification
    (`ServiceControlRuntime.FanStop.cs` 127). Each pass classifies the
    adapter with at least two agreeing samples of up to five
    (`ServiceControlRuntime.cs` 571-572, 17750 and 17799), so at least 120
    queries a minute. Here an `observeState`'s query is sent at most once
    per 5 s (`INTERVAL`, the thermal read's retention), counted from when
    the previous sent query settled: at most 12 a minute. A class older
    than 15 s (`MAXIMUM_AGE`, the interval plus the tray's slowest 10 s
    cadence) projects no Stop.
  - Maintenance read. The Fan Stop maintenance pass (every 500 ms, under
    the operation gate it takes with `try_lock`) makes one read for the
    query only for the console owner's automatic Stop: armed, its write
    capture authorizing it now and its saved settings enabling it. A Stop
    must be possible, the reader neither delegated nor fenced, and Windows
    on AC. The read is owed `REFRESH_LEAD` (1 s, two passes) before the
    status's retained thermal read expires, and the source must agree that
    early (`Supply::refresh_due`): no back-off, and 4 s
    (`INTERVAL - REFRESH_LEAD`) since the last sent query and since the
    last job that settled the query or the last maintenance read that
    started or could not start, whatever either brought back. So it lands
    before the retained status expires, and a subscriber sees no expiry
    between reads; it runs about once per interval, and a pair out of
    scope, for which the query sends nothing, a read that brought nothing
    back, an owner whose capture refuses the read or a fenced reader is not
    tried again at the next pass (`Supply::bound_refresh`), so that capture
    is taken once per bound. Only a busy read lane leaves the read owed. A
    client's own read renews the retention and defers it.
    The read is one `observe` on the read lane, as the convergence loop's
    read is made, bounded by 5 s (`REFRESH_BUDGET`). It takes the reader's
    serialization with `try_lock`: a busy reader skips it until the next
    pass, and the holder's read renews the retention. An `observeState`
    that finds this read holding the lane waits for it and then reads, as
    it does for every job (`ReadSource::enter_observation`). It never stops
    the reader.
  - Maintenance read side effects. The read is a full observation of the
    exact device, published as the convergence loop's is, and kept that
    way: its publication is what keeps the retained status from expiring,
    and its pair is the query's scope. So, as any observation does, it
    renews the read that verifies the device for the keyboard Driver-mode
    step (`ReadSource::driver_mode_verified`), feeds thermal drift
    tracking, and carries a due 00/84 Driver-mode query and a 00/87 MCU
    version query while that record lacks it, each at its own cadence and
    budget. It carries no live reading.
  - Retention. The kept class, not the status's own 5 s retention of the
    thermal read (`RETENTION_WINDOW`, `mailbox_read.rs`), bounds `canStop`:
    a status that still carries a preset must be Balanced, and one whose
    read expired no longer hides a fresh class. The class is the scope
    evidence. It is kept only from a Balanced pair of the exact device on
    Windows AC, at most `MAXIMUM_AGE` old and at the same Windows power
    generation, and it is dropped by any job that read a pair out of scope,
    an observation, a write or the Stop entry reading, whether or not it
    carried the query (`Supply::observed`), so a fresh
    status with no preset (Balanced with manual fans, a fixed maximum, an
    observed HyperBoost) shows no Stop over such a pair; before every write
    that may change the pair (`ReadSource::mutating`: every mutation job
    but keyboard Driver mode, keyboard lighting, whose keepalive runs every
    5 s, and the Fan Stop entry reading, which sends no setter); and at a
    delegation to the guardian, once it holds the read lane, so an
    observation in flight cannot keep a class after it. The Stop request
    takes the same evidence, so the Stop a `canStop` past the retention
    offers is read and judged rather than refused unread. The class is
    bound to the Windows power generation and its age, not to the reader's
    admission: a lock, a short resume or a lease revoke leaves it, and only
    the read decision and this projection use it; the Stop entry reads
    afresh under fresh admission.
  - Open deviation. Managed's 1 s loop keeps its status verified, so its
    tray offers Stop whatever its refresh setting. Here, with automatic
    Stop off, nothing refreshes the class for a client. The status itself
    stays verified and unblocked between readings, but `canStop` ages out
    with the class 15 s after its query. With the tray's refresh at 10 s or
    Off, it offers Stop only after its own observation. Closing this needs a
    `canStop` supply read for a subscriber, outside this slice.
  - Skip conditions. Managed skips the maintenance while automatic Fan Stop
    is off, nothing is owned, and the backend or the Fan Stop evidence is
    missing (260-266). Here the query is sent only where a Stop could be
    admitted: Fan Stop evidence, an available backend, nothing owned or
    blocking ordinary writes, the Service not ending, a reader that is
    neither delegated nor fenced, Windows AC, and a Balanced pair. Elsewhere
    `canStop` is false, as the entry admission would refuse.
  - Sampling. Managed's adapter reading takes up to five samples and needs
    two that agree. Here one reading keeps the class, as the entry reading
    takes one. A query that is not read clears it, so one failed reading
    makes `canStop` false until a later query reads the adapter.
  - Failure. As the other observation queries, a query whose SET went out,
    or may have, and whose reply was not read seals its Reader, is not
    retried, clears the kept class, and pauses the next query for the
    shared back-off (15 s, doubling to 300 s), since its transaction ID
    stays quarantined. That covers a timeout, a malformed or late reply, an
    admission lost after the SET, a job that brought back no reading after
    it, and an observation dropped after it, which is accounted when the
    next query is asked for. A query counts as sent only immediately before
    its SET, after its last checkpoint and budget check. A reply that was
    read never backs off: a correlated rejection classifies as unknown
    external power, and a Windows change by the reply keeps no class. A
    query that was never sent changes nothing.
  - Windows power. The query is sent only when Windows reports AC on the
    worker just before it, and its class is kept only when Windows still
    reports AC after the reply and at the power generation sampled before
    the job. A later Windows power-kind change retires it.
- The owned admission keeps the profile, the power scope and the
  transaction as admitted at entry: the native status drops its confirmed
  state when observation stops.
- `canStop` is published for the pair a status is projected for, once a
  request has bound that pair's projection. Managed decides it for the
  caller; here a status for another pair, which no projection decided it
  for (another user, or the owner outside the console session, whose Stop
  the entry admission refuses), shows it false.
- While a status refresh is late, clients keep the offer the last completed
  observation gave, decided from everything else a Stop needs now
  ([a late status refresh](windows-rust-development-service.md#a-late-status-refresh)).
  The request itself is refused until a refresh completes.
- Managed's idle maintenance fences when an admission reports an unresolved
  transaction. Here only a Stop request and an owned reconciliation do; an
  idle pass withholds `canStop`.
- An explicit Auto waits at most 60 s, where managed waits on its listener.
- `observeState` while the hardware is delegated replies that no fresh
  observation is available; managed returns its cached status.
- The status keeps Windows' power classification while delegated; managed
  publishes the owner's adapter reading (`ObserveGuardianPowerSource`).
- Managed retires ordinary manual-fan ownership at a confirmed Stop
  (`AdvanceFanAuthorityEpoch`). Native does not: on RZ09-0581 manual fans
  leave no preset in the pair, so the entry admission, which needs a
  Balanced one, refuses a Stop while the Service's manual fans are in
  effect. An ownership record left over fans that something else returned to
  Automatic is kept; Stop's handback then finds nothing to change.
- An Auto asked for while a Stop is still taking its hardware lease is held
  and forwarded once the client has the operation; managed serializes the
  two under its operation gate.
- A system shutdown allows the Service about 5 s. A Stop still held then is
  handed back by the owner on its own, and the next start finds its
  reservation unresolved.
- At a suspend, managed tries the keyboard release first and, if the guardian
  blocked it, retries it once after the owner's release
  (`ServiceControlRuntime.cs`, after `ReleaseFanStopForLifecycleAsync`).
  Native returns the Stop to Auto first, in what the window holds beyond the
  keyboard's 0.9 s share, and does not retry: an owner that has not released
  by then leaves the keyboard release refused for that suspend
  (`low_power_cleanup.rs`). At a Service stop native also returns the Stop to
  Auto first, under its 60 s budget.

Left for later: the guardian's NVML refusal diagnostics. Automatic Stop
entry is [Automatic Stop](#automatic-stop-slice-7e).

### Fan Stop temperatures in the Service (slice 7d)

Managed's automatic monitor samples temperatures through
`ReadForFanStopAsync` (`ServiceControlRuntime.FanStopAutomation.cs`
215-222, `FanCurveControl.cs` 383-384): the CPU temperature and the GPU's,
read idle at once in D0 and never renewing the NVML session, with the
`GpuInactive` and `GpuPoweredDown` flags its cool predicate uses, under a
deadline of `MaximumSampleAge` (2 s) linked to the pass. It reads from the
same `SafeWindowsFanTemperatureSource` the live readings use.

`ReadSource::fan_stop_temperatures(started)` is that sample on the
installed read source. It asks the read source's existing workers, the
live readings' (`installed::cpu_temperature`, `installed::gpu_temperature`),
so the Fan Stop sample shares the CPU helper, the GPU gate, the NVML
session, the D0 dwell and the last D0 reading with live readings, as
managed's one source does. The GPU request names the reader
(`gpu_sampler::Reader::FAN_STOP`, managed's `sampleIdleGpu: true,
renewActiveGpuSession: false`) and returns the whole reading; live readings
keep `Reader::LIVE_READINGS` and publish its temperature alone, so their
behaviour is unchanged. Both requests end at `started` plus
`FAN_STOP_SAMPLE_AGE`, the domain's `thermal::MAXIMUM_SAMPLE_AGE`, and the
sample is waited for until then rather than for an observation's 250 ms.
A reading exists only when both samples answered and the future completes
before that bound: a pass that resumes later gets none, however early the
samples answered, as managed's sample counts as cancelled once its linked
token has fired; the bound is defined once, in `FAN_STOP_SAMPLE_AGE`. It
sends no HID report and never stops the reader. It yields managed's
`FanTemperatureReadings` (`sampler::Reading`) unjudged: the domain's
`thermal::is_valid_sample` is the caller's. No Service process instantiates
the guardian's `Temperatures`, which would start a second CPU helper.

It builds with `service-live-readings-v1` and
`service-fan-stop-guardian-client-v1` together, features the automatic
monitor (`service-fan-stop-automatic-v1`) implies; the monitor is its only
caller ([Automatic Stop](#automatic-stop-slice-7e)).

Deviations from managed:

- A worker with a sample running and another waiting refuses the Fan Stop
  sample, where managed's source queues on its semaphore. A refused sample
  is an invalid one, which restarts the cool interval; managed accepts that
  contended telemetry may delay entry
  (`ServiceControlRuntime.FanStopAutomation.cs` 230-233). With the monitor
  at 1 Hz and the tray's live readings at its 2 s default, one waiting
  place per worker is enough. A refusal queues nothing on either worker.
  The GPU worker's standard channel cannot reserve a place, but the CPU
  reader's tokio channel can, so the CPU reader's waiting place is reserved
  first, the GPU is asked next and the CPU request fills the reserved place
  last, which cannot fail. A GPU refusal drops the reservation, a CPU
  refusal asks the GPU nothing, and no abandoned request holds either
  worker's one waiting place, even briefly. Asking the CPU first without a
  reservation would leave its request waiting on a GPU refusal until the
  running CPU sample ended.
- The CPU and GPU samples run side by side; managed reads the workload,
  then the CPU, then the GPU. No value differs. A sample dropped mid-flight,
  as a dropped monitor pass, leaves both workers usable: its GPU sample
  stops before its NVML read, a started CPU exchange ends unpublished and a
  CPU request not yet started is skipped.
- At the 2 s bound a started CPU exchange keeps its own 1 s budget and a
  started NVML read finishes, keeping its D0 reading for the next idle
  live-readings samples, as both workers already do for an observation
  that stops waiting. The Fan Stop sample gets neither value. Managed's
  token cancels both and keeps no GPU reading.

### Service guardian client (slice 6b)

`fan_stop_client::windows` is the Service's side of the guardian: managed
`WindowsFanStopGuardianClient` behind the `GuardianClient` trait. A start
reserves the run in the guardian store, creates the run's pipe, launches
the proxy and reads the owner's identity from the proxy's standard output.
The run thread then authenticates the owner, retains its process object
and publishes each status the owner sends under the client's own revision.
A pump sends one command per beat: Heartbeat while the Service admits
continuing Stop, otherwise one Automatic, after which it writes nothing.
On a terminal status the client waits for the retained owner to exit,
reads the owner's durable result and archives the reservation only when
that result equals the live status, the exit code is 0 and the status is
released. Any other end publishes `RecoveryRequired`, unresolved, with
managed's failure text. The client never terminates the proxy or the
owner, and it never retries a launch.

- The connection and the identity read share one 15 s budget, as
  managed's startup token does.
- The pipe is named for the operation, `OpenBlade.FanStop.{pid}.{N}`,
  created as the only instance, and grants SYSTEM alone. Managed's
  `CurrentUserOnly` grants the token's owner, which for LocalSystem is
  Administrators.
- The client starts outside its lock. A claim refuses a second start and
  keeps an Auto request or a close made during the start for the new
  run's pump.
- A heartbeat that finds the owner's end gone leaves the pipe to the
  reader, so a terminal status the owner wrote first is still archived.
  Managed closes the pipe on any failed write. A timeout still closes it.
- A panic in the run fails it as `Guardian channel failed (Panic).`.
- LocalSystem and the protected installed image are checked by
  `guardian_installation`, which the guardian also uses. The client keeps
  its exception names in its own `failure` module.

#### The guardian image

The client starts only the guardian that the Service's own package epoch
holds. `Origin::guardian_image` gives it that image as one value,
`GuardianImage`: the path in the epoch's app folder, the SHA-256 the package
records, and the custody's open handle. Managed instead names
`OpenBlade.FanStop.Guardian.exe` beside the Service.

- An epoch whose package has no guardian gives none. Fan Stop then reports
  `GuardianUnavailable` with the message "Fan Stop is unavailable: the
  installed version does not include its safety guardian.", where managed
  reports no message. Nothing is checked, written, reserved or started, and no
  other file is looked for, the Program Files copy included.
- The custody opens the image for reading and shares reading only. Windows
  then refuses every open for writing or deleting, so the file cannot be
  changed, deleted, renamed or replaced, and it refuses to move a folder above
  it. The loader opens an image for execution and shares reading and deleting,
  which that handle allows, and so do the checks of the client and of the
  guardian. The client shares the custody's handle until its last run has
  ended.
- Share modes do not cover byte-range locks, and a user who may read the image
  could lock it exclusively. The check reads past such a lock
  ([Reading past a user's lock](windows-native-origin-status.md#reading-past-a-users-lock)),
  so it neither refuses a start nor fails the owner's check.
- Before a start reserves anything, the client pins the path from the drive
  down, applies managed's protection rule to the file and its folder, and
  requires the path to name the held file and its bytes to have the recorded
  digest. Any difference is `NotSubmitted`. The pin lasts until the proxy
  exists, so nothing can change between the check and `CreateProcessW`.
  Managed checks path and protection once, when the Service starts.
- The owner that connects must run from that path. The image is pinned and
  checked again first, so the path still names the held file. The guardian of
  another epoch, or the managed app's, is another image even with equal bytes:
  the run ends as `RecoveryRequired`, its reservation stays, and the client
  only releases its handle.
- A reservation that a failed start leaves stays until it is resolved, and
  nothing in the product resolves it yet; this must be solved before Fan Stop
  is admitted.
- A guardian that an earlier epoch or the managed app left running keeps its
  reservation in the shared store. The Service then starts unresolved, or a
  reservation made later is refused, and no second owner starts. The owner's
  exclusion refuses one as well.
- The guardian checks its own image and `OpenBlade.Service.exe` beside it, as
  before; an epoch's app folder has both. Its proxy now holds its image until
  the owner exists. Managed's proxy does not.

Both package readers still refuse a package with a guardian and a Service with
this client, so every production epoch today gives none.

The module's documentation lists every deviation from managed, and the
cases it keeps as managed has them. The tests drive the client through its
seams with an in-memory store, a scripted pipe, proxy and owner, and a
thread seam. The image tests use real files in a private temporary folder. No
test opens a pipe, starts a process or opens the store.

Attended validation on the installed Service covers what the seams stand
in for:

1. The run's pipe is created as the first instance with the SYSTEM-only
   DACL. The LocalSystem owner connects at the identification level; a
   process of another account, an administrator's included, cannot. A
   second pipe of the same name refuses the run.
2. The proxy starts from the held image while the Service keeps it open,
   without a window, in the epoch's app folder, with no
   standard input or error and its standard output on the `.Output` pipe.
   The Service keeps no write end, so the proxy's exit ends that stream.
3. The identity arrives on that pipe within the shared 15 s budget. A
   silent proxy fails the run as `OperationCanceledException`, without a
   hang.
4. `GetNamedPipeClientProcessId` reports the owner's process, the one the
   identity names.
5. The owner's process object opens and reports session 0, the installed
   image path and a creation time equal to the identity's start. A process
   that has gone fails as `ArgumentException`.
6. The retained object reports the owner's exit and its code 0 after its
   terminal status.
7. A heartbeat to an owner that has exited fails as a broken pipe, and the
   Service still reads the owner's queued terminal status, then the end of
   the stream, and archives the run.
8. Closing the pipe ends a pending read and a pending write, and the owner
   reads the end as a request for Auto.
9. The client admits only the LocalSystem Service in a 64-bit process, the
   installed image and its directory pass the image rule, and the
   reservation, its archive and its not-started archive work in
   `<ProgramData>\OpenBlade\FanStopGuardian`.

## Automatic Stop eligibility (slice 7b)

`fan_stop_mutation::Automation` ports managed's automatic Fan Stop state
(`ServiceControlRuntime.FanStopAutomation.cs`): the domain `Eligibility`
(`fan_stop::eligibility`), the pair that owns it, and with the guardian
client the power baseline and the last guardian operation whose release it
observed. It is built wherever `service-fan-stop-v1` is, and every pause
site goes through `Runtime::fan_stop_boundary`, so it has one owner.
Without a guardian nothing enters automatic Stop, and a pause changes only
the published `automationState` and `automationPauseReason`, as managed's
does. The monitor that enters automatic Stop is
[Automatic Stop](#automatic-stop-slice-7e).

Ingress. A Fan Stop request's session check, the activation of its pair,
an Automatic request's `ManualAuto` pause and the eligibility an enable or
a resume arms against are taken before the operation gate, as managed's
ingress takes them. The arm is a compare-and-exchange against that value,
so a boundary raised while the request waited makes it fail: an enable is
stored and replies Stored with managed's "remains paused" message, and a
resume replies Blocked "A control boundary changed while Automatic Stop
was resuming; resume again from the active session." With the guardian
client the ingress first feeds the supply classes write steps queued to the
power boundary, which managed raises where the step classifies its supply,
so an arm captured after a write step's reading is not paused by it later.
Once a Fan Stop request holds the gate it observes the guardian operation's
release (`Runtime::observe_fan_stop_completion`) before anything arms:
managed's maintenance pass waits for the gate while a Stop is owned, so a
Resume queued behind the Automatic request that hands that Stop back finds
its `CallerRequest` completion already observed and replies the
resume-again refusal. Every served request of any kind from an interactive
caller holding the control session as a pair other than the owner, a status
read, subscription, observation or export as much as a mutation, pauses an
armed Stop with `SessionChanged` before it is dispatched
(`readiness::admit_user` through `StatusSource::admit_user` to
`Runtime::admit_fan_stop_pair`; managed `BeginUserAdmission`,
`ControlRequestHandler.cs` 160-168). A shutdown request is not admitted,
as managed's is not.

Resume. With the guardian controller `resumeAutomaticFanStop` checks, as
managed does, an admitted configuration, automatic Stop enabled, no Fan Stop
recovery and an available backend, and refuses with managed's message
otherwise. It needs the backend, not the device's Fan Stop evidence. It then
arms against the eligibility its ingress took and replies Stored "Automatic
Stop is waiting for a new cool interval." Without a guardian it is refused.

Settings. A save that changes the thermal policy (end mode, either limit,
the time above it or either immediate cutoff) while an owned Stop blocks
thermal writes first hands that Stop back through the owner, bounded by
what the request's deadline leaves, as a write's handback is. A handback
that does not apply is the reply and nothing is saved. The session is then
captured again, and a lost one replies managed's "The active Windows
session changed before Fan Stop settings could be saved." The handback is
managed's controller Auto, not its release, so it raises no mode pause;
the owner's `CallerRequest` completion pauses automatic Stop at the next
maintenance pass. A save that finds the configuration quarantined pauses
with `SafetyCondition`.

| Site | Boundary |
| --- | --- |
| `setFanStopMode` Automatic, before the gate | `ManualAuto` |
| An enable, resume or Automatic request from a pair that is not the owner, and the console user a lifecycle tick activates | Activation: the pair becomes the owner |
| Any served request from another pair holding the control session, but a shutdown | `Session` |
| `setFanStopSettings` over a quarantined configuration | `Quarantine` |
| `prepare_for_low_power`, and `release_fan_stop_for_lifecycle` (Service stop, low power) before any early return | `Session` |
| A lifecycle tick that reads a moved low-power gate generation, once per generation and before it tries the operation gate (`Automation::at_gate`), and a tick under the gate after a slept gap | `Session` |
| A Performance write or shortcut that stores intent (`apply_locked`) and a Fans write (`apply_fan_locked`, not a lifecycle reconciliation), once the session check passes and before the capture, a lease expiry, a changed application report, a profile save that changes the foreground intent, a reapply that targets Performance or Fans once the adapter is classified, and an owned handback (`release_fan_stop_core`) | `Mode` |
| Maintenance pass or a Fan Stop request's ingress: a stronger known supply | `Power` |
| Maintenance pass: Fan Stop recovery required; the pass or a Fan Stop request holding the gate: a guardian status that is unresolved or failed | `Safety` |
| Maintenance pass or a Fan Stop request holding the gate: a released guardian operation, once per operation | `Released`: a completed thermal exit keeps the eligibility; any other end pauses by its reason |

Power. With the guardian client, each adapter class a write step reads
(`Storage::observe_power`, whose observer `Runtime::report_fan_stop_power`
installs at the request capture) and each class the reader's supply query
keeps (`Schedule::observe`), on an `observeState` or on the maintenance
pass's own read, is queued (`Readings`, at most 16, a repeat of the last
one dropped); a class the pass's read keeps is fed at the next pass or
Fan Stop request. Every maintenance pass feeds the queue in order and then
Battery while Windows reports battery, and every Fan Stop request's
ingress feeds the queue; Windows AC with no new class feeds nothing. The
first known class sets the baseline; a stronger
one pauses with `PowerChanged`, and a weaker one does not.

`Maintained.changed` also reports a pause the pass raised, with or
without the gate, so it is published. `readiness_tests/fan_stop_automation.rs`,
`fan_stop_lifecycle.rs` and `fan_stop_guardian_automation.rs` port
managed's `AutomaticFanStop*` scenarios for each site: the concurrent
Automatic against an enable and a resume, the lifecycle boundary against
a paused resume and against an enable waiting for the gate, a slept gap,
a disabled Stop across a boundary, another pair's status read, observation
and mutation, a write its capture refuses, the reconciliation steps that
leave the Stop armed, the owned policy change, its refusal within the
request's budget and the session lost during its handback, each Resume
refusal, a Resume queued behind an owned handback, the idle low-power pause
with a fresh and an aged-out notice, the recovery pause, the completion of
each end reason, the published pause of a pass, and the power increase,
decrease, unclassified supply and a write step's reading before a Resume.
Unit tests cover the six fields of a thermal policy change and the gate
generation's once-per-move pause.

Deviations from managed:

- The baseline keeps the last known class across an unclassified supply.
  Managed's passes through `ExternalUnknown`, after which its next increase
  never pauses; here an increase across an unclassified gap pauses.
- The supply query's class is fed once, when the reader keeps it, rather
  than every pass: a kept class fed again after a newer write-step reading
  would be a false increase. Managed classifies afresh in each pass.
- The guardian's own adapter reading (`ObserveGuardianPowerSource`) does
  not feed the tracker. The owner ends a Stop on a stronger supply itself,
  and that release pauses with `PowerChanged`.
- Without a guardian there is no power tracker, completion observation or
  recovery pause, since nothing could enter automatic Stop.
- The owner is the user and the session; managed keys it on the user. A
  second session of the same user sees the activation pause, which fails
  safe.
- Another pair's pause is taken under the readiness source lock, which an
  observation in flight can hold, where managed takes it before waiting for
  anything. Managed answers a current user's status read from its cache
  without the admission; native keys the owner on the session as well, so
  the same user's read from another session pauses, which fails safe.
- Managed checks the session again after a settings save. The native save
  is synchronous under the gate, so the session checked before it is still
  the one in effect; only the handback waits, and the session is checked
  after it.
- A resume whose request capture is refused replies the capture's reason,
  as a settings save does.
- Fan Stop recovery pauses in the maintenance pass as well as in the
  automatic monitor, where managed raises it
  ([Automatic Stop](#automatic-stop-slice-7e)).
- Low power pauses in `prepare_for_low_power` and again in the guardian's
  lifecycle release, as managed does; the second changes nothing published.
- A changed application report and a lease expiry pause only with the
  lifecycle triggers, the only composition that resolves the report into
  intent; without them the report is stored and reconciles nothing.
- The maintenance pass never waits for the gate; managed's waits while a
  Stop is owned. A Fan Stop request holding the gate therefore observes a
  release itself before it arms, so a Resume queued behind an owned
  handback always replies the resume-again refusal, where managed's replies
  it when its pass wins the gate and otherwise arms and is paused by that
  pass at once. Both end paused with `ManualAuto`.
- The boundaries a composition reaches depend on its features. The
  resume boundary, the slept gap and the console user's activation need the
  lifecycle triggers; the low-power preparation's pause needs keyboard
  Driver mode, which runs it; the Service-stop and low-power handback pause
  needs a guardian. A guardian composition without the triggers or Driver
  mode therefore crosses a suspend without a pause. The automatic monitor's
  feature implies the lifecycle triggers, and its capture refuses in low
  power, so a composition that can enter automatic Stop never enters it
  across a suspend; without the monitor this changes only the published
  state.
- The slept rule pauses on any gap of 5 s (`SLEPT`) or more between ticks
  that take the gate, a sleep without a suspend notice or not: a power event
  whose tick waited behind a Stop's confirmation for that long pauses too.
  It fails safe; managed pauses only at its resume validation.

## Automatic Stop (slice 7e)

`service-fan-stop-automatic-v1` adds managed's automatic Stop monitor
(`MaintainAutomaticFanStopAsync`, `ServiceControlRuntime.FanStopAutomation.cs`
195-259). It implies the guardian client, live readings (the temperature
sample of slice 7d) and the lifecycle triggers (the lifecycle epoch a run
keys its capture on). Without it nothing enters automatic Stop.

The monitor. The readiness Fan Stop loop (`maintain_fan_stop_loop`) keeps
one monitor run in flight (`MonitorSlot`). A run starts only at a
maintenance interval tick, after that tick's pass, with no run in flight and
at least `MONITOR_TICKS` maintenance ticks (two, one `FAN_STOP_MONITOR`)
since the last one started; a change of the guardian client's count wakes a
pass and never a run. The ticks count from the tick a run started at, and a
pass that ran late delays the start but not the next tick, so after a long
pass two starts can be one maintenance interval (500 ms) apart. That
spacing does not count toward the interval: the gap rule judges the
samples. The passes that follow are polled beside the run, so they keep
publishing what the owner's pump reads while the run holds the operation
gate through a Stop's confirmation, and the controller's status (Starting,
with `canReturnToAutomatic`, while the owner confirms), as managed's status
reads its controller live; such a pass observes nothing. The run is also
polled while the loop waits for the status source: the origin tick holds
the source while its power step waits for the operation gate, which a run
holds until it is polled to its end. Dropping the loop drops the run.

A run (`Runtime::automatic_fan_stop`, in `fan_stop_automatic.rs`) judges the
latest publication:

1. Fan Stop recovery pauses an armed Stop with `SafetyCondition` and resets
   the timer.
2. Its preconditions, for the pair whose armed eligibility it waits on
   (`Automation::armed_owner`): that pair's session (`monitor_session`: its
   write capture authorizes now, the status names no potential controller,
   the Service is not ending), its saved settings enabled, the transaction
   resolved and the Stop its status projects (`fan_stop_can_stop`: nothing
   owned or blocking the thermal writers, the device's Fan Stop evidence, a
   Balanced or unread preset and a fresh USB-C class). A refusal resets the
   timer.
3. The temperature sample (`ReadSource::fan_stop_temperatures`). A sample
   the workers refuse resets the timer; one that comes back late or not at
   all is a canceled acquisition, which `CoolTimer::observe` resets.
4. After the sample it waits for the operation gate at most `DECISION_WAIT`
   (500 ms), never past the sample's maximum age; a gate held longer skips
   the decision. The sample's completion time is taken once the gate is
   held. Under the gate it checks again that the eligibility, the timer's
   reset count, recovery, the thermal writers' block and the session are as
   the run read them, and resets the timer otherwise. Nothing awaits
   between the sample's completion time and `CoolTimer::observe`.
5. At `Due` (the timer has reset itself) it takes a full capture and one
   entry reading under the gate it holds (`fan_stop_entry_admission`, the
   rule a Stop request uses, bounded at 5 s). Its supply feeds the power
   boundary first. If the eligibility moved, the transaction is unresolved,
   or the reading does not admit a Stop or does not complete (a mismatched
   or unknown pair, an adapter query past the budget, a capture that stops
   authorizing while it runs), the run ends without a further pause. Only
   fatal admission evidence ends the run with an error, as it ends a
   request.
   Otherwise it configures the saved settings and enters the guardian Stop
   a Stop request would, with a context (`Automatic`) whose request, entry
   and continuation callbacks all require the eligibility the run read.
   A Stop that does not apply, or a run dropped while it enters, pauses
   with `AttemptFailed`, so it is never retried.

Reset sites, as managed's `ResetAutomaticFanStopTimer`: every precondition
or sample refusal above, a change across the sample, `Due`, every Fan Stop
mode request once its session check passes, every settings save that
changes them (managed returns before its reset when nothing changed), each
released operation the completion
observation sees, and every arm and disable (through the generation they
move, on which `CoolTimer::observe` resets).

Q8, the capture cost. `process_inventory::read` over 50 runs on the
development host (428 processes) took 10.59 ms on average (p50 11.31, p90
11.70, max 11.88). A write capture runs the inventory twice with its
authorization, plus a service scan this measurement did not time, so a full
capture per run costs more than 21 ms each second. A run therefore reuses
the owner pair's last full capture while the lifecycle epoch it was taken
at is current (`Monitor::kept`); every session and power event moves the
epoch, and the status's potential controllers and the Service's end are
checked on every run. The entry at `Due` always takes a full capture.
Its limit: a run sees a competing controller only through the status's
potential-controller list, which a subscriber's or a GET's refresh
updates, so between refreshes the interval can keep counting across a
controller the status does not name yet. The full capture at `Due`
refuses the entry then, and the interval restarts.

F5, the decision's wait for the gate. A lighting stream frame holds the
operation gate from its `try_lock` to its write's completion, at most its
500 ms `FRAME_BUDGET` (`lighting_stream.rs`), at 30 or 60 Hz; a
brightness step holds it for one usage write and its repeats queue on it
(`display_brightness_mutation.rs`). One second is a whole number of frame
intervals at both rates, so in the worst case a decision that met a frame
can meet the same phase a second later, when the sample latency and the
run's start do not shift it, and two skipped decisions restart the
interval (the gap rule: the next sample starts more than
`MAXIMUM_SAMPLE_AGE` after the last one counted). An animated effect can
therefore delay automatic Stop, for as long as the phase holds. The test fixtures complete a frame or a usage write
at once and no physical run has timed one, so the hold is not measured;
the frame budget bounds it. The decision therefore waits for the gate up
to that bound (`DECISION_WAIT`), within the sample's maximum age, rather
than depend on the hold being short.

R1, a live reading behind a Fan Stop sample. A live-readings request queued
on the GPU worker behind a Fan Stop sample waited `AFTER_READING` from its
own reading, which an idle D0 GPU's NVML start outlasts: a scripted run
with that start held 500 ms published a null GPU temperature 4 times in
4. Managed's live read waits on the source's gate for the Fan Stop read.
The worker now records the Fan Stop samples it holds (`FanStopSamples`),
and a live request queued behind one waits until `AFTER_READING` after
that sample's own time; the same run publishes 0 nulls in 4.

Deviations from managed:

- The sample runs outside the operation gate and the decision waits for
  the gate at most `DECISION_WAIT`, where managed's whole pass holds it: a
  sample of up to 2 s under the gate would hold every request. A gate held
  longer, a request through its confirmation, skips the decision as a
  skipped managed pass would, and the next sample's gap rule judges the
  interval. Because a request can now reset the timer while a
  sample is in flight without moving the generation (a mode request or a
  save), the run also compares the timer's reset count, and a sample taken
  across a reset is discarded.
- A run's session check reuses the owner's capture while the lifecycle
  epoch holds (Q8); managed's admission reads are cached state.
- One entry reading at `Due` serves both the run's admission and the
  controller's, where managed's pass and its `SetModeAsync` each read: both
  run under one gate hold, so nothing can write between them.
- An entry the reading at `Due` does not admit or complete resets without
  pausing, where managed's refused `SetModeAsync` pauses `AttemptFailed`. The run's
  supply check uses the class the reader kept, up to its maximum age old,
  where managed's pass classifies afresh and would have reset the timer
  before `Due`.
- A stronger adapter the reading at `Due` finds pauses `PowerChanged`
  before anything is dispatched; managed's refused `SetModeAsync` pauses an
  eligibility its classification already paused. The same feed applies to
  a Stop request's entry reading, as managed's `ChangePowerSourceCore` sees
  every classification.
- The confirmation's continuation also requires the eligibility the run
  read; managed's checks the owned admission alone. A manual Auto or any
  other boundary during the confirmation therefore returns the fans to
  Auto at once, and the Automatic request that raised it finds nothing
  owned.
- A Stop that ended releases the delegation, which drops the reader's kept
  class (slice 7c), so the monitor resets until the next maintenance read
  keeps a fresh one, at most `INTERVAL` later.

`readiness_tests/fan_stop_guardian_automatic.rs` drives the monitor through
`StatusSource::monitor_fan_stop` over the scripted guardian client, with a
scripted temperature source and clock (`Temperatures`): the opt-in and the
30 s default, the restarted start state, the gap and backward-clock rules,
refused, canceled, late, invalid and warm samples, a manual Auto before
the Stop, during the sample and during the confirmation, Resume after a
manual Auto, the thermal re-arm and the other end reasons' pauses, a
failed and an uncertain start that is never retried, maintenance passes
and notifications that never sample, low power, a locked session and
another console session, the owner's continuity during a confirmation
past its staleness bound, a dropped run, an entry the reading at `Due`
refuses, an entry reading at `Due` that does not complete (a mismatched or
unknown pair, a late adapter query, a refusing capture and a power notice
during it), a stronger adapter at `Due`, the fence and a caller's
delegation, the settings and refused-Stop resets, an unchanged save that
keeps the interval, the status while a Stop confirms, a manual Stop
confirmed during the sample, the decision's bounded wait for the gate, and
the Q8 capture reuse. Two of its tests drive the readiness loop over that
source in real time: an entry reading at `Due` that does not complete,
after which the loop goes on, and the origin tick's power step during the
entry reading with a temporary full charge as the charger goes, which
completes once the reading does.
`readiness_tests/fan_stop_monitor_loop.rs` drives the loop on the paused
clock: one run per monitor interval at ticks only, never at a change, the
passes beside a run in flight, the run polled while the loop waits for the
source, and the run dropped with the loop.

## Firmware compatibility override (`service-firmware-override-v1`)

A Service built with `service-firmware-override-v1` serves
`setFirmwareCompatibilityOverride` as managed's
`SetFirmwareCompatibilityOverrideAsync` does on exact RZ09-0581. It saves one
preference, `allowUntestedFirmware`, in the user's configuration aggregate and
touches no device. On this model the value changes no admission: managed
identifies it with model-scoped firmware admission, so the override never
gates it, and native's admission is the exact-model metadata observation, which
has no firmware-version rule to override. The value is stored for the user and
for the managed Service that reads the same aggregate after a handback.

Managed's order, native's replies:

| Managed | Native |
|---|---|
| Not the active interactive session | The runtime's own check refuses before the store; the endpoint answers mutations only for the control session, so the connection closes without a reply. A SYSTEM caller receives the Blocked reply (deviation 7), "Another Windows session currently controls OpenBlade hardware." |
| `ConfigurationQuarantinedException` | Blocked, managed's quarantine text, with the aggregate untouched |
| Saved | Stored, "OpenBlade will allow this exact laptop model to run on untested firmware." or "OpenBlade will require the tested firmware baseline." |

The save is the store's transaction every preference save uses: exact backups,
the `recovery-required` record, the three documents, the verification of the
stored aggregate and a readback before the reply. Every failure leaves one
whole aggregate, and a record that cannot be cleared closes the store. A value
equal to the saved one writes nothing.

### Device-free capture

The request takes `Runtime::preferences_storage`, a shared accessor for a
request that changes the user's saved preferences and nothing on the device
(`Capture::Preferences`). It checks the loaded origin's mutation artifact and
the session's exact primary SID and logon, then opens the user's store. It
takes no lifecycle epoch and reads no device, power or competing-controller
state, because managed admits such a request with the active session and an
admitted configuration only. A competing controller or the low-power gate
therefore refuses nothing. It keeps `capture`'s fences against another user's
fan or temporary-charge owner, whose cached store it must not evict
(`fan_cross_user`, `temporary_cross_user`), and it skips `capture`'s release
of an ended temporary-charge owner, which frees a journal reservation and not
the device. An ended owner from another pair therefore keeps refusing the save
until a capture or `temporary_event_needed` releases it.

The lighting policy's OpenBlade control mode takes the same accessor
([lighting policy](windows-native-lighting.md#requests)), so it compiles
with either feature. So does `setExternalLightingOverridePolicy`, whose saved
preference is the only thing it writes before its reapply
([suppression and the override policy](windows-native-lighting.md#suppression-and-the-override-policy-slice-l4b)): the reapply takes
`capture_intent` like every lighting write.

The thermal policy requests keep `capture_intent`, whose competing-controller
and unknown-power refusals are a documented deviation of theirs
(`thermal_policy_mutation.rs`). Moving them to this accessor would drop those
refusals and change their replies and tests, so it is not a mechanical change
and was left.

### Status

The member is `allowUntestedFirmware`. It joins the saved private members every
retained projection carries (`project_saved_members`): the active user sees the
saved value, and every other view, the inactive publication, another user's
status and an unavailable projection included, reads `false`, as managed's
`ProjectStatus` does. Like the other private members it appears once the
user's projection exists, which the request itself retains, so a value managed
saved shows after the user's first storing request (an override, thermal or
profile save, not `getStatus` or `observeState`, which leave the member
absent after a restart). Until then it decodes as `false`. The reply is
followed by a new revision carrying the value. `firmwareCompatibility` is
the host's own and does not follow the override.

### Deviations from managed

1. No observation follows the save (managed `ObserveAsync`, whose failure
   appends "Laptop status will refresh automatically"). The policy cannot
   change admission here, so a device read adds a HID round trip and a failure
   mode without information. The reply never carries that suffix.
2. No lighting-renderer invalidation when the override is disabled. Managed
   does it only when its provider `RequiresUntestedFirmwareOverride`, which
   is never true on this model.
3. A value equal to the saved one is not rewritten; managed rewrites identical
   bytes. The reply and the stored state are the same.
4. A store failure replies Failed with the store's reason, where managed's
   exception ends the request without a result (as the thermal policy
   requests do).
5. The capture is device-free, as above, where the thermal policy requests
   take the write capture's admission.
6. The member reads `false` wherever the user's private projection cannot be
   built (a competing controller refuses its capture), as every private member
   does, while the save itself is unaffected.
7. A SYSTEM caller gets Blocked with the inactive-session text, where managed
   admits LocalSystem as Active and stores (`InteractiveSessionAuthority.cs`
   43-46). No shipped LocalSystem client sends this request, and native admits
   mutations from the interactive control session only.
8. A store that cannot be opened, or a missing Reader, answers the capture
   reason ("Saved configuration or the current session is unavailable") or the
   custody text, where managed has no such step; the quarantine text is only
   for a preserved aggregate.
9. No publication follows a quarantine refusal, where managed publishes its
   status. The refusal changes nothing a status carries.

The feature implies `service-profiles-v1`, whose store holds the aggregate,
and adds the capability marker `service-firmware-override-v1` last. Both
package readers refuse the feature and the marker by name ("The firmware
compatibility override is not admitted for packaging."): no packaging stage has
admitted a native Service that writes the user's configuration.

The reply texts are managed's, read from
`ServiceControlRuntime.SetFirmwareCompatibilityOverrideAsync`; no managed
vector records them. `readiness_tests/firmware_override.rs` covers both texts,
the unchanged value, the quarantine refusal, the inactive-session refusal
before any store is captured, a competing controller that refuses nothing, a
refused capture, a restart, the active and other-user projections and the
closed connection for a malformed value. The shared preference-save fault
matrix (`profile_storage_tests.rs`, `preference_saves`) runs over the save:
a failed write at every point, a stranded stage, a preserved aggregate and the
restart that reads what is durable.

## Submission, ambiguity and finite transport lifetime

The portable typed pair resolves both 0D/02 reports before the first mutation.
Every admitted preset uses its destination directly when current admission
permits it. Exact0581 external-power current-manual plus effective-desired-manual
fan policy stores the request without setters; it does not restore per-preset
fans. The fan request that later returns the fans to Automatic applies it.
Automatic-active plus saved fixed fan intent remains direct there: managed's
reconciliation instead leaves the preset for the return to Automatic, whatever
the fans are. Native keeps the external-power order because it has no reviewed
manual state pair for Custom, so fans saved manual could not be entered from
it without the preset first. On battery native follows
managed. No blanket
Balanced/Automatic reset is an entry prerequisite.
The same native port worker and finite process transaction allocator are used;
all write, per-command power and final readback identifiers are reserved before
submission. Reopening a handle or replacing a worker does not reset that budget.

Performance and fan requests run for a 6 s recipe budget, the battery request's,
both at the request (`readiness::mutation_budget`) and in the mutation worker,
which otherwise caps a job at the 3 s observation bound. The 2 s frame deadline
was sized for a preset request: 4 snapshot and 11 recipe exchanges, about
133 ms each. The longest recipes are 4 + 17 exchanges: Custom from a Custom
baseline (the observation and its levels 4, the 07/8C read 1, four setters with
their power reads 8, the final pair and its levels 4), and a fan return to
Automatic with Custom or a manual entry with its intermediate pair. The fan
recipe also waits up to 210 ms after an entry state pair and 65 ms between target
commands. 6 s leaves those 21 exchanges twice the per-exchange time of the 2 s
deadline after the 275 ms of spacing. Each operation also checks its own
measured pace once (`Pace`), after its Prepared row and its first setter's own
07/8C reading and before that setter's intent row. With `E` exchanges and `A`
journal rows left, it runs only if
`now + slowest + (E - 1) × second + A × append + fixed` ends before the
deadline; `Limit::check` fails at the deadline itself, so a projection that
ends exactly there is refused. `slowest` and `second` are the two longest
exchanges so far, each timed from the previous reply (the first from the
operation's start) to its own reply. Each one therefore charges the work before
its send as well as the send, the settle wait and the reply: the discovery and
authorization before the first exchange, and each checkpoint's two
authorizations, custody check and origin verification. Only the Prepared
append is taken out of its exchange. `append` is that append, timed directly.
`A` is two rows per setter (intent and acknowledged) plus the closing row, and
`fixed` is the fan recipe's spacing. The projection excludes retirement after
the closing row, and it charges every remaining exchange at a measured one, so
work that grows after the check (a slower checkpoint, or an exchange with more
checkpoints than the measured ones) is not charged. One stall is charged once, so a single 07/8C read held up to
1 s, or a slow append that still fits, does not refuse a recipe with seconds to
spare. A device that is slow throughout has two slow samples by the check (the
recipe's first 07/8C reading and the first setter's own), so the second longest
carries it. A slow journal is charged for every row left. The earlier rules
failed both ways: the mean let one slow read or append through to an overrun,
the slowest interval between completions refused healthy recipes after a
single 500 ms stall and still let a uniformly slow device and journal start and
overrun, and timing exchanges from send to reply let Silent with a 210 ms
checkpoint, or Custom with a 126 ms one, start and overrun with setters
submitted. Otherwise the intent stays saved, no setter is submitted, retirement settles the Prepared row as known not
submitted, and the reply is Blocked with "The remaining request time cannot
cover this recipe at the measured device pace; no thermal setter was
submitted." (no fan setter, for a fan request). Owned Stop fan cleanup is
paced once, before its first row (`Pace::covers_before_rows`), against what is
left of the source drain. This recipe has timed no append yet, so every row
left, its 31 included, is charged at the shortest of the last four rows its
user's store journaled (`Storage::append_pace`), whose reading, checks and
flushes are the same. One stalled row, even the last one before the Stop,
therefore refuses nothing. A request that sends a setter journals at least four
rows, so a journal that is slow throughout is charged as slow and the cleanup
does not start. Between the two, a journal whose rows vary around the limit can
still start and overrun, and so can one that has been slow for fewer than four
rows. The owner of a fan always has such rows. A store that has journaled
nothing, as a new one after a user switch, charges rows at the second longest
exchange. When the recipe does not fit it writes no row and sends no setter. The
refused recipe's transaction IDs were reserved but never sent, so retirement
returns them to the pool. A fan record pins its IDs only once a setter may reach
the device, so a refused fan recipe returns them too.

With `service-profile-triggers-v1`, `reportApplicationContext`,
`updateProfiles` and the exit of `setHyperBoost` run for an 11 s reconciliation
budget (`service_frame::RECONCILE_BUDGET`): the status snapshot and the longest
performance step are the 21 exchanges above, and the fan step that follows
under the same deadline adds up to 17 more. 38 exchanges at twice the 133.3 ms
frame exchange plus the 275 ms of fan spacing take about 10.41 s, which a
compile-time assertion next to `RECIPE_BUDGET` checks. Each step still refuses
at its own measured pace. These requests are not canceled at their
deadline (`readiness::reconciles`): the runtime refuses before it records or
stores once the deadline has passed, and after that each step bounds itself,
so a result that finished late is still answered instead of closing the
connection after a commit. A step whose transfer has not retired
`RECONCILE_MARGIN` (1 s) after the deadline is dropped exactly as
`serve_mutation` drops an explicit request at its deadline, and the trigger
answers and releases the mutation gate. The Reader keeps that step's worker
and permit, so every later mutation first waits for the worker's own
retirement and then settles the permit (`ReadSource::drain_mutation`), and a
journal row past its intent stays unsettled and fences the store. No later
request can submit while the old worker still might. The reply is Failed "The
reconciliation did not finish within its budget." with the store's
reconciliation reason, after a save too ("Profiles were stored. ..."): the
profiles are stored and a command may have been submitted, so the caller must
not read Stored as a settled hardware result. When the step had journaled
nothing that could be submitted, it is a transient Blocked refusal instead.
A step whose newest row is Prepared, with no setter intent yet, counts as
possibly submitted at the bound: the reply is Failed and the debt is settled.
That is conservative, since the worker may still be running and the journal
alone tells which.
The native Agent's report waits for the budget and one frame more (13 s,
`REPORT_REPLY_BUDGET`), which covers the margin. The managed tray's
`ServiceClient` bounds only its 2 s connect and waits for the reply without a
limit.

A fan operation's checkpoints reread saved policy, so that a change between
setters stops it. They resolve it again only when a digest of its inputs
changed: the override and configuration files, the override bytes this storage
accepted and both temporaries (`Storage::policy_inputs`). A full resolution
reads the aggregate once and decodes its profiles into the typed set
(`Storage::profile_layer`); the digest reads the five files once (about 1.2 us
in memory).
An unexpected Custom final selector rejects confirmation without allocating
unreserved Custom component queries. Ordinary full observation still reads both
Custom components. A pair the model does not offer, such as High/High or a CPU
level only Synapse sets, confirms the Custom performance and the fan selector
while the CustomPerformanceSettings remain unknown. The shared managed codec admits absent
settings only for confirmed Custom observation; desired and requested Custom
intent remains strict, and malformed present settings are rejected.

Each user's store keeps that user's `configuration.writer-lock` for as long as
anything holds the store, which can be long after another user took over: the
view of the last battery change, a notice not published yet, the last fan change
and the last capture each hold the store they were made with. The Service
(`StoreCache`) therefore remembers the stores of earlier users without holding
them. A returning user gets the one that is still held, read again as a new one
is (`Storage::reopen`): the journal as the other user left it, and the saved
settings without the temporary overrides, as managed's activation loads them. A
refused read refuses the request and leaves the other user's store in use. A
store that nothing holds any more is opened again. So no user ever has two
stores, and the Service remembers no store that is gone.

A machine-global thermal-mutation.journal lives under the SAME owner Store.
Per-user configuration adapters route its I/O through retained ReadCustody, so a
SID switch cannot bypass an earlier user's ambiguity. Each durable stage includes
original request ID, SID, peer PID/session, owner-generation digest, full typed
requested intent, intent hash, resolved destination, and ordered progress:
Prepared, FirstIntent, FirstAcknowledged, SecondIntent, SecondAcknowledged,
Confirmed (ordinals 0-5), plus KnownNotSubmitted (6), and for Custom
ThirdIntent, ThirdAcknowledged, FourthIntent and FourthAcknowledged (7-10),
between SecondAcknowledged and Confirmed. Every journal owner nonce is checked against the complete validated
Active owner history retained by the same Store, including legitimate historical
owners. Unknown owner references are refused on read and before replacement.
Intent is flushed and read back before each possible submission.
Prepared proves no mutation intent was reached. It stays fenced until actual
worker/transport retirement permits a checked Prepared-to-KnownNotSubmitted
append for the exact owner/request/user and unchanged journal prefix. FirstIntent
and later incomplete stages preserve possible submission. Persistence failures latch quarantine in memory and leave
partial staging on disk. Cancellation retains the actual worker until native
callback retirement; dropping a requester cannot release custody early.
Configuration replacement failure, accepted but ineligible intent, transaction
capacity, pre-submission refusal and possible submission have distinct outcomes.
A known-unpublished activation refusal may reconstruct a reader only after real
drain; uncertain publication retains the fence. Every mutation entry point stops
the reader before its own admission checks: `ReadSource::mutate`, owned-Stop
`mutate_cleanup`, and `drain_active`, which the battery, temporary-charge and fan
entry points (a reconciliation's fan step included) call before they capture
admission. Each stop retains the reader-drain phase before it waits
(`ReadSource::stop_reader`), and the next read or mutation rebuilds the reader
only after the stop is confirmed and integrity and read custody are freshly
admitted. A refusal that submitted nothing therefore leaves reads running, even
when its caller returns without calling `mutate`, the drain was canceled, or the
request was refused while suspended and the system has resumed. A fenced source,
an unconfirmed mutation-worker or reader stop and an integrity failure stay
sealed. Initial read admission precedes
ID reservation. A sent ID returns to the pool only after a later answer to the
same command; see the allocator rules in
[the native development Service](windows-rust-development-service.md).

After ambiguity, explicit observation remains read-only. It can report current
thermal state but does not clear the durable mutation fence or replay an uncertain
request. Unresolved owner history cannot be repaired by guessing retirement.
Managed recovery accepts thermal journal history through the native-to-managed
handback described in [thermal history](windows-rust-thermal-history.md#native-to-managed-handback):
Setup records each unsettled or owned obligation of a crashed generation, and the
managed Service resolves it by fresh reads without replay. The handback is
one-way: no later native generation can own firmware state after it. Transport
retirement alone is not firmware reconciliation. Inherited manual-fan ownership
is reported, not adopted. An unfinished roll of the journal is retired over, as
[thermal history](windows-rust-thermal-history.md#publication-and-metadata-recovery)
says.

The read-parity gap for observed HyperBoost is closed in the status: every
confirmed state carries the identified [capability record](windows-rust-development-service.md#capability-record),
whose HyperBoost access the managed decoder requires beside an active
HyperBoost. An explicit Automatic fan
request still stays refused while HyperBoost is observed; lifting that refusal
is a separate change. Owned Stop, which publishes nothing, closes the owner with 51.
Full native-read/managed-codec parity, including that combination, remains future
work; the confirmed-only Custom correction grants no new write authority.

## Offline evidence boundaries

The focused native dispatcher tests use the actual installed dispatcher, runtime,
Storage, ReadSource, typed Reader and native worker lifecycle with explicitly
injected memory-only metadata, caller, custody, files and ports. Separate prelisted
own-user private-file tests use the actual ProtectedFiles and durable Store,
including first reservation, atomic journal replacement, exclusive sharing,
restart and cross-SID refusal. The profile transaction also runs on real files:
the eight tests in `profile_storage_real_tests.rs` drive the actual
ProtectedFiles, with only the security verifier injected, in a private directory
under the temporary directory, through a refused rename, leftover and held staging files, a recorded transaction
and exact-byte deletion. Constructors take those inputs before any default
root resolution. Real controller/token/session/SCM/HID suppliers are compiled,
not executed. Managed tests parse emitted native replies with the actual v95 codec
and inspect explicit artifact capabilities and conservative recovery refusal.
The native test marker emits the original received UTF-8 payload, preserving
property order and the leading polymorphic discriminator. Extraction retains
those payload strings unchanged; parsed/sorted JSON is not wire evidence.

Final evidence must bind the exact clean commit/tree, full compiler inputs and
outputs, actual feature/define sets, complete inspected test bodies, held harness
hashes, exact prelists and original logs/TRXs. Prior evidence is reusable only for explicitly unchanged inputs with recorded
equality; changed production paths require fresh focused evidence. Installation, hardware validation, lifecycle
experiments, package publication and default activation remain outside this stage.
