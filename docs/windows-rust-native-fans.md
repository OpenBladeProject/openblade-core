# Native Windows fan slice

The optional `service-fan-mutation-v2` composition adds explicit linked
Fixed, Maximum and Automatic requests on the currently admitted native
RZ09-0581 / 1532:02E0 backend. The installed managed default is unchanged.
Other model catalogs do not grant this backend's actuation capability.

Fixed accepts 2,000–5,400 RPM in 100 RPM steps. Legacy Maximum retains its
own requested mode and resolves to 5,400 RPM. The 0D/01 target ACK proves
setter completion; 0D/82 independently proves mode and selector. Target RPM,
manual subtype, settled EC output and physical rotation are not readable here.
No 0D/81 getter or tachometer inference is added.

The codec, installed dispatcher and runtime use the existing serialized
ReadSource, Worker and Reader. Generic manual target changes send targets only.
Balanced and Performance entry preserve their admitted selectors; Performance
entry includes independent intermediate mode proof. Native enters manual fans
only from Balanced or Performance (selectors 0 and 2) on external power. Managed
applies a Fixed request from every selector on external power, Silent, Custom,
Battery Saver and Battery Balanced (5, 4, 3 and 6) included, and on battery
from Balanced, Battery Saver and Battery Balanced (0, 3 and 6). Native stores
those requests and replies that no native recipe applies them, including on
battery and after a Windows battery source drops an AC temporary from the
request check. Managed's state pairs for them, `[1, channel, 5|4|3|6, 1]`, are
not fixture entries, and native admits the Balanced pair on external power only.
Porting them needs its own evidence review; the port is deferred. An explicit Automatic
request that leaves saved manual fan intent goes directly to the saved
Balanced or Performance preset, as managed does: that preset's 0D/02 pair
carries the Automatic fan mode, so the stored performance intent is applied in
the same pair. Without such a preset, or with a saved GPU clock effect, it keeps
the observed selector. Under Silent, Battery Saver, Battery Balanced or Custom
selectors managed still hands manual fans back with a fan state pair under that
selector; native has no such pair, so with a saved GPU clock effect neither a
fan return nor a performance request leaves those manual fans (deferred).
Owned Stop cleanup writes only under the owner's selector,
on any external class: the handback commands are the same there. An explicit
Automatic request whose fans are already Automatic is a true no-op under the
destination selector, or under a selector or power class with no native
recipe, and never establishes ownership.

When a fresh, agreeing 0D/82 pair shows Automatic fans, owned Stop closes an
OpenBlade owner with progress 51 and no setter. That covers every stock
selector (Balanced, Performance, Silent, Battery Saver, Battery Balanced),
Custom with Automatic fans and HyperBoost (mode 7 with Automatic fans), on any
power source: Stop reads only the pair for this, not 07/8C. Managed does the
same: `ExactFanControlOwnership.ObserveTopology` clears ownership on any
confirmed Automatic fan mode, and shutdown cleanup writes nothing when fans
already use firmware Automatic. Stop reads no Custom levels, so it settles
Custom with Automatic fans whatever its levels, as managed does. The 51 row repeats the owner's record,
including the source it recorded. The old selector is never written back first.

