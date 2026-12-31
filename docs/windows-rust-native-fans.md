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
Balanced, Performance, Silent, Battery Saver and Battery Balanced entry preserve
their admitted selectors; Performance and Silent entry include independent
intermediate mode proof. Native enters manual fans from selectors 0, 2, 3, 5 and
6 on classified external power, from 0, 2 and 5 on unclassified external power,
and from 0, 3 and 6 on battery ([Fans on battery](#fans-on-battery)).
[Fans under Silent](#fans-under-silent) records the sources for selector 5.
Managed also applies a Fixed request from Custom (4) on external power. Native
stores that request and replies that no native recipe applies it, until its
recipe, which writes the Custom levels too, is implemented. An explicit Automatic
request that leaves saved manual fan intent goes directly to the saved
preset, as managed does: that preset's 0D/02 pair
carries the Automatic fan mode, so the stored performance intent is applied in
the same pair. Without such a preset, or with a saved GPU clock effect, it keeps
the observed selector. Under Custom managed still hands manual fans back with a
fan state pair under that selector; native has no such pair on external power,
so there, with a saved GPU clock effect, neither a fan return nor a performance
request leaves those manual fans (deferred).
Owned Stop cleanup writes only under the owner's selector,
on any external class and on battery: the handback commands are the same there,
except that a Performance or Silent owner on battery returns through Balanced.
An explicit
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
exists (Custom, HyperBoost). It needs a
decoded 07/8C source to resolve the saved intent: a classified class, or
unclassified external power (source 3) with fresh Windows AC presence (see
[unclassified external power](windows-native-thermal-mutation.md#unclassified-external-power)).
Its baseline read uses the same Custom getter as every native observation, so
a Custom reply publishes the levels it read, or `null` levels for a pair this
model does not offer, such as High/High. A saved Balanced, Performance or Silent
preset that differs from the observed selector on external power writes its own
pair and closes with 50. The reply names the firmware selector
only when it differs from the owner's recorded
selector, claims the saved preset only when the readback confirms it, and
otherwise says it was not applied. HyperBoost stays refused on this path:
its reply would publish an observation outside managed read parity.

Stop closes the owner only after fresh admission. Every power-source,
suspend/resume and session notice advances the lifecycle epoch that the
owner's own capture pins, so after an unplug, an adapter change, a lock or a
resume the owner's capture refuses to start a job. A recipe already between
its setters is not stopped by a notice that changes nothing (see
[A notice inside a recipe](#a-notice-inside-a-recipe)). Stop then runs the owner's full handback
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
setters and closes with 50. Without a destination there is no external fan pair
for selector 4, so it writes nothing, and an unsupported saved Custom
keeps the fans manual and says so, as managed does.

Known gaps at Stop:

- HyperBoost restore. If firmware restores manual fans when HyperBoost ends,
  the owner was already closed at 51 while HyperBoost showed Automatic fans.
  Managed has the same exposure. Saved manual fans that an explicit HyperBoost
  exit returns are a new owned change, which Stop hands back as any other.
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

Other requests in Custom and delegated states store intent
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
power admits none. A return to Automatic that carries a saved ordinary preset
needs Windows AC throughout, as managed applies that preset through
`SetPerformanceAsync`; one that carries a battery preset on battery needs an
adapter battery reading and Windows battery. Under Windows battery a saved
Balanced or Performance override is not valid, so the return is rejected and
stores nothing. A preset that passes the check but not the class, such as a
battery preset over an external reading under Windows battery, is refused before
Prepared and writes nothing. That return still stores Automatic, so a later one
no longer leaves saved manual intent and, as in managed (`previousManual`),
carries no preset.
The reading must be in the operation's first class or another
external class whose destination is the same; battery never exchanges with an
external class. A transition that writes the
Performance state pair without carrying a saved preset, owned Stop included,
stays in its first reading's class (managed acPreset with
`EnsureThermalWritePowerAsync`), and so does every recipe under a battery
selector. A target-only change under Performance fans already manual and
Balanced have no such pin.
State-channel, state-to-target and target-channel spacing remain at least 10,
210 and 65 ms, alongside native feature settling. The readback of an entry under
Performance or Silent follows the 210 ms wait and precedes the targets, as in
managed.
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
with no setter. The row keeps the owner's recorded selector. 90 closes a
request that stopped between its setters after a reading of the fans
([Interrupted fan changes](#interrupted-fan-changes)). Numeric 6 remains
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
change the owner's own capture starts no new job; the Service cleanup admission may still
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

## A notice inside a recipe

Windows sends PBT_APMPOWERSTATUSCHANGE for a battery percentage as well as for
an unplug, and a session notice for a lock as well as for another user. Each
advances the lifecycle epoch, so work captured before it is dropped and taken
again. A recipe that has already journaled a setter (`Progress::is_intent`, or
an even fan row before its send) cannot be taken again: stopping it there leaves
an unsettled row, a fenced store and, between a fan recipe's setters, manual
fans with no owner. From that row on, `WindowsGuard` and `CleanupGuard` compare
the facts instead of the epoch (`origin_lifetime::InFlight`). Each check before
the next setter admits the recipe while:

- the low-power gate is clear;
- no suspend, no resume and no unknown power event was delivered since the
  capture. PBT_APMRESUMESUSPEND, which Windows sends when the user returns, is
  part of the resume PBT_APMRESUMEAUTOMATIC announced, however much later it
  comes. Until the gate has counted its first suspend or resume it cannot tell
  the two apart, and either one still ends the recipe;
- no power notice sampled another Windows power kind since the capture, one
  that changed and came back included.

Everything else is still read fresh at each check, as before: origin and package
trust, custody and its generation, the unlocked console session with the
captured user and logon, competing controllers, the GPU clock fence and the
deadline. `PowerFence` still reads the adapter class and Windows power before
each setter, so an unplug the sampled kind missed is decided there. A suspend or
Stop still ends the recipe before its next setter.

This covers every fan request, curve step and reconciliation, the saved fans an
explicit HyperBoost exit returns, the performance pair, Custom, both HyperBoost
recipes, and owned Stop's fan and HyperBoost handback. It also covers a battery policy or temporary-charge write between its
one setter and the readback that confirms it, because its unsettled row would
fence the same store. The battery projection that request retains therefore
stays across such notices too, as a fan request's does. Nothing else changed: a
job still starts only at the
captured epoch, and the epoch still fences keyboard Driver mode and lighting
writes, whose own owners take them again at the new epoch.

Managed's `ScopedThermalWriteBlockReason` compares no notice count for the
thermal recipes, and `ExecuteBatteryIntentAsync` none for a battery write, so it
also continues. It checks the low-power gate only as it stands,
so it writes on after a suspend and resume between two setters, and it does not
look at the lock state, so it writes on after a lock. Native stops at both. Its
HyperBoost transition also stops at a changed power source
(`TransitionWriteBlockReason`), as native does.

## Fans under Silent

On exact RZ09-0581 the native Service runs managed's Fixed and Maximum recipes
under Silent. They are Performance's recipes with selector 5:

| Observed (0D/82) | Request | Commands |
| --- | --- | --- |
| Silent, Automatic fans, external power | Fixed or Maximum | `0D/02` `[1, ch, 5, 1]` on both channels, a `0D/82` readback of both, then `0D/01` `[1, ch, rpm/100]` on both |
| Silent, manual fans, any power | Fixed or Maximum | `0D/01` on both channels alone |
| Silent, manual fans, external power | Automatic without a saved preset, or Stop | `0D/02` `[1, ch, 5, 0]` on both |

The final `0D/82` readback must show selector 5 with the requested fan mode. An
entry and a return hold their 07/8C class, and new targets over manual fans
continue on another external class, as managed `EnsureThermalWritePowerAsync`
decides. A saved preset replaces the return with its own pair. [Fans on
battery](#fans-on-battery) lists the battery rows. A manual curve enters and
steps under Silent as it does under Performance.

The support is source-reviewed. These sources are for the exact RZ09-0581:

| Fact | Source that establishes it |
| --- | --- |
| `05/01` before the targets, targets alone for a new speed, and `05/00` for the return | Synapse product 736's policy bundle, pinned by SHA-256 in [fan power-source policy](fan-power-source-policy.md) |
| The keyboard MCU accepts selector 5 with the manual flag and forwards both | MCU 1.07, handler `0x96D4` ([MCU and EC fan bridge](so6120-mcu107-ec-fan-bridge.md)) |
| The EC applies manual targets under selector 5 and clamps them to 2,000–5,400 RPM | EC 1.04, `0x15E46` and the selector 5 tables ([EC fan analysis](so6120-ec104-fan-analysis.md)) |
| `05/00`, applied and read back | the reviewed production fixture (`performance-silent-channel-1/2`) |
| The order, waits, readbacks, class pins, refusals and battery rules | managed `ProductionBatteryPort.ExecuteDynamicFanCommandsAsync`. `fan-recipe-vectors.json` records its setters, refusals and class continuations; the native tests `fan_v2_actual_dispatch_*` and `fan_silent` check the waits and readbacks |

The developer Capture tool ran `05/01`, targets at 2,000 RPM and the exact `05/00`
restore on this model on 2026-11-05 (BIOS 4.01, full-power adapter;
[Silent low-fan validation](silent-low-fan-validation.md)). It did not use this
Service. Manual fans under Silent have no physical validation through the native
Service, above 2,000 RPM, or on limited or unclassified power. On limited power
Synapse writes Balanced's selector instead. OpenBlade keeps the selected one, as
managed does under Performance and Silent, from the MCU and EC review in
[external-power performance policy](external-power-performance-policy.md).
Synapse also offers a narrower speed range under Silent (3,400–5,200 RPM). The
2,000–5,400 RPM range here is the EC's, as for the other selectors.

## Fans on battery

On RZ09-0581 the native Service runs managed's Automatic, Fixed and Maximum
recipes on battery and no curve. RZ09-0528 has no native fan backend, so its
battery recipes stay refused with the rest of its fans, although managed admits
them. No battery recipe here has been physically validated through the native
Service.

`fan_recipe::Plan` selects the commands. The host needs an 07/8C battery
reading and Windows battery, the reading's before each setter and Windows' also
after its reply.

| Observed (0D/82) | Request | Commands |
| --- | --- | --- |
| Balanced, Battery Saver or Battery Balanced, Automatic fans | Fixed or Maximum | `0D/02` `[1, ch, 0\|3\|6, 1]` on both channels, then `0D/01` `[1, ch, rpm/100]` on both |
| Those selectors, Performance or Silent, manual fans | Fixed or Maximum | `0D/01` on both channels alone |
| Balanced, Battery Saver or Battery Balanced, manual fans | Automatic | `0D/02` `[1, ch, 0\|3\|6, 0]` on both |
| Performance, Silent or Custom, manual fans | Automatic | `0D/02` `[1, ch, 0, 0]` on both |
| Any manual fans leaving saved manual intent, or Performance, Silent or Custom with Automatic fans | Automatic with the saved battery preset | that preset's own pair, `[1, ch, 3\|6, 0]` |
| Any fans OpenBlade owns | an explicit battery preset | that preset's own pair, `[1, ch, 3\|6, 0]` |
| Performance, Silent or Custom, Automatic fans | Fixed or Maximum | none: "An AC performance selector cannot enter manual fans on battery." |
| Custom, manual fans | Fixed or Maximum | none: native has no Custom fan recipe |
| any | ManualCurve | none: a curve needs external power |

The sources, all for the exact RZ09-0581:

| Commands | Source that establishes them |
| --- | --- |
| `03/00` and `06/00`, and `00/00` | the reviewed production fixture `Rz09_0581_02e0_3_01_BatteryProduction.json` (`performance-battery-saver`, `performance-battery-balanced`, `performance-balanced`) |
| `03/01` and `06/01`, each followed by the speed command | Synapse product 736's policy bundle, which keeps the fan flag for every selector and substitutes only Balanced AC with Balanced DC ([fan power-source policy](fan-power-source-policy.md), pinned by SHA-256) |
| `03/01`, targets, exact `03/00` restore, physically on battery | the developer runs in [Battery Saver low-target observations](battery-saver-low-fan-validation.md) (BIOS 4.01); not run through this Service |
| `00/01` with its targets, and `00/00` as a fan return, on battery | managed `ProductionBatteryPort.ExecuteDynamicFanCommandsAsync` alone, which sends them there. The bytes are the fixture's `fan-maximum` and `performance-balanced` entries, which name no power source. The vendor path differs: on battery it replaces Balanced AC with Balanced DC (selector 6) |
| The state-to-selector choice, the refusals and the return through Balanced | managed `ProductionBatteryPort.ExecuteDynamicFanCommandsAsync`, recorded |
| No curve | `FanControlPowerPolicy.IsAvailable` and the same policy bundle, whose battery settings hold no curve |

`06/01` and every battery write from Balanced, Performance or Silent are
source-reviewed only. `ProductionBatteryPortTests.NativeFanRecipeVectors`
records managed's setters, or its refusal, for every selector, fan mode, power
class and request into
`tools/openblade-windows-host/tests/data/fan-recipe-vectors.json`, and
`fan_recipe`'s tests replay every row. `OPENBLADE_REGENERATE_NATIVE_FAN_RECIPE_VECTORS`
regenerates it.

An unplug, a replug and the other triggers reconcile saved intent on the new
source, manual fans before the preset as managed `DeviceSubsystemOrder` orders
them:

- A saved Fixed or Maximum override keeps running: the reconciliation writes
  its targets again.
- Whenever the saved fans are manual, the reconciliation leaves the battery
  preset for the return to Automatic, whether the fans are manual now or not
  (managed `ControlCoordinator`, `latentManualPerformanceIntent`). Automatic
  fans enter under the selector they are found with, so an unplug from
  Balanced writes `00/01` and the targets, and no preset.
- From Performance, Silent or Custom with Automatic fans that unplug writes
  nothing, because no AC selector but Balanced enters manual fans on battery.
  The laptop then runs the AC preset with firmware Automatic fans, and the
  native status message says that the saved battery settings are not applied.
  Selecting Automatic fans or a battery preset ends it: either writes that
  preset's pair, and manual fans can then be entered under it. So does a
  plug-in. The line is left out while an earlier thermal write is unresolved.
  The next application switch counts the preset and the fans as changed
  outside OpenBlade, as managed does, and `reapplyChangedSettings` then
  writes the battery preset and enters the fans under it. A stay on limited
  USB-C in between changes none of that. A plug-in straight to the full
  adapter clears those marks. One that first shows an unclassified or limited
  adapter keeps them until a round of the
  [periodic adapter classification](windows-native-thermal-mutation.md#periodic-adapter-classification)
  finds the full one, as in managed; a build without that feature keeps them
  until the next application report. After a start on battery under such an AC preset the
  marks appear only with the first application switch; managed sets them at the
  start.
- An explicit battery preset over manual fans OpenBlade owns is written at
  once, in its own pair, which returns the fans to Automatic. That goes
  through the owner's return, so the journal holds a fan row under the
  request. The saved manual fans stay saved and count as changed outside
  OpenBlade until a fan request, a reapply, the Maintain policy or the next
  start enters them again, as in managed.
- `reapplyChangedSettings` applies each changed setting on its own, as
  managed's does, so it writes the preset from Automatic fans.
- A saved curve override waits on battery (`thermal_storage::curve_waits`,
  managed `ProfileAutomationState.Resolve`). The battery profile's fans apply:
  Automatic fans return with that profile's preset. The override stays saved
  and reported, and external power enters the curve again at its maximum.
- An override that ends with the source, or a profile whose fans differ, goes
  directly to the new source's preset pair and fans.

Durable records keep the linked v3 contract and its progress numbers. A record
on battery carries source 1 with selector 0, 3 or 6, or selector 2 or 5 for new
targets over manual fans. Both readers (`fan_history.rs` and
`WindowsNativeFanHistory.cs`) refuse source 1 on a curve record, with Custom
levels or with another selector, and `fan-history-v3-battery-source.json`
(`NativeFanBatteryHistoryTests`, regenerated with
`OPENBLADE_REGENERATE_NATIVE_FAN_HISTORY_BATTERY`) pins both. A Service from
before this grammar refuses such a row without deleting it. A submission that
stays unconfirmed is fenced after a restart exactly as on external power, and
nothing is replayed.

Low power writes nothing to manual fans, as in managed. Stop hands an owned
battery entry back under the owner's selector, and an owned curve with its
recorded targets. A curve entered under Performance or Silent and left on battery
returns through Balanced.

Deviations from managed:

- Every battery recipe reads 07/8C before each setter and needs the adapter
  and Windows to agree on battery. Managed admits fan commands on Windows
  battery without a reading. A battery preset that an Automatic request
  carries over an external reading is refused; managed writes it.
- A change between battery and external power stops every recipe before its
  next setter. Managed continues one from Balanced and a target-only change
  under Performance, Silent or Custom. A stop before the first setter leaves
  nothing behind. A stop after it leaves the row unsettled until a reading
  settles it ([Interrupted fan changes](#interrupted-fan-changes)).
- New targets over manual fans under Custom are refused; managed writes the
  target pair.
- An explicit battery preset over fans that an earlier Service process left
  owned is stored and writes nothing, as every fan command is then refused.
- While manual fans are saved, `reapplyChangedSettings` and the Maintain
  policy write no preset over OpenBlade's open fan record, also when another
  program already returned those fans to Automatic. The reapply then asks for
  Automatic fans, and the policy pauses. Managed keeps no such record and
  writes the preset. An explicit preset or fan request closes it.
- Over that open record, a change to limited USB-C closes the record and
  writes nothing else. When another program had set exactly the battery preset
  that was waiting, with Automatic fans, the laptop stays on that preset and
  nothing counts as changed. The next application switch, the Maintain policy
  or an unplug applies the saved settings. Managed writes the USB-C preset at
  the connection.
- On external power, a reconciliation of saved manual fans that finds
  Automatic fans writes the external preset first and then enters the fans, so
  a replug writes the preset before the curve. Managed enters the fans first
  and leaves the preset for the return to Automatic. Native writes that
  preset's setters as well: two, or four for Custom. It keeps this order
  because it has no reviewed manual state pair for Custom, from which the
  fans could not be entered otherwise.
- Stop hands back only under the selector the owner recorded. If firmware
  changed the selector of manual fans, Stop writes nothing and keeps the
  owner's evidence, as on external power.

## Manual fans under a battery selector

Synapse can leave selector 3 (Battery Saver) or 6 (Battery Balanced) with the
manual flag set. On battery and on a charger OpenBlade can read, native returns
those fans to Automatic under the selector they hold, or through a saved
destination ([Apply on fan handback](windows-native-thermal-mutation.md#apply-on-fan-handback)).

On unclassified external power (an unread or rejected charger) nothing may
select a battery preset, so a saved one is not applied there and a request for
Fixed or Maximum fans gets managed's refusal
(`BATTERY_SELECTOR_MANUAL_UNCLASSIFIED`). A return to Automatic repeats the
selector firmware reports, as managed does since #1109
(`ProductionBatteryPort.ExecuteDynamicFanCommandsAsync`,
`unclassifiedBatteryHandback`). It serves an Automatic request, a clear of fans
OpenBlade owns and owned Stop:

1. The adapter query and Windows AC presence admit each setter, as for every
   fan command there. The class stays the first reading's; managed skips that
   check before its first command.
2. Both channels are read again (`0D/82`) right before the setter. Both must
   keep the selector, a channel already written must read Automatic, and one
   not written yet manual. Firmware can keep one manual flag for both channels,
   so after the first setter the second channel may read Automatic too. Its
   setter is sent all the same (`fan_recipe::return_stage_holds`, managed
   `RequireOwnedStopReleaseStageAsync`).
3. One `0D/02` `[1, ch, 3|6, 0]` is sent. After both, the final pair must read
   the selector with Automatic fans.

A stage that moved before the first setter sends nothing. The row closes as
known not submitted (6), and the reply says that the performance mode or the
fans changed and asks for Automatic again. After the first setter the row stays
unsettled until a reading finds both fans Automatic, as for every stop there. An
owned Stop that finds another selector writes nothing and keeps the owner's
record.

One difference is kept on purpose. When another program left the manual fans
and an ordinary override such as Silent is saved, managed's Automatic request
writes that override's preset, because it goes by the fan mode it observed.
Native applies a saved preset only when the request leaves manual fans saved in
OpenBlade. It returns these fans under the selector firmware reports, and the
reply names the performance setting it did not apply.

The reads and the setter are separate HID exchanges, so a selector that another
program writes between them is still overwritten.

The rereads take four transaction IDs, reserved before the first row. A pool
without them writes nothing. The journal does not name them, as it names no
other read-only observation (see the notes in `transaction_seed.rs`). The row
has mode 0, selector 3 or 6, source 3 and no `cleanup` or `custom`. Both
readers admit it, `fan-history-v3-battery-source.json` pins it, and a Service
from before this grammar refuses it without deleting it.

RZ09-0581 rereads only here. Managed also rereads before a return under a
battery selector on every power source, but only on source-reviewed laptops
without fan ranges for each preset
(`ExperimentalBladePort.RequirePresetRangedFanStateAsync`). Native has no fan
backend for those laptops. Managed's Battery Saver Fan Stop release rereads on
every source too; native Fan Stop hands back through its guardian instead.

`fan-recipe-vectors.json` records managed's setters, refusals and rereads, and
`fan_recipe`'s tests replay every row. The return has not been physically
validated through the native Service.

## Interrupted fan changes

A suspend, a lock, a power change, a canceled request or a timeout can stop a fan
change between its setters ([A notice inside a recipe](#a-notice-inside-a-recipe)
says what cannot). Its journal row stays open, and an open row
refuses every later performance, fan and battery write. The Service settles the
row by reading (`fan_settlement.rs`). It sends no setter to find out, and it
repeats none.

A look reads both fans twice, 210 ms apart: `0D/82` for each, and `0D/87` for
the two levels when both fans report Custom. It reads no `07/8C`, so it runs on
battery and on every charger. Both readings must agree.

| Last row | Both fans read | Result |
| --- | --- | --- |
| Any, once a setter or a hand-back began | Automatic, under one known mode, with readable levels under Custom | Closed. OpenBlade owns no fans, and an earlier owner ends too |
| Acknowledged setter of a change to manual fans | Manual, under the change's mode | Closed. OpenBlade owns the fans |
| Anything else | | Open, with a message that says what was read |

Automatic closes a row whatever the last setter did, as managed's
`ExactFanControlOwnership.ObserveTopology` ends ownership on any confirmed
Automatic. Manual fans are owned only after a setter of that change was
acknowledged; the reading alone proves no owner.

These states need a write, or better evidence, to settle, so the row stays open:

- manual fans after a setter without its acknowledgement;
- manual fans after a return to Automatic began, a hand-back that stopped before
  its first setter included;
- two fans that differ, as when firmware keeps a flag for each fan;
- manual fans under a mode the change does not name;
- manual fans after a look met another Razer controller, which may have set them
  itself. This holds for the rest of the process, also once that controller has
  exited. Incomplete controller detection only delays the look, and a controller
  that comes and goes between two looks is not seen;
- fans that do not answer, or answer twice differently, and a store whose last
  write is in doubt.

An owner found this way hands back at Stop and gives way to the next request
like any other. If the change stopped before its last setter, its speeds are not
known to run: the curve loop does not step it, and the thermal convergence check
does not take it for the saved setting. Nothing applies the saved speeds by
itself, except a reconciliation that was already waiting, which runs in the same
tick, and Maintain desired state where the user enabled it.

A step of the curve loop stays halted after this, whichever setter it stopped at
([Manual fan curve](#manual-fan-curve-service-fan-curve-v1)).

The Service looks at once, then when its lifecycle epoch moves (a resume, a power
change, an unlock) or after 15 seconds, managed's periodic observation interval.
In low power, while another operation runs, or while unanswered thermal reads
[pause](windows-rust-development-service.md#phase-10n-ownership-binding), it
reads nothing. A look that got no reply starts no such pause; the next one waits
15, 30, 60, 120, 240 and then 300 s. One admission
covers a look: the same user, device custody and generation as the interrupted
change, and no competing controller. It is checked before each exchange and again
before the row. If a notice arrives in between, nothing is written or reported,
and the next look starts over. Without the same user, saved settings, custody
and generation no look follows, and the row stays open until the Service ends.

`controlsOffReason` stays empty until a look has left the row open, or no look
can follow. Then it says that a change is unconfirmed, until a later look closes
the row ([package epochs](windows-native-package-epochs.md)).

Stop looks once before it refuses with "Fan submission remains unresolved at
Stop.", and then hands back what it proved. It looks once more when its own
hand-back stops after a setter. Both use the Service's cleanup admission, which
needs no signed-in user.

The row has progress 90 and repeats the open row, plus
`"reconciled":{"of":11,"observed":[[0,1],[0,1]]}`: the progress it closes, and
each fan's selector and manual flag. Whether OpenBlade owns the fans follows from
those values and the record, and both readers derive it (`FanRecord::reconciles`,
`WindowsNativeFanHistory.Reconciles`). A row that proves nothing is refused, and
so is any later row that its result does not allow. A reader from before this
row refuses the history without deleting it. `thermal-reconcile-v1.json` pins the
accepted and refused histories for both readers.

Only the process that wrote the open row settles it. After a restart the row
stays open and the Service stays recovery-only.

### Interrupted performance and charge limit changes

A performance, HyperBoost or charge limit change can stop between its setters
too, and the same look settles its row, at the same times and under the same
admission. It reads both fans twice for a mode, and the charge policy (`07/92`)
twice, 250 ms apart, for a limit. It sends no setter.

| Last row | The laptop reports | Result |
| --- | --- | --- |
| Performance, or a setter of the restore before a battery preset | The new mode or the earlier one, with Automatic fans. Custom needs both levels, unless the change left Custom | Closed |
| The restore before a battery preset, once both of its setters may have been sent | The Balanced it writes, with Automatic fans | Closed. OpenBlade no longer owns HyperBoost. The next power change or request applies its mode |
| HyperBoost, both setters acknowledged | HyperBoost, no other Razer controller was met, and no reading since the first setter showed another mode | Closed. OpenBlade owns it, so its exits apply |
| HyperBoost, both setters acknowledged | HyperBoost, but another Razer controller was met or a reading since the first setter showed another mode | Closed. OpenBlade does not own it: it leaves HyperBoost on, and the user can turn it off |
| HyperBoost, a setter without an acknowledgement | HyperBoost | Open until HyperBoost is off |
| HyperBoost | The earlier mode | Closed. OpenBlade owns none |
| Exit from HyperBoost | The new mode, or HyperBoost still on | Closed. The ownership ends, or stays |
| Charge limit or battery protection | The new policy | Closed, and handled as a confirmed change |
| Charge limit or battery protection | The earlier policy | Closed. Nothing changed |
| Any of these | Anything else, or no reliable reading | Open, with a message that says what was read |

A mode that a look reads as OpenBlade's own counts as one a change confirmed: it
is no change outside OpenBlade, and HyperBoost is left at Stop, a suspend, an
unplug and a display-off with the same setters and rows. Readings from before the
first setter of a HyperBoost entry say nothing about it. One after it that shows
another mode does: the HyperBoost found later may be somebody else's. The mode is
known then and only its owner is not, so the row closes together with an unsent
HyperBoost request (rows 0 and 6) that ends the ownership it names. The three
rows are one append, so no crash leaves the first one alone
(`Storage::reconcile_unowned`). No exit of OpenBlade's touches that HyperBoost,
in this process or a later one. Two fans that differ are not another mode.
`Tracker::submit_entry` starts this at the journaled intent of the setter. The
entry's own last read, a status reading and either reading of a look count.

The laptop can report the earlier charge limit for up to two seconds after a
setter that landed, and the change's own confirmation reads on for 2.25 s. A look
closes the row on the earlier policy only when that time has passed since the
setter can last have been sent. Until then it concludes and reports nothing, and
the next look comes when the time is over. The new policy counts at once. A
change of the mode or the fans has no such time: its confirmation believes its
first reading, which for a fan state comes 210 ms after the setter, and the two
readings of a look are that far apart.

Managed's `PendingWriteConfirmationTracker` releases such a change on any
reading and calls a third value an external change. Here a third value may be the
change half made, so the row stays open. The periodic battery reading still
reports it as a change outside OpenBlade. That reading never closes a row.

When the Service's own exit from HyperBoost turns out complete, the saved
settings are applied next, as after a confirmed exit.

The row has progress 90 as well. For a limit, `observed` holds the policy of each
reading and a zero: `[[198,0],[198,0]]`. Every change reserves the space of this
row before its first one, an exit from HyperBoost included.

These are not settled this way:

- Temporary full charge. One found on would need an owner for its automatic
  cancel, so its row stays open until the Service ends.
- GPU clock offsets, the laptop controls and the keyboard's Driver mode. They
  keep their own records and settle those by reading already.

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

While a step's prereads (the performance mode, the adapter power) get no
reply, the next steps wait 1, 2, 4, 8 and then 15 s (`step_spacing.rs`). Each
unanswered request spends a transaction ID until the Service restarts, and a
step every second would use them up within minutes. A device that answers
nothing leaves the curve about an hour. An answered performance read ends that
wait at once, a session, power or suspend notice lets the next step through,
and a user's request and Stop never wait. A wait for the adapter query alone
ends with the next answered step. The runs still sample every second, so the
fail-safe maximum is at most 15 s late once the device answers again. While it
is silent it could not take that write either.

A step that may have been submitted without confirmation halts the loop.
Nothing is replayed, the store's fence is reconciled read-only as for every
writer, and Stop refuses while it stands. The halt ends only when another
fan write establishes an owner the loop did not make; a reading that settles
the step does not end it. Stop hands an owned
curve back to Automatic through the owned cleanup, at the record's own
targets and selector, and leaves the saved ManualCurve intent unchanged.
That cleanup is admitted as every owner's is; the closed step scope does
not refuse it. A confirmed low-power boundary leaves owned manual fans as
they are and reports nothing.

### Room for the fans' return

While the active journal owns manual fans it cannot roll, so 64 KiB of it
(`RETURN_RESERVE`) is for a return to Automatic and Stop's handback alone. A
return writes at most ten rows and Stop's handback six; a curve's take some 12 KB
together. The rule reads the journal, so it holds for every writer and after a
restart:

- A curve step, an explicit manual change, a battery change and a temporary
  charge turned on or off keep that space free beside all they reserve
  themselves. One that would use it is refused before its first row, and the
  reply says to set the fans to Automatic first.
- Manual fans taken from Automatic find that space or roll the journal first.
  Beside a live temporary full charge the journal cannot roll, so they are
  refused without it, and the reply says to unplug.
- Beside an owned HyperBoost entry its own 64 KiB (`EXIT_RESERVE`) come on top.
- A return and the cancel an unplug owes are not held to it. The cancel uses only
  what its enable reserved.
- A performance mode over held fans is stored without a row, and HyperBoost is
  refused, so neither needs the rule.

An explicit fan request that has no room over held fans is refused before it is
saved, so the saved fans and the running ones still agree. That includes
Automatic, once some thirty returns refused for another reason have used the
64 KiB up. Stop's rows are never used, so stopping the Service still returns the
fans.

A curve step without room is not retried. The temperature may still rise, so the
loop runs no further step and returns the fans to Automatic, for the first time in
the same run, under a step's admission. It does the same when a reconciliation's
change of the saved fans has no room, since nothing follows the curve then. The
saved fan settings stay, and the return carries the saved performance mode, as
every return does: a mode chosen over held fans waits for it.

An unplug near the end of the segment is such a change where the battery profile
saves a fixed speed or Maximum. The loop then returns the fans on battery too, and
a confirmed return owes the unplug's reconciliation again. Nothing is held any
more, so the record rolls and the battery setting applies a moment later. The
Automatic fans in between have that one reason; with room the change is direct.
Below the loop's own limit (see the last point) it does not try, and the status
says to set the fans to Automatic.

- An attempt that is known to have sent nothing is made again 1, 2, 5, 10 and then
  every 30 seconds after it ended, for as long as the same owner holds the fans.
  Each one has an admission of its own. A run that finds the gate busy is no
  attempt, and the next second tries again.
- Beside a controller, in sleep or while another change is still owed, the loop
  waits, and goes on when the curve would be admitted again. At an unknown or
  unclassified power source it does try; such an attempt reads the adapter, sends
  nothing and leaves no row, so it is made again every 30 seconds.
- A performance mode changed outside OpenBlade is not written over. Those attempts
  leave no row either, so they end after 40, some 18 minutes. Fans changed outside
  OpenBlade admit no attempt at all. The status names the reason in both cases
  and promises no other try.
- An attempt that may have been submitted is not made again. A look at the fans
  settles it.
- An attempt refused after its first row leaves two rows. The loop stops while half
  of the 64 KiB is left, 35 to 41 attempts and 17 to 20 minutes later in the tests.
  One more return and Stop's handback fit in that half: 16 rows of at most 2 KB.
  So Automatic, an unplug and Stop still return the fans.
- The first attempt may start below that half, where only a user's own refused
  returns lead. It needs two rows for itself and 16 of the held row's size for the
  return and Stop after it, some 22 KB with a short curve. With less it is not made.

Until the first attempt that succeeds the fans keep the speed of the last step,
whatever the temperature. Attempts start about 0, 1, 3, 8, 18, 48 and 78 seconds
after the refused step, later by what each attempt took (12 seconds at most) and by
up to 1.5 seconds for the loop's own run and the gate.

The status leads with what happened: the fans are back on Automatic, they are not
back yet and OpenBlade tries again, something outside OpenBlade was changed so it
leaves them, they could not be returned and keep a fixed speed, or the return is not
confirmed. The next step it names is the same each time: set the fans to Automatic,
and restart the laptop if that does not return them. An unconfirmed return names the
restart alone, since no other command is sent then. The halt ends at the next fan change, which
rolls the journal first once the fans are back.

A status never says "Thermal settings read." to the curve's user beside a refused
or halted curve. A step refused for another reason is tried again every second,
and until one applies the status leads with that reason.

Deviations from managed:

- Managed keeps no durable change record, so it refuses no step for room. It
  hands a curve back only once the curve itself is unavailable by capability,
  power source or performance mode (`NeedsUnavailableOwnedFanHandback`), and
  tries again on every later run, without an end. Native's attempts leave rows, so
  they wait longer each time and end. Native's hand-back is the same write
  (`RestoreOwnedAutomaticFansCoreAsync`), but with the saved performance mode
  where managed keeps the selector the fans run and applies the mode later.
- Managed's loop hands curve fans back to Automatic itself when the curve
  stops being admitted, on battery included. Native's loop leaves that to the
  power-source reconciliation, an explicit Automatic request or Stop
  ([Fans on battery](#fans-on-battery)), except for a curve without room. Until that reconciliation has
  written, the fans keep their last curve targets.
- A run that gets no sample within 2 s writes nothing. Once no sample has
  arrived for 10 s, the run treats the CPU as unavailable and writes the
  fail-safe maximum. Managed's source always answers.
- After a step whose prereads failed, managed tries once more 5 s later
  (`ThermalPreWriteRetryDelay`) and then drops its fan ownership, so its
  curve and fail-safe stay stopped until the fans are applied again. Native
  keeps the owner and keeps trying at the waits above, so they come back by
  themselves.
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
  channel at the new target and its journal row unsettled. The loop halts.
  Where the sent setter was acknowledged, a reading makes OpenBlade the owner
  again ([Interrupted fan changes](#interrupted-fan-changes)). The fans then
  keep the speeds they have, and no step follows, until a fan request or a
  power change enters the curve again.
- The same holds for a step that stopped after both setters, before a reading
  confirmed them. OpenBlade then owns the exact speeds it sent, so a
  reconciliation finds the curve running and does not enter it again.
- While the halt holds, every status carries managed's sentence, "Automatic
  fan-curve maintenance will not replay the target write until an explicit fan
  action establishes fresh ownership." Managed says it once, and also lists
  Fans as changed until that action. Native lists no change, because the fans
  run OpenBlade's own speeds.

Validation is offline: injected temperatures, the scripted mutation fixture
and held test clocks (`readiness_tests/fan_curve_loop.rs`). No hardware
write, installed product or attended run establishes the curve.