An explicit Automatic request closes the owner the same way when it has
nothing to write: the plan keeps the observed selector, or no native plan
exists (battery, Silent, Battery Saver, Battery Balanced, Custom). It needs a
decoded 07/8C source to resolve the saved intent: a classified class, or
unclassified external power (source 3) with fresh Windows AC presence (see
[unclassified external power](windows-native-thermal-mutation.md#unclassified-external-power)).
Its baseline read uses the same Custom getter as every native observation, so
a Custom reply publishes the levels it read, or `null` levels for a pair this
model does not offer, such as High/High. A saved Balanced or Performance preset that differs from the observed selector on external power
writes its own pair and closes with 50. The reply names the firmware selector
only when it differs from the owner's recorded Balanced or Performance
selector, claims the saved preset only when the readback confirms it, and
otherwise says it was not applied. HyperBoost stays refused on this path:
its reply would publish an observation outside managed read parity.

Stop closes the owner only after fresh admission. Every power-source,
suspend/resume and session notice advances the lifecycle epoch that the
owner's own capture pins, so after an unplug, an adapter change, a lock or a
resume the owner's capture refuses. Stop then runs the owner's full handback
recipe under the Service's own cleanup admission at the current epoch
(`FanHandbackPermit`, composed with `service-fan-mutation-v2`), which needs
no signed-in user; see
[development Service](windows-rust-development-service.md). Only without
that admission does Stop use a separate settle-only permit. It captures the owner's exact
SID, session and logon at the current epoch and rechecks origin and package
trust, the original custody and its generation, the unlocked console session,
the AC line status and competing-controller absence before each read. It can
append only the 51 row, so it cannot submit a setter; manual fans then keep the
owner outstanding. Nothing is captured while Windows reports suspend. The
permit's own half (owner and release flags, the per-read recheck, the saved
fan configuration, the 51-only journal and result admission) is covered by
readiness tests and mutants. Its Windows half (`WindowsGuard::capture_settle`
and `authorize_for`) is source-reviewed only: the tests drive a `SettleFresh`
model of it, not the real console, token, AC-line and controller suppliers.
The Service's cleanup admission differs: its tests capture the real
`CleanupGuard` over a scripted origin, power state and controller inventory
(see [Cleanup admission](windows-rust-development-service.md#cleanup-admission)).

Native and managed differ after such an event. Managed advances its fan
authority epoch, which drops exact fan ownership
(`ServiceControlRuntime.AdvanceFanAuthorityEpoch`), on a resume
(`BeginResumeValidationAsync`), an active-user change (`ActivateUserAsync`)
and a competing controller's arrival (`RefreshControllerPresenceCore`), and
its owned Stop handback then refuses (`OwnedManualFanHandbackBlockReason`),
so manual fans stay manual. Native keeps the owner through those events and
hands its fans back to Automatic at Stop, under fresh admission that still
requires the exact device, a known Windows power state and no competing
controller at that moment. Only an unclassified 07/8C reading also needs
Windows AC: a classified one hands back on Windows battery too. Returning the
fans to firmware is the safer direction, so the difference is kept.
Disagreeing or undecodable readback (including mode 7 with manual fans) keeps
the owner outstanding on both paths. So do manual fans under another selector at
Stop; an explicit return on external power writes the saved destination's own
setters and closes with 50. Without a destination there is no fan pair for
selectors 5, 3, 6 and 4, so it writes nothing, and an unsupported saved Custom
keeps the fans manual and says so, as managed does.

Known gaps at Stop:

- HyperBoost restore. If firmware restores manual fans when HyperBoost ends,
  the owner was already closed at 51 while HyperBoost showed Automatic fans.
  Managed has the same exposure.
- Competing controller at Stop. The settle-only permit requires fresh
  competing-controller absence; managed's Automatic no-write branch does not
  (`OwnedManualFanHandbackBlockReason` returns on Automatic before it checks
  for a controller). With Synapse running, native Stop leaves the
  owner at 30. This fails closed and costs liveness only.
- Low power. Native detects suspend only from a delivered `PBT_APMSUSPEND`.
  Modern Standby may deliver none (managed's `ServiceLifecycleRefreshLoop`
  says so at its display-off branch), and no notice arrives after
  `STOP_PENDING`. A Stop during such a suspend is admitted as if the laptop
  were active: the owner's own path and the cleanup admission can both send
  the handback's setters, and the settle-only permit can write its 51 row.

Other requests in Custom, Silent, battery and delegated states store intent
with a zero-setter pending software outcome until their separate native
recipes exist. No fallback profile or background control loop is added.

Every setter has fresh exact-device, caller/session, controller, lifecycle and
07/8C source admission. An unclassified reading needs fresh Windows AC presence.
Before anything is stored, a battery reading under Windows AC or unknown power
is blocked, and on classified power the request runs managed's fan power
policy and combination checks against managed's power source: Battery under
Windows battery, whatever the adapter reads, and the adapter's class under
Windows AC (see [native thermal mutation](windows-native-thermal-mutation.md)).
A classified reading needs Windows AC that agrees with it, or Windows battery,
where managed admits a fan command unchecked (`allowBattery`); unknown Windows
power admits none. A return to Automatic that carries a saved preset needs
Windows AC throughout, as managed applies that preset through
`SetPerformanceAsync`. Under Windows battery a saved Balanced or Performance
override is not valid, so the return is rejected and stores nothing. A preset
that passes the check, such as one from the power profile, is refused before
Prepared and writes nothing. That return still stores Automatic, so a later one
no longer leaves saved manual intent and, as in managed (`previousManual`),
carries no preset.
The reading must be in the operation's first class or another
external class whose destination is the same. A transition that writes the
Performance state pair without carrying a saved preset, owned Stop included,
stays in its first reading's class (managed acPreset with
`EnsureThermalWritePowerAsync`). A target-only change under manual fans and
Balanced have no such pin.
State-channel, state-to-target and target-channel spacing remain at least 10,
210 and 65 ms, alongside native feature settling.
The complete recipe and all command IDs are frozen before Prepared. Ordinary
preflight consumes four IDs. Remaining target-only, Balanced-entry,
Performance-entry and direct-Automatic budgets are 6, 10, 12 and 6 IDs.
Before any manual setter, another ten IDs are reserved for normal Stop's fresh
reads, checks, direct Auto pair and independent final proof. Every ID the
record names stays pinned once a setter may reach the device, so ordinary
observations cannot consume them, until a durable row closes the record: its
own 50 or 51, its 6, or a newer owner's 30 or 50. The next fan or battery
mutation's Reader then unpins them at its retirement, and a sent ID without a
correlated reply stays out of the pool. An unresolved or quarantined record
keeps its pins. A request refused before its first setter, such as by the pace
check, returns them. Other IDs return to the pool under the rules in
[the native development Service](windows-rust-development-service.md).

The fan history contract is `service-fan-mutation-v2/rz09-0581-linked-v1`.
It binds requested intent, complete selected recipe, source, selector, ordinary
and cleanup IDs to the original producer/request/user/session. Existing v1
performance rows, numeric meanings and raw commitments remain unchanged.
Fan progress uses 0 for Prepared, 10–17 for indexed setter intent/ACK, 30 for
mode-proven manual ownership, 31 for owned release preparation, 40–43 for
release intent/ACK and 50 for independent Automatic proof. The linked-v2 and
v3 contracts add 51: an owned 30 row closed because Automatic was observed,
with no setter. The row keeps the owner's recorded selector. Numeric 6 remains
Prepared-only KnownNotSubmitted after positive native retirement. Progress 30
completes the explicit request while retaining its firmware handback obligation.
Transport retirement alone cannot settle that obligation. Partial/future/foreign
contracts remain fenced. Original cleanup may resume after a later fully retired
Prepared-only request, using only its exact original record and retained IDs.
A partial later submission cannot authorize that resumption.

Normal Stop immediately denies ordinary writes, joins active original work,
then permits one bounded direct Auto release of the positively established
in-process owner. Expected Stop denies ordinary reads without discarding retained
custody. Unexpected origin or trust loss never becomes cleanup authority. After an epoch
change the owner's own capture refuses; the Service cleanup admission may still
run the handback recipe, and without it only the settle-only 51 close runs.
The established owner is kept separately from a candidate request, so a refused
identical request cannot discard its cleanup budget. Metadata-only settlement
can append only exact Prepared-to-KnownNotSubmitted evidence and grants no
firmware authority. Final result admission is separate from permission to submit
another command. Cleanup failure still permits mandatory resource retirement
and keeps firmware settlement unresolved. Fixed/Maximum sleep policy is unchanged.

Protected storage reserves the complete fan branch and retained prior cleanup
capacity before Prepared. The Rust and managed readers share canonical vectors,
original-owner/producer joins, global submission fences and history commitments.
The compatible rollback reader must ship first; an older incompatible reader
refuses new rows without deleting evidence. The new signed producer capability
is required; the original performance-only composition remains supported.

Validation for this slice is offline source, cached compilation and explicitly
injected/private-root tests. No installed-native execution, provider execution,
hardware observation, installation or sleep/resume test establishes this slice.
Stop guardian, duty control, cooling pad, broad automation, other models,
full Windows replacement and coordinated runtime/package cutover remain later work.

## Manual fans under a battery selector

Synapse can leave selector 3 (Battery Saver) or 6 (Battery Balanced) with the
manual flag set. Native returns those fans to Automatic only through a saved
destination ([Apply on fan handback](windows-native-thermal-mutation.md#apply-on-fan-handback)).
Without one, or when the saved preset is a battery preset and the charger is
unread or rejected, `Plan::select_toward` has no plan: nothing is written and
the fans stay manual.

Since main 863952f3 (#1109) managed hands them back on such a charger too. It
keeps the reported selector, clears only its fan flag with one `0D/02` per
zone, reads both zones again before each write, accepts a second zone that
firmware already returned to Automatic, and restores no saved performance
(`OrdinaryThermalPowerAdmission`, `ProductionBatteryPort.SetFan`,
`ControlCoordinator`). Native needs four things for that, which this port does
not have: a fan pair for selectors 3 and 6 (`FanPair::state` admits 0 and 2),
an owner record that names them without a destination, reserved transactions for
the reread before each setter, and a settled outcome for a zone that needed no
write. Its power admission is ready: a fan command without a carried preset is
already admitted on unclassified power with fresh Windows AC presence.

## Manual fan curve (`service-fan-curve-v1`)

The pure rules live in `openblade_domain::fan_curve` (feature `fan-curve`):
managed target selection, interpolation, range clamping and the temperature
filter, replaying the vectors `FanCurveNativeVectorsTests` records from
managed (`fan-curve-vectors.json`). The Service feature `service-fan-curve-v1`
drives them. It implies the fan writer (`service-fan-mutation-v2`), the CPU
and GPU temperature workers (`service-live-readings-v1`) and the lifecycle
triggers (`service-profile-triggers-v1`), and publishes fan mode 2
(ManualCurve) in the capability record's `fanCurve` group. Both package
readers (`native_package.rs` and `NativeArtifact.cs`) refuse the feature and
its capability marker by name until packaging admits it.

The curve uses only the reviewed RZ09-0581 fan commands. `FanPair::targets`
sends the 0D/01 target setter `[0x01, channel, rpm / 100]` once per channel,
each value 2000 to 5400 RPM in steps of 100 and each channel acknowledged on
its own. `FanPair::target(rpm)` is `targets([rpm, rpm])`, so Fixed and
Maximum keep writing equal targets through the same codec. Only ManualCurve
writes different CPU (fan 1) and GPU (fan 2) targets.

### v4 fan record

ManualCurve records use the contract
`service-fan-curve-v1/rz09-0581-fan-linked-v4`, and only they use it. The
row grammar, progress numbers, the 51 close and the coexistence with battery
and temporary-charge rows are v3's. A v4 record carries intent mode 2
(`FanIntent::CURVE`) and a `targets` member, `[fan 1, fan 2]`, each an
admitted target RPM. v1 to v3 records keep their exact bytes and have no
`targets` member: absent, never null. A record's requested mode must match
its intent, ManualCurve included. A reader without v4 refuses the row
without deleting it, as for any future contract. The journal is reserved
before Prepared as for every fan record, and no curve write skips it.
`NativeFanCurveHistoryTests` records the shared vectors
(`tools/openblade-windows-host/tests/data/fan-history-v4.json`) from the C#
reader, with v1 to v3 regression rows, and the Rust reader replays them.

### Entry, steps and hand-back

A curve is entered by the ordinary fan paths: an explicit `setFanOverride`
or `setPerformanceOverride` naming ManualCurve, or a reconciliation of saved
ManualCurve intent (a profile rule, a lifecycle tick, or startup after a
restart). Entry writes both fans at 5400 RPM, the state pair first over
Automatic fans, as managed's explicit request and restart recovery do.
Saved performance under a manual fan intent is stored for the return to
Automatic, as under Fixed. A reconciliation over a running curve, such as a
later rule report, finds the fans matching, as managed `FanModeMatches`
does, when its reading shows manual fans, the live curve owner of the same
user wrote the same saved curve, and the drift tracker owned those manual
fans before this reading was judged. It then writes no fan setter, and the
loop keeps stepping. Fans changed outside OpenBlade are not adopted: after
an observed change, even one back to manual, the reconciliation enters the
curve again at 5400 RPM. The loop's admission uses the same ownership rule
(`exactly_owned_curve`, managed `IsExactFanIntentOwned`).

The readiness serve loop starts one run every second
(`fan_curve_loop.rs`, managed `ServiceFanCurveLoop`). A run writes only
while all of these hold: the low-power gate is clear and no lifecycle
transition is pending; Fan Stop holds no fans; the in-process fan owner is
a v4 curve record with its targets, owned and not released; the session's
startup is settled and its store is not pending; the curve is exactly owned
(the matching rule above: the tracker owns the manual fans), and the
reader's last thermal observation confirms them and confirms HyperBoost
inactive; no potential controller is named; and the
power source is not battery. The confirmed fans and HyperBoost come from
that retained observation, as managed's retained confirmed state does, not
from the publication, which drops them 5 s after its read while a client
subscribes; each step reads firmware again under its own admission. It
samples both temperatures outside the operation gate, bounded to 2 s, and
decides safety on the raw sample: a missing CPU reading, a missing GPU
reading without power-down evidence, CPU at or above 95 C or GPU at or
above 87 C forces both fans to 5400 RPM with managed's fail-safe message. Otherwise the filtered sample (5 s smoothing, 3 C falling
deadband) selects the targets the saved curve gives, resolved afresh from
saved settings. Targets equal to the owner's are not rewritten; a fail-safe
maximum the fans already run still publishes its message. As managed's
`ClearLastFanCurveTargets`, the loop trusts the owner's targets only after
a step it applied: its first admitted run, and the first after any run
that was not admitted, writes even targets equal to them.

A step is an ordinary fan write (`Runtime::apply_fan_locked`): a
reconciliation of saved intent at the external classes, under the gate
taken within 500 ms, with fresh exact-device, power, session, ownership,
competing-controller, readback and durable-budget admission on every
setter. It writes one target pair over manual fans and never a state pair;
a step that would need manual entry is refused. Its journal id is a GUID
derived from a fresh trigger id (`step_id`), and its scope closes at Stop
or at its first refusal. A step is bounded by the reconciliation budget.

A step that may have been submitted without confirmation halts the loop.
Nothing is replayed, the store's fence is reconciled read-only as for every
writer, and Stop refuses while it stands. The halt ends only when another
fan write establishes an owner the loop did not make. Stop hands an owned
curve back to Automatic through the owned cleanup, at the record's own
targets and selector, and leaves the saved ManualCurve intent unchanged.
That cleanup is admitted as every owner's is; the closed step scope does
not refuse it. A confirmed low-power boundary leaves owned manual fans as
they are and reports nothing.

Deviations from managed:

- Managed hands curve fans back to Automatic when the curve stops being
  admitted, on battery included. Native has no fan recipe on battery, and
  the 0581's vendor battery path writes Balanced DC (`06/00`), a state pair
  native does not admit ([fan power-source policy](fan-power-source-policy.md)).
  On battery the loop therefore writes nothing and the fans keep their last
  curve targets. An explicit Automatic request stores its intent and writes
  nothing, and Stop keeps the owner's evidence and reports the hand-back
  unconfirmed. External power resumes the curve, and a hand-back then
  succeeds. Admitting a battery hand-back needs its own evidence review.
- A run that gets no sample within 2 s writes nothing. Once no sample has
  arrived for 10 s, the run treats the CPU as unavailable and writes the
  fail-safe maximum. Managed's source always answers.
- Unclassified external power writes nothing, as for every native
  reconciliation of saved intent.
- A change between external power classes (AC and USB-C) while the loop
  stays admitted does not make the next step rewrite equal targets. Managed
  clears its last curve targets on every classified power-source change and
  rewrites once. Whether firmware changes manual targets when the adapter
  changes is not established.
- The halt ends at any fresh owner the loop did not make, where managed
  names an explicit fan action. Besides an explicit request, that is a
  reconciliation's curve entry, which happens only where no running curve
  matches: the saved curve changed, the fans read Automatic, the owner is
  gone, was handed back or is another user's, or the drift tracker did not
  own the manual fans before the reconciliation's reading, as after a fan
  change outside OpenBlade.
- A step stopped between its two setters, by Stop for example, leaves one
  channel at the new target and its journal row unsettled. The loop halts,
  and Stop refuses to hand the fans back ("Fan submission remains
  unresolved at Stop.") until a read-only reconciliation settles the row.

Validation is offline: injected temperatures, the scripted mutation fixture
and held test clocks (`readiness_tests/fan_curve_loop.rs`). No hardware
write, installed product or attended run establishes the curve.
