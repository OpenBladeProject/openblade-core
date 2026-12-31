# Windows Rust development service

The development host serves synthetic status over a local Windows named pipe. The existing WinUI `ServiceClient` can connect by name through its existing constructor. The tool is a standalone Cargo workspace outside the product's Rust dependency graph and publish inputs. The installed C# service remains the hardware owner.

For the feature-gated native SCM lifecycle and the LocalSystem managed client, use the [Phase 5j disposable Windows VM runbook](windows-rust-phase5j-vm.md) under separate VM authorization.

## Package the ordinary fixture roles offline

With PowerShell 7.4 or later, give the development script the directory
containing the two ordinary executables pinned by the Phase 7e signed scratch
Setup test. The pins at the Phase 9a base identify artifact revision
`41a3237e81188ed0780e89a2ca2d170da7d61db0`. Use the ordinary pair from that
build. The separately built simulated GPU-close Agent and VM SCM host have
different bytes and are outside this package.

```powershell
$candidate = './build/development-deployment/RustFixtureCandidate.ps1'
$receipt = & $candidate -FixtureDirectory $ordinaryRoles -Package ./rust-fixture-candidate.zip
& $candidate @receipt
```

Run the opt-in package and production-boundary checks against that same pair
with `./tests/Build.Tests/Test-RustFixtureCandidate.ps1 -FixtureDirectory $ordinaryRoles`.

The ZIP has exactly two native x64 executables, a fixture manifest, and its
P-256 signature. The script generates a fresh in-memory key for each package
and returns the public key and complete ZIP SHA-256 in the receipt. Keep the
receipt separately through a trusted local path for later verification.
Verification checks the full ZIP against that receipt, then checks the exact
entry inventory, signature, reviewed per-role hashes, and native PE headers.
The key authenticates this fixture package relative to the receipt. The
manifest declares `installable: false` and carries no release or Setup identity.

| Candidate role | Fixture executable | Installed compatibility target |
| --- | --- | --- |
| Service | `openblade-windows-host.exe` | `OpenBlade.Service.exe` at the existing automatic LocalSystem SCM service `OpenBlade`, with no fixture arguments |
| Session Agent | `openblade-rust-session-agent.exe` | `OpenBlade.SessionAgent.exe` at the existing `OpenBlade Session Agent` least-privilege logon task, with the install directory as its working directory and no fixture arguments |

The installed targets describe a future compatibility gate. The current
Service fixture uses private foreground startup, the SCM executable is gated
to the disposable VM fixture, and the current Agent requires private fixture
startup. A separately reviewed native pair must support the installed entry
points and existing IPC contracts before changing payload admission. That
work needs protected staging and independent installed hash, image path,
PID, account, and session readback, followed by typed Service and Session
Agent readiness tied to those processes. Verify stop, restart, sign-in,
and rollback to the previous bytes and registrations before admitting an
installed cutover. Production Publish and Setup continue to use the managed
roles and their dependency and runtime files.

## Compile the installed Session Agent launch boundary

The Windows host workspace also exposes the standalone
`openblade-windows-agent-candidate` binary behind
`native-agent-entry-compile-check`. It accepts the managed sign-in action
with no arguments and requires independent evidence for the installed image,
authorized interactive logon, and managed endpoint ownership. Those bindings
are absent, so startup fails closed. The development
`openblade-rust-session-agent` binary still requires an explicit fixture
command when the candidate feature is enabled. It builds only with the
`session-test-support` feature, which also selects the platform crate's
synthetic display, GPU and foreground suppliers.

The two installed-role candidates are compile-only. Their binary entry points
have separate module trees from the fixture roles. Neither is a Setup payload.

### Read-only Service status binding

After the other adapter checks pass, the candidate lease must start its
retained Service watcher and obtain a fresh initial subscription snapshot.
The separate one-shot client uses the shared Service v95
`GetStatus` request and response on the local `OpenBlade.Service.v2` endpoint.
The exchange is limited to a 64 KiB frame and a two-second deadline, including
connection establishment. Only listener absence or a busy pipe is retried
before submission. Cancellation or failure closes the attempt and a subsequent
read starts with a new request ID. The lease rejects an initial snapshot
retained for two seconds or more. Service revision is scoped to the producer,
so receipt time is used for freshness.

The client requires independently admitted, still-live installed Service
process evidence and checks its PID and session zero on the connected handle
before sending, after the response, and before delivering each event on the
retained connection. The proof provider and installed lease remain unwired.
Status fields retain the producer's meaning, including inactive or unsupported
states. Feature records are preserved for future consumers.

The native watcher sends a fresh v95 `SubscribeStatus` request on each
connection and delivers an open marker only after a successful correlated
response with a snapshot. It reads subsequent typed `statusEvent` frames in
wire order. A new open always establishes a new baseline, including after a
producer restart with a lower revision. The Service can suppress unchanged or
live-reading-only publications and rotate an idle subscription after its
15-minute lease. The client applies the two-second budget to opening and
validating the initial response. Event reads have the same frame size bound
and can wait for data or cancellation while idle.

After a transport disconnect the watcher drops the old connection and reopens
immediately. Failed opens emit a reconnect marker with no snapshot, and retry
delays double from 250 ms up to five seconds. A verified open resets the delay.
Malformed protocol frames and failed peer proof end the watcher. Cancellation
releases the owned connection, including during a partial frame. The Rust
watcher delivers updates directly to one consumer. The managed shared fan-out
and its per-consumer coalescing remain in the managed Agent.

Managed Agent call sites use the following Service operations:

- `GetStatus` supplies the cached status used by `Blade18FnActionExecutor` and
  `SpecialKeyActionExecutor`.
- `SubscribeStatus` supplies an initial correlated snapshot and subsequent
  `statusEvent` frames. `SharedServiceStatusFeed` fans out the latest update
  to display, power mode, lighting, mute and THX consumers. Input and LampArray
  observation also consume status. The managed client immediately attempts to
  reopen after a dropped stream, then publishes reconnecting on a retryable open
  failure and backs off from 250 ms to five seconds. Consumers invalidate
  actionable state during reconnect. Function-row interception requires fresh
  confirmed Driver-mode metadata.
- `ObserveState` refreshes confirmed performance after a failed shortcut in
  `ServiceReactiveLightingLoop`. It requests no live-reading sensors and has
  its own five-second cancellation window. It is distinct from cached status.
- The remaining typed requests report application context and power transitions,
  manage native brightness usage and keyboard brightness steps, apply one-shot
  laptop controls and performance shortcuts/previews, and drive lighting
  overrides, pulses, rendered frames, suppression, and the playback mute
  indicator.

The managed server's protocol-51 compatibility path is limited to cached
`GetStatus` and `SubscribeStatus` with a read-only projection. The native
Agent status binding requires v95, matching the ordinary managed Agent. The
installed Service candidate has a v95 `SubscribeStatus` handler behind the
existing listener admission. It returns a correlated failure when the
publication feed is unavailable. The startup probe
still requires the exact self-issued `GetStatus` exchange.

The Agent candidate also has a one-shot v95 `ObserveState` client for
performance shortcut readback. Its request matches
`ObserveStateAsync(LiveReadingSensors.None)`. The Service candidate requires
an active caller and a fresh performance read from a separate admitted port.
The installed metadata observer has no firmware read port, so it returns a
correlated refusal. Optional live sensor selections also receive a refusal.
The Agent requires a Service generation admitted for fresh observation. The
v95 status envelope alone carries no proof of a fresh firmware read. The
Agent also checks verified device state, control access, power classification,
observation state, Fan Stop ownership and unresolved performance writes.

The private `firmware-performance-compile-check` adapter implements the
reviewed RZ09-0581 thermal getter. It reuses the exact registry and HID
selection, then verifies the retained overlapped handle as
`1532:02E0`, usage `0001:0002`, with a 91-byte feature report. HID
`SET_FEATURE` submits the `0D/82` getter for each of the two channels.
After the managed 30 ms settling interval, HID `GET_FEATURE` reads the
corresponding reply. Both replies must pass report ID, length, checksum,
transaction, command, status and channel validation and agree on one reviewed
thermal state. The installed mailbox read path also decodes ordinary manual,
battery and HyperBoost selectors. Custom reads use the shared typed `0D/87`
codec: CPU `01 01 00`, then GPU `01 02 00`, with distinct transaction IDs.
Both three-byte responses must confirm their selector and a stored level: CPU
Low to Boost or 4 (Synapse's own CPU overclock), GPU Low to High. Anything else
rejects the observation. Synapse can leave a pair that RZ09-0581 does not offer
(CPU above High, or High/High). The read then still confirms Custom and its fan
mode, with Automatic and with manual fans, and publishes `null` levels; it
never carries earlier levels into that result. RPM, targets,
GPU offsets and live sensors remain unobserved. The same feature compiles the
[functional discovery](windows-native-model-contracts.md#finding-the-control-collection)
of the source-reviewed models and
[their ordinary read](windows-native-model-contracts.md#reading-the-other-models),
which only the installed read source calls (`service-mailbox-observation-v1`).

The legacy guarded adapter retains its full-adapter and active-session
requirements. The installed mailbox reader instead uses the existing typed
read custody, independently of write capabilities, power resolution or a
nonzero UI session. Both recheck their applicable identity/custody proof before
traffic and publication. The allocator reserves pairs across leases in the
process, stopping after 127 reservations without wrapping. Standard reads use
one pair; Custom reserves a second pair only after its selectors agree.
At most 63 complete Custom observations fit, and cancellation can burn a
reservation. Exhaustion submits no further command and cannot renew the
retained timestamp; presentation expires at five seconds. Sustained reads
remain a required full-backend item.

Phase 10m runs the getter on one owned OS thread per accepted observation.
Discovery, open, ConfigMgr registration, same-handle verification, submission,
completion polling, cancellation, and callback drain all run on that thread.
The Service refuses concurrent observations without queueing them. It releases
the status-source lock before waiting, so GetStatus and subscription refresh
can proceed. The request deadline or disconnect revokes delivery. The worker
rechecks authority and rejects a reply that completes after its deadline.

The managed getter invokes GPU after successful CPU decoding without a gap
cancellation check. Its shared gate can return QueuedCanceled without a native
submission or port poison; a claimed Canceled result poisons the port even if
the inner session remains Healthy. The native worker owns an entire claimed
observation and its private Reader, with no component queue or reusable port
exposed to callers. GPU invocation performs fresh pre-submit admission; any
canceled claimed observation seals that Reader and retires it before returning.
A concurrent observation cannot submit. Incomplete reads publish no levels.

The worker releases its process-wide fence only after terminal I/O, callback
drain, and handle closure. A blocked call retains the lease and fence even
when the caller has returned. Shutdown stops admission and requests cancellation.
A successful drain joins the worker and confirms cleanup. If the shutdown
budget expires, the Service can report only that cancellation was requested
and retirement is unconfirmed. An explicit cleanup failure retains the
resources and quarantines the native slot until process exit.

The typed result can populate a fresh v95 reply only with independently
verified status guards for the same live authority epoch. The installed read
projection carries the complete decoded preset/fan state,
HyperBoost observation and nullable Custom settings in the existing v95 schema.
Accepted levels use numeric CPU/GPU values and maximumFans=false; the manual
selector does not imply that separate setting. Retained ordinary status has no
fresh-read witness.
The installed loaded-generation and sole-owner proofs are still unavailable.
The metadata observer therefore continues to refuse firmware observation.
Offline fixtures block native-call substitutes and feed the pinned report
shape through the real reader and in-memory candidate dispatcher.

#### Keyboard Driver mode (read-only)

A Service built with `service-keyboard-driver-mode-read-v1` also reports the
RZ09-0581 keyboard device mode as managed `keyboardDriverModeActive`. The
feature implies `service-mailbox-observation-v1` and adds the capability marker
`service-keyboard-driver-mode-read-v1`. Both package readers refuse the feature
and the marker by name, so no admitted image sends the query. The transaction
pool that blocked it is now reclaimed (see below); admitting the feature is a
separate decision. A build without the feature sends no `00/84` query and publishes no `keyboardDriverModeActive`
member, as before.

The read sends only the reviewed `00/84:0000` query from the exact-device
semantic admission (`Rz09_0581_02e0_3_01_LightingSemanticAdmission.json`,
`deviceMode`). The reviewed `00/04` setters exist only behind the protocol
crate's `device-mode-setters` feature, which only the ownership feature below
enables, and in its tests. `RazerReport::create` and `encode_report` remain public encoders, so
this is not a type guarantee. The host's `device_mode_guard_tests` are a
textual allowlist over non-test source in the Service's crates: they fail on a
file other than the codec and the write recipe that names the setter, a file
other than the owner that builds a Driver-mode job, a file that renames an
encoder on import, or a change in the count
of encoder calls. They do not see an encoder reached through a glob import or a
macro. The read alone never acquires, maintains or releases Driver mode; see
the ownership section below.

The value is the confirmed firmware mode, not ownership, matching managed
status: `true` for a `0300` reply, `false` for `0000`, and `null` when the reply
is missing, fails validation or names another mode. A status for an unverified
device is `null`. Managed reads once at startup and then every 15 seconds. The
native Service adds no loop: the query follows the thermal getter in the same
serialized, freshly admitted read job, once the last result is 15 seconds old.
Until then, every status of the verified device publishes the held result,
whether or not it read anything itself (`ReadSource::project_device`), as
managed's do. A result is bound to the read admission that produced it, so a
session or power notice, a suspend, lost read custody or a new device proof
makes it unknown at the next status until a new job reads it. So do a failed
read, a result that is 15 seconds old and a device that is no longer verified.
Managed has no age limit. With the ownership feature below, its step reads
again as the result ends; with special keys as well, 5 seconds before that, so
a steady mode is never withdrawn.

The query has its own one-second budget and never takes the last 500 ms of the
job, which leave time for retirement and the final admission check. A failed,
unanswered or timed-out query seals that Reader like any incomplete exchange
and publishes `null` until the next interval. So does a job that was asked to
query and returned nothing, including one the worker refused to start; this
fails closed. Neither is sent again before the interval ends. A job with too
little time left sends no query and stays due.

Retirement has no deadline of its own, because the worker owns the native
resources until terminal I/O and callback drain are confirmed; this is
unchanged from the thermal read alone. A reading whose retirement ends after
the job deadline is discarded. So a stalled query whose canceled GET retires
more than about 500 ms late costs the thermal read of that job, as a stalled
thermal getter already does.

Each query reserves one more pair of transaction IDs, on a job that already
reserves one (two for Custom). It sends the first ID, and retirement frees the
unsent second. An answered ID returns to the pool once a later request with
the same command is answered, so while their exchanges are answered, read
jobs, with or without the query, keep at most one answered ID per command out
of the pool and never exhaust it at any interval (`transaction_tests`). A read
whose exchange keeps failing quarantines one ID each time: about 253 failed
reads exhaust the pool (about 173 after a start whose journal seeds the full
80 IDs, see below). That would be 8.5 minutes at the 2 s subscription poll, so
unanswered reads [pause](#phase-10n-ownership-binding) and the
pool lasts over 20 hours. Before reclamation the pool ran out after
about 15 minutes 45 seconds of one job every 15 seconds. The packaging refusal
is unchanged.

The read-only composition publishes its status feed unverified, and in the
mutation compositions a feed status verified after a mutation carries `null`,
because the mutation's own read sends no query. Only the fresh read-job status
carries a mode, so the native Agent still passes every function-row key through.
The vectors in
`tools/openblade-windows-host/tests/data/keyboard-driver-mode-vectors.json`
pin the codec and the published value against managed. Their recorder is
`ServiceControlRuntimeTests.NativeKeyboardDriverModeVectors`. Managed
`RazerReport.ValidateResponse` calls the same Rust codec, so the envelope-failure
rows compare Rust with itself; only the payload decode and the status rows are
independent managed evidence.

#### Battery and laptop-control readings

A Service built with `service-battery-policy-v1` also reads the charge policy
(`07/92`) and the temporary full charge (`07/8F`) with its own observations,
and one built with `service-one-shot-laptop-controls-v1` reads the startup
animation (`0F/98`), the function-key mode (`02/86`) and Gaming Mode
(`00/88`), as managed `ReadFullDeviceObservationAsync` does. The first read
after start, which the Service makes for itself, publishes them, so the tray's
battery and laptop controls and the Agent's function row work before any
request. They are the getters the write recipes read back with, on exact
RZ09-0581; the read sends no setter.

They follow every other query of the read job, in managed's order, share one
second, and never take the job's last 500 ms. A getter whose
exchange no longer fits is not sent and stays due. A reply that carries no
value, such as a FAILED status or a policy this model does not have, leaves its
own member unknown. The battery is known only while both of its getters are, as
in managed: this model's temporary charge changes how its policy reads. An exchange that does not complete seals the Reader, so
the getters after it wait for the next job; the thermal reading stands.

Each getter is read under every new read admission and then at most every ten
seconds while a client observes, managed's `FullObservationInterval`. With no
client, native does not read an answered getter again. Managed does while it
maintains desired state or a transition is pending: its periodic loop then reads
the full state every 15 seconds. So with no client connected, native notices a
battery change from outside, or the end of a full charge, only at the next
client's observation. A getter whose
exchange did not complete waits 10, 20, 40, 80 and 160 seconds, and after six in
a row it is not sent again until the next session, power or suspend notice or a
new device proof: each one keeps its transaction ID out of the pool. Managed
retries every ten seconds without an end. A laptop-control getter that the
[profile triggers](windows-native-thermal-mutation.md#request-driven-reconciliation)
asked shares this wait and this count: a trigger does not ask before the wait
ends, and an answer to any request ends it. An explicit request, and the
user's own profile save, always ask. Five answered getters take three
reserved pairs per job and return them, so repeated reads burn no ID.

The laptop-control values belong to the verified device: a device that is no
longer verified has none until the next read job reads them, also when a write's
own reading verifies it first. The battery is published inside `confirmedState`
and retired with it. The newest value of each battery getter is the published
one, whether a request or an observation read it, for at most 15 seconds: the
interval and the confirmed state's own retention. A reading settles no unresolved write. A pending battery
row or laptop-control record keeps its pause until its own reconciliation.

A policy or temporary charge that differs from its last reading is an external
change (`externalChanges` 2) unless OpenBlade confirmed or submitted it, and a
temporary full charge that ends ends OpenBlade's request for it without one.
See [lifecycle reconciliation](windows-native-thermal-mutation.md#lifecycle-reconciliation)
for how changes are held.

The rows in `tests/data/control-reading-native-frames.json` are the statuses a
freshly started Service publishes; the tray test
`NativeControlReadingFramesEnableTheBatteryAndLaptopControls` decodes them
and checks that each control is enabled.

#### Keyboard Driver mode ownership

A Service built with `service-keyboard-driver-mode-v1` acquires and maintains
RZ09-0581 keyboard Driver mode and restores Normal at a confirmed suspend and
at shutdown. The feature
implies `service-keyboard-driver-mode-read-v1`, `service-fan-mutation-v2` (the
fan guardian, and the fan handback the shutdown release runs before) and the protocol crate's
`device-mode-setters`, and adds the capability marker
`service-keyboard-driver-mode-v1`. It does not imply profile triggers. Both
package readers refuse the feature and the marker by name, before the read and
trigger features built with it, so no admitted image sends `00/04`. Packaging
admission also waits for the attended checks listed below.

The setters are the reviewed `00/04:0000` and `00/04:0300` of the same
semantic admission. Only the write recipe `Reader::apply_device_mode`
(`discovery/hid_lease/performance/device_mode.rs`) builds them, and only the
owner (`installed/driver_mode_owner.rs`) builds a job for it. The guard tests
allow exactly those files, and the codec, to name the setter or build a job,
and pin that only this feature enables `device-mode-setters`.

Acquire and maintain follow managed `ProductionLightingPort.MaintainDriverModeAsync`
(`src/OpenBlade.Protocol/ProductionLightingPort.cs:855-900`):

- One mutation job reads `00/84` first. A keyboard already in Driver mode is
  reported `true` with no write and no claim.
- From Normal, ownership is claimed before the setter can be submitted, as
  the durable `AcquireIntent` described below. A refusal before submission
  (managed `KnownNotApplied`) reverts the claim; any later failure keeps it.
- The job has a 2 s budget from its own start, after the lane wait. The
  setter is sent only when that budget still covers its acknowledgement and
  the readback, each charged at the baseline exchange's measured length
  (`mutation::Pace::covers`), and the claim's record write is charged too.
  Too little time is known not applied, before any claim.
- The setter's reply must correlate and echo `0300` byte for byte
  (`DeviceModeSet::acknowledge`), and an independent `00/84` readback on its
  own transaction ID must read Driver.
- A setter that may have been submitted without both confirmations is
  Indeterminate. That step publishes `null`, runs no recovery and never
  replays the write. A power or session notice that moves the lifecycle
  epoch between the acknowledgement and the readback is one way to get
  there: the capture's fence refuses the readback.
- Each later due step resolves an Indeterminate acquire read-only. One job
  under a fresh capture, with the step's journal and fan skip conditions,
  reads `00/84` and writes nothing; every checkpoint of that read checks the
  capture's epoch again. Driver means the acquire took effect: the claim it
  made before submission is kept unless a release has since ended it, and
  the read never makes one. Normal means it did not take effect or was
  undone: the claim ends, `false` is published, and the next tick acquires
  through the ordinary claim-before-write job as a new write on new IDs. An
  unreadable or fenced read stays Indeterminate and publishes `null`; one
  refused before any exchange records nothing. Each such step reads at most
  once and never writes in the same tick. Managed has no Indeterminate
  state: it publishes `null`, and its one recovery on a fresh port reads
  `00/84` and may write Driver again within the same step
  (`ServiceControlRuntime.cs:12967-13066`). Native defers that write to the
  next tick, after a confirmed read of Normal. The shutdown and low-power
  releases run as usual while the acquire is Indeterminate.
- A step that fails gets one recovery per failure streak: a fresh capture and
  read-before-write, never a replay. A confirmed mode or a lost device resets
  the latch (`ServiceControlRuntime.cs:12568-12665`).
- A step refused before any firmware command (a refused capture, admission,
  lane or activation, or a write port that failed to open) records nothing,
  spends no recovery and keeps the last confirmed status. In particular it
  never publishes `null` over the read job's result or stops the read job
  from querying.

With `service-power-observation-v1` the tick also classifies the adapter just
before the lifecycle reconciliation (see
[Periodic adapter classification](windows-native-thermal-mutation.md#periodic-adapter-classification)).

The step runs on the 500 ms origin tick after the power-source check and
before the lifecycle reconciliation, the managed step order
(`ServicePeriodicObservationLoop.cs:42-90`). It is taken under the source lock
and awaited after it is released. It is due at the first eligible tick and
then 15 seconds after the last step, managed's interval. That first tick is
the managed startup call (`ServiceStartupCoordinator.cs:85-86`) and always
reads `00/84`. After it, a step starts no job when a client's ObserveState
read job confirmed Driver under the current read admission within the
interval, since managed would read and find Driver. Subscription refreshes do
not run the read job, so otherwise a due step on a verified device runs one
mutation job that reads `00/84` first. That is the cost of the managed cadence:
while a client keeps the device verified and no client read recorded Driver
within the interval, every 15 s brings one `00/84` exchange, with a reader
stop and restart and their fresh admissions, when the keyboard is already in
Driver mode. With no ObserveState in the last 5 s the device is unverified and
a due step starts no job. A step failure continues the
loop, and only fatal admission evidence stops the Service. After a step whose
read or write got no reply, the next ones read and write nothing for 15 s, then
30 s, doubling up to 5 minutes, since each unanswered request spends a
transaction ID until the Service restarts (`step_spacing`). The status is
already unknown by then. The wait ends when any read confirms the mode, when a
thermal read is answered after one that was not, and at a session, power or
suspend notice; the next step then runs at its usual time, and if it gets no
reply either, the one after it 15 s later. The release to
Normal at a suspend and at Stop does not wait. Managed's step runs every 15 s
all the same, because its IDs start again with each session. A tick that finds a
request holding the mutation gate tries again at the next tick. A
recovery-only read lease never activates a write, so the step does not run
there at all.

The step writes nothing, and publishes nothing new, while the low-power gate is
set, while this pair's laptop-control journal row is unsettled (managed
`RequiresReconciliation`) and while a fan job or fan row is unsettled (managed
`FanStopController.BlocksOrdinaryHardware`). In the native Service the fan row
is the same per-user journal, so the fan check guards a fan job that has not
joined; the step then does not wait for the lane. Without a verified device
(`ReadSource::driver_mode_verified`, the published verification)
the step publishes `null`, sends nothing, resets the recovery latch (managed
`TryGetVerifiedDevice` false) and stays due. The verification needs no recent
thermal read: each job captures a fresh exact-device admission and the acquire
reads the mode back (00/84) before it writes, so the acquire keeps managed's
15 s cadence while no other read runs.

Write admission is a deliberate deviation from managed. Each job captures the
console user's ordinary write admission, the same candidate the lifecycle tick
uses: fresh exact-device, competing-controller, AC line, session, SID and
lifecycle-epoch checks, and the epoch refuses in low power. With nobody signed
in, with the session locked or switched, or with a competing controller
present, the step is refused before any firmware access. It keeps the last
confirmed status, consumes no recovery and runs again at the next step.
Managed maintains Driver mode with no user signed in. Native adds no
Service-scoped acquire authority for it, and the function row has no user to
serve then. A release never uses this capture; it holds the Service's own
cleanup admission below.

The step publishes through the read cadence that every fresh status projects
(`ReadSource::record_driver_mode`): a confirmed mode, or `null` after a failed
or Indeterminate step. It never edits the subscription feed, so an unchanged
status is never republished. The feed stays unverified as described above.

Ownership is durable, a deliberate deviation from managed, which keeps
`ownsDriverMode` and `driverModeReleaseUncertain` in memory
(`ProductionLightingPort.cs:68`). A restart, a crash or a handback must not
lose an owned claim or a write that may have applied unconfirmed: Setup's
handback assumes every firmware write is journaled, and a doubt must stop
writes across processes too. The record is its own file in the original
owner custody, `owner\keyboard-driver-mode.bin`
(`openblade_domain::driver_mode_history`): `Clear`, `Owned`, `AcquireIntent`
or `ReleaseIntent`, an intent's prior settled state, and the four IDs of the
job that wrote it. Only this process's own Active owner, once its write lease
has activated, replaces it, by compare-and-swap along the domain's edges
(`Store::driver_mode_record_replace`). The owner's flags are derived from the
record its ledger holds (`driver_mode_ledger`) and change only after a
replace returned `Ok`, so memory never runs ahead of the file.

- Each job that may write claims before its setter can be sent. An acquire
  whose baseline reads Normal writes an `AcquireIntent` under the custody's
  ordinary admission. A release whose baseline reads Driver writes a
  `ReleaseIntent` under its boundary's cleanup scope, Owned Stop or the
  suspend generation. A release that finds an acquire in doubt first records
  what its own baseline read, `AcquireIntent -> Owned`, so an intent never
  follows an intent. A claim that cannot be written sends no setter; a
  release then reports `Unrecorded`.
- After the job the owner settles the claim. Confirmed, an acquire becomes
  `Owned` and a release `Clear`; known not submitted, the intent reverts to
  its prior; otherwise it stays in doubt. A release settles only while its
  share still has room for one record write, and so does `Owned -> Clear`
  after a release reads Normal. Otherwise the record keeps what it holds for
  a later read to resolve.
- Before it claims, the job's pace charges a 25 ms floor for each of the
  claim's record writes, never a measured replace: a refused job writes
  nothing, so a slow sample charged there could never be replaced and would
  refuse every later claim. Once the claim has returned, the pace is checked
  again with its real time spent. When the setter, its acknowledgement and
  the readback no longer fit, no setter is sent, the claim reverts as known
  not submitted, and a release reports `Exhausted`, or `Unadmitted` when
  its admission has ended. A release's settle is charged at the longer of
  the floor and the last measured replace, which is its own claim's when it
  made one. The floor is an estimate pending an attended timing on
  RZ09-0581. The keyboard's share is unchanged.
- Any failed record write closes the record for the process, and nothing
  reopens it: after an error the file may hold the old record or the new one.
  A record that cannot be read or is refused (corrupt, another version, a
  leftover stage) closes it at load and is kept byte for byte; startup does
  not fail. After a clean end, the stage of an interrupted replace is removed
  before the load, because its setter was never sent. A closed owner runs no
  acquire, maintain or release write, and the status projects confirmed reads
  only. A settle whose custody admission is refused before anything is written
  leaves the record, and its doubt, as they are without closing it.
- An intent is resolved read-only, never replayed. An intent a later process
  loads is resolved by that process's first due step with one `00/84` read
  and no `00/04` (`resolve_indeterminate`), and that job also activates the
  write lease the record write needs. Only a process that follows a clean end
  can do that ([restart continuity](windows-native-package-epochs.md#restart-continuity));
  a recovery-only process leaves the intent. Driver records `Owned` for an acquire
  intent and the prior for a release intent; Normal records `Clear`, and any
  acquire waits for the next tick, on fresh IDs. A release doubt this process
  left is resolved from the read cadence, as below. While a release intent
  stands, every release reports `Uncertain` and sends nothing.

Setup hands an intent or an `Owned` record to managed in a schema 2 handback
record, keeps its bytes and retires the custody. Managed reads the keyboard
mode before it writes it, so an intent whose setter may have reached firmware
needs nothing more. Setup refuses an unreadable or unknown record and ignores
the stage of a replace that never finished. It refuses to install any build over
a record or its stage, because no packaged build can open the owner custody over
them. See "Keyboard Driver-mode record
in Setup" in `windows-rust-thermal-history.md`.

##### Cleanup admission

Every release and every Service fan handback at Stop holds the Service's own
cleanup admission (`thermal_mutation::Cleanup`, built by
`CleanupGuard::capture`), captured fresh for its boundary. Fan mutation
composes it for the owned-Stop handback without the keyboard owner
(`service-fan-mutation-v2`); the low-power scope needs the keyboard owner. It names no console session, SID or logon:
Windows logs every user off before a system shutdown reaches services, and a
suspend may start from the lock screen. Managed releases with nobody signed in
too: `ReleaseDriverModeCoreAsync` checks the fan guardian, a pending
reconciliation, controller presence and its detection warning, then the device
provider's `FreshLightingCleanupAdmission` (exact-device probe and owned
renderer access), and never a user (`ServiceControlRuntime.cs:13398-13520`,
`WindowsVerifiedBladeDeviceProvider.cs:398-420`). The capture first
checks the package's service artifact, whose capabilities must be exactly
those of the composition (`origin_trust::MUTATION_CAPABILITIES`), and then
authorizes once. That list ends at temporary charge, so an image with a later
marker, such as the keyboard owner's or HyperBoost's, admits no capture yet.
Each authorization checks, fresh, in this order
(`thermal_native::admit_cleanup`):

- origin and package trust in its scope's form (`CleanupScope::trust`), which
  the capture's artifact check uses too: owned-Stop trust for Stop and
  shutdown, live trust for a suspend or display-off, and either for an exit in
  flight that Stop overtakes. Stop revokes live trust before its cleanup is
  captured, so a check of that cleanup that asked for live trust could never
  pass;
- the lifecycle fence its scope pinned (`Lifecycle::fence_for`), with origin
  commitment, before and after the Windows checks.
  `CleanupScope::OwnedStop` pins the ordinary epoch, so the gate refuses it in
  low power and any later power or session notice ends the keyboard release. A
  fan or HyperBoost handback that has journaled a setter passes a notice that
  changes nothing (see "A notice inside a recipe" in
  [the fan guide](windows-rust-native-fans.md)).
  `CleanupScope::LowPower` pins its suspend generation only, as managed's
  `IsActiveForGeneration` does: a lock or unlock during the suspend leaves it
  admitted, and a resume, a DisplayOn or another suspend ends it;
- a known Windows AC line status, then fresh competing-controller absence
  (a typed denial at capture, as the console admission reports it);
- the exact original mailbox custody and generation through
  `ReadCustody::authorize_cleanup`, which names the admitted device. A fan
  handback also needs the owner's own custody generation.

Its authority is the release's `00/04:0000`, the owned fan handback, the
exit of owned HyperBoost and the standby lighting Off, and nothing else.
`Cleanup` is not a `Fresh` or a `Settle`, so no request, reconciliation,
acquire or settle permit can hold it. Exactly four permits do:
`DriverModePermit::release`, whose job writes Normal only after a fresh
`00/84` read of Driver, `FanHandbackPermit`, which journals only the owner's
cleanup stages (31, 40-43, 50 and 51) for its exact retained record and
refuses every request stage, preparation, resolution and no-op confirmation,
the owned HyperBoost exit's (`hyperboost_cleanup.rs`), which journals only
managed's Balanced restore after a fresh read of HyperBoost the journal says
native owns
([Owned HyperBoost](windows-native-thermal-mutation.md#owned-hyperboost-service-hyperboost-v1)),
and, with lighting restore, the standby lighting Off's `StandbyPermit`,
which at a suspend only writes the 03/03 brightness zero after a fresh 03/83
read and keeps no journal row
([lifecycle lighting](windows-native-lighting.md#lifecycle-lighting-slice-l4f)).
None resolves or applies saved intent. `cleanup_guard_tests.rs` fails when
another non-test file names `dyn Cleanup` or `CleanupGuard`. The lane runs
each job only through
`ReadSource::mutate_cleanup_in`, which requires the permit's admission to
equal the custody's cleanup admission of that scope, and each journal row is
written under that same scope (`ReadCustody::journal_replace_cleanup`).

The rig tests capture the real `CleanupGuard` (`cleanup_admission.rs`). They
script what the origin reads from its package, process and SCM
(`TrustedOrigin`) and what the guard reads from Windows
(`CleanupSuppliers`), and run production's trust, artifact, fence and order.
The real package, process, SCM and Windows readings, and their time inside the
Stop drain, are source-reviewed only: no owned Stop has run them on a laptop.

##### Shutdown release

At shutdown the Service releases Driver mode before the fan handback, the
managed order (`ServiceControlRuntime.cs:12925-12950`,
`ServiceControlRuntime.FanStop.cs:430-490`). The release follows
`ReleaseDriverModeCoreAsync("shutdown")` and
`TryRestoreOwnedDeviceModeCoreAsync` (`ProductionLightingPort.cs:1237-1285`):

- It joins active work first (`ReadSource::drain_active`), as the fan handback
  does.
- The managed skip reasons the native Service can observe leave the mode
  unchanged: an unsettled fan row, an unsettled journal row, and no cleanup
  admission. The journal row is read from the latest capture's store, of any
  user (`Runtime::captured`): the captures are serialized and every
  store recovers the one custody journal's last row when it opens, so that
  store has seen every row. The last covers a competing
  controller, unknown Windows power, lost origin or custody trust, low power
  and a write lease that never activated
  (`ServiceControlRuntime.cs:13399-13520`). After origin loss the release is
  refused.
- The fan handback tries the owner's own capture first, then the Service's
  cleanup admission with `FanHandbackPermit`, which runs the owner's full
  cleanup recipe with nobody signed in, and only then the settle permit
  (`Fresh::capture_settle`), which reads and appends 51 on Automatic. A job
  that registered may already have sent the owner's reserved cleanup IDs,
  its baseline read's among them, so no later admission of the same Stop
  runs the recipe again. Before row 31 the recipe is paced once against what
  is left of the source drain (`StatusSource::drain_by`: 2 s, or 2.9 s with
  the keyboard share, from the drain's start), with each cleanup job also
  bounded by its own 3 s. The drain cancels a running status observation
  first and waits for it last, and only until that deadline
  (`retire_observer`): the observer runs synchronous Windows calls on its own
  thread and holds no device handle or gate, so a call stalled in it takes no
  time from the keyboard release, the fan handback or the HyperBoost exit.
  An observer still running at the deadline fails the Stop after the
  cleanup, where it used to wait first and skip it. A mutation job is
  different: the keyboard release cancels one still running, and every job
  step checks that between its device and Windows calls, a HyperBoost
  request's pad scan included, but a single call that does not return holds
  the job thread, and the fan handback then waits for it until the drain's
  caller ends the Stop. Every exchange left is charged as `Pace` charges
  any recipe, and every row left at the shortest of the journal's
  last four appends; when they do not fit it ends with no row and no setter.
  A job that ends after 31 or
  40-43 leaves a tail that cannot be closed in the process (51 follows only
  30), so Stop reports the handback unconfirmed. A restarted Service finds
  that row unsettled and refuses; nothing settles it yet. That predates the
  low-power slice.
- A fresh `00/84` read of Driver writes `00/04:0000` once, whoever set it, as
  managed does, and requires the exact acknowledgement and an independent
  `00/84` readback of Normal, after its `ReleaseIntent` is written. A read of
  Normal ends an owned claim as a foreign change and sends no setter. An
  acquire intent read Normal is resolved `Clear`, as its read-only
  resolution is, and reported as not Driver: its setter never took effect.
- Each boundary releases at most once: the shutdown, and each suspend
  generation. A job whose measured pace could not fit the setter, its
  acknowledgement and the readback in its time sends nothing and reports
  `Exhausted`; a lane refusal before the job registered keeps the attempt.
- A release that may have submitted Normal without confirming it
  (`Submitted` or `Acknowledged`) leaves its `ReleaseIntent` on disk. It
  stops every later release, acquire and maintain write until a confirmed
  `00/84` read under the current read admission, by a job that started after
  that release, shows the mode (`ReadSource::driver_mode_confirmed_since`).
  Driver records the intent's prior, the claim there was before the release,
  and any other mode records `Clear`; the next due step then acquires through
  the normal cadence. Until then later releases report `Uncertain` and send
  nothing, in this process and in a later one, which resolves the intent with
  its own read-only step if it follows a clean end. The uncertain write is never replayed.
- A release job whose caller was dropped, as by a Stop during the low-power
  release, stays registered. The next release joins it with the active work
  and reads how far it got before it decides anything.
- A process whose read lease is recovery-only cannot write. The
  display-brightness input does not pass that lease's mailbox lane, so its
  press checks the lease itself, at its admission and again just before the
  IOCTL. A release still goes, so a key left down comes up.

Managed retries the keyboard release once after the fan handback when the fan
guardian blocked it and the handback cleared that block
(`ServiceControlRuntime.FanStop.cs:469-483`). Native has no such retry: the
release already joined every fan job, and the handback refuses, and never
settles, a fan row that is still pending, so nothing can clear the block.

The keyboard has a 0.9 s share of the drain from the release's start, and
the source drain timeout grows by the same share so the fan handback keeps
its own 2 s. Inside the share, the gate wait and the join of active work have
150 ms, and the job has 700 ms from its own start, ending at least 50 ms
before the share does so the lane can retire it. The share also ends the
release when the job's worker has not retired by then, and the fan handback
joins that worker within its own time. By count, a healthy release takes
about 0.28 s besides its three exchanges, if each of its 20 cleanup
authorizations (counted in the test rig) takes 8-9 ms, plus three 30 ms
settles. The per-authorization cost is not measured on RZ09-0581, so that is
an estimate pending an attended timing.
Twice the per-exchange allowance plus those admissions is
about 1.09 s, which does not fit; the job's measured pace refuses the setter
instead when it cannot finish. Native accepts SERVICE_CONTROL_SHUTDOWN, not
PRESHUTDOWN, so at system shutdown the whole Stop must end within
WaitToKillServiceTimeout, about 5 s, as managed's 5 s shutdown cleanup does.
The listener retirement takes up to 2 s, so the Stop drain takes at most
2 + 2.9 = 4.9 s, inside that window and the 5 s SCM wait hint
(`scm_host.rs`). The keyboard gets what the fans leave. These figures are
estimates; a real release on RZ09-0581 still needs an attended timing. A
keyboard outcome (`Release`) is a diagnostic: a refusal, a
skip or an unconfirmed write never skips the fan step or fails the Stop, and
only fatal admission evidence does. An authorization only refuses, so a
refused owned-Stop authorization is checked again for that evidence, such as
lost custody integrity, before it is reported as `Unadmitted`. The Service
has no diagnostics sink yet, so the outcome is dropped at process exit, as an
unregistration failure is.

The record's claim names the job's baseline, setter, readback and spare IDs
before the setter is sent. A settle or a read-only resolution keeps them,
and a revert, whose job sent no setter, returns to the IDs of the record the
claim replaced, so the newest `00/04` reply belongs to the IDs on disk. The
exception is an intent whose setter was never sent and that was not
reverted: a claim whose write failed after it landed, a release whose share
had no room for the revert, a revert its writer's admission refused (a
suspend that refused an acquire's setter also ends the ordinary admission
its revert holds), or a process that ended between the claim and its setter
or revert. It names IDs that sent no `00/04`, so the newest reply, the
earlier record's, is not seeded, and a later setter that read it would
still need its independent `00/84` readback to confirm. The seed is exact
for `00/04` only: a revert also drops the reverted job's answered baseline
`00/84` ID. That reply names the mode the job read, which its unsent setter
did not change, read-only `00/84` IDs are not seeded either, and a `00/84`
read never confirms a write on its own. The store admits a replace by the
domain's edges and compare-and-swap alone, so keeping a settle or a
resolution on the intent's IDs, and building a revert from the replaced
record, is the ledger's job. The next process quarantines the record's IDs in its transaction pool
beside the journal's (`transaction_seed`); managed restarts its IDs at 1
per port. No ID is pinned: the job reserves
both pairs before its first send, and the pool skips the seeded ones. A sent
ID stays quarantined until a correlated reply is read, and retirement frees
the unsent one, so long runs keep at most one answered ID per command out of
the pool (`driver_mode_owner` tests). A stale reply still fails closed: the
acknowledgement must match the request's ID, class, command, status and
checksum and echo the arguments byte for byte, and the independent readback
uses a different ID and must read the target.

A write port that fails to open is known not applied for every mutation job
(`windows::mutation_worker`): the lane and owned Stop keep working.

##### Low-power release

A confirmed suspend runs managed `PrepareForLowPowerCoreAsync` as
`ServiceSessionPowerTransitionCoordinator` does
(`ServiceControlRuntime.cs:12993`): once per suspend generation, within
1.5 s of the notice's QPC timestamp (`SessionPowerTransition.MaximumAgeMilliseconds`,
`low_power_cleanup::MAXIMUM_AGE`), the keyboard release under
`CleanupScope::LowPower` for that generation. A new suspend generation wakes
the origin tick at once (`Lifecycle::suspended`), so the 500 ms interval does
not spend the window. A notice older than the window prepares nothing. Saved
intent is unchanged: the next active reconciliation or request applies it.

- The fans are not touched. AGENTS.md rule 1 names only the keyboard's
  Normal release at a low-power boundary, and managed restores fans there
  only for a Battery Saver fan stop it owns (`OwnsBatterySaverFanStop`,
  `ServiceControlRuntime.cs:13069-13087`, property at `:21049`). Native has
  no Fan Stop guardian yet (`service-fan-stop-v1` serves the requests but
  never stops a fan; `openblade_domain::profile_set::policy`), so owned
  manual fans stay as OpenBlade applied them, no reading after the resume is
  an external change, and owned Stop still hands them back. When Fan Stop
  lands, restore an owned Battery Saver fan stop here, after the keyboard and
  under the same generation's cleanup admission, as managed does. Managed's
  restore has no Windows-AC-only pre-check; do not copy the one owned Stop's
  handback recipe needs (`fan_mutation.rs`). An earlier revision handed
  owned manual fans back at suspend too (the D1 suspend fan handback);
  commit `874b7c07` removed it, which is managed parity. On Fast Startup,
  too, the fans are not handed back at suspend, and owned fans continue in
  the resumed process.
- The keyboard gets the rest of the window, at most its 0.9 s shutdown
  share. Unlike the shutdown release's 150 ms entry, it waits on the gate and
  the join of active work for that whole share, as managed's
  `ReleaseDriverModeAsync` waits on its operation gate
  (`ServiceControlRuntime.cs:13318-13327`), so a request in flight at the
  boundary does not cost the release: the request is refused at its next
  authorization, because the suspend fenced its epoch.
- With `service-lighting-restore-v1`, the keyboard lighting Off runs first,
  as managed's does (`TurnOffLightingForLowPowerAsync`,
  `ServiceControlRuntime.cs:13464-13470`), under the same generation's
  cleanup admission and in what the window holds beyond the keyboard's
  share, at most managed's 2 s: 600 ms of a fresh window, so the Off never
  takes the keyboard's 0.9 s. The Fan Stop handback and the display-brightness
  release take what the Off left. Only its fatal admission evidence skips
  the release
  ([Lifecycle lighting](windows-native-lighting.md#lifecycle-lighting-slice-l4f)).
- A lock or unlock during the release does not end it (see Cleanup
  admission), so it neither loses the release nor leaves it in doubt.
- In low power the 15 s step reads and writes nothing, so nothing is
  reacquired until Windows reports the system active again (a resume, or a
  DisplayOn that clears the gate); the cadence then reacquires.
- With owned HyperBoost and the lifecycle triggers, its exit follows the
  keyboard in what is left of the window, under the same generation's
  cleanup admission, and never before it: no HyperBoost failure, refusal or
  timeout skips the release
  ([Owned HyperBoost](windows-native-thermal-mutation.md#owned-hyperboost-service-hyperboost-v1)).
  At shutdown it follows the fan handback the same way.
- Fast Startup hibernates the system session instead of stopping services,
  so its PBT_APMSUSPEND runs this path, not the shutdown release. Windows
  logs users off first, which the cleanup admission does not depend on.
  After the hybrid boot the same process resumes, so an in-flight release
  job and a release left in doubt survive it.

The console-identity half of packaging blocker 2 is resolved: every release
holds the Service's cleanup admission, which names no console session, SID
or logon. Both Windows orders are pinned with nobody signed in: logoff and
console-disconnect notices, then PBT_APMSUSPEND with late session notices
during the release, restores Normal under the suspend generation's scope
(`a_fast_startup_order_releases_with_nobody_signed_in`), and logoff notices
before SHUTDOWN leave the Owned Stop release admitted
(`a_shutdown_after_logoff_releases`). Neither takes a console capture.

The preparation's healthy release has three exchanges and 20 cleanup
authorizations, counted in the test rig. Each authorization reads the
Windows AC line status and competing-controller presence; their cost on
RZ09-0581 is not measured, so the preparation's time is unknown until an
attended timing. For comparison, the owned fan handback recipe counted 60
authorizations with its nine exchanges and six journal writes when it still
ran at suspend.

The SCM control callback that delivered the suspend is held until the
preparation has recorded an outcome for that generation, and never past the
notice's QPC stamp plus `MAXIMUM_AGE` (`origin_lifetime::suspend_hold`).
Windows suspends once the callback returns, so without the hold the release
raced the suspend. This deviates from the managed Service, whose callback
returns at once (`WindowsServiceLifecycleEventSource.cs:678-689`), and
matches the managed Session Agent relay, which waits for the Service the
same way (`SessionPowerTransitionRelay.cs:101-108`). The native Agent sends
no `reportSessionPowerTransition`. A native Service built with
`service-session-power-relay-v1` answers a managed Agent's report but never
applies it ([lifecycle operations](#lifecycle-operations)). So before the hold
native held nothing on any suspend, and managed holds nothing on Fast Startup,
where no Agent runs.

- Only `SERVICE_CONTROL_POWEREVENT` with PBT_APMSUSPEND that starts a new
  suspend generation waits, and only while the preparation has armed the
  hold (`Runtime::native`). STOP, SHUTDOWN, SESSIONCHANGE, a resume, a
  power-setting read and a repeated or stale suspend return at once.
- Every exit of the preparation records its generation through a drop
  guard: a release with any outcome, a notice too old to prepare, a
  generation already prepared, fatal admission evidence and a preparation
  dropped mid-release.
- The callback runs on the SCM dispatcher thread, and the preparation on the
  runtime that the ServiceMain thread runs (`scm_host::registered_service`),
  so the wait cannot block the work it waits for. A wait on the preparer's
  own thread returns at once. The wait holds neither the ingress slot's lock
  nor the lifecycle's.
- The hold changes no write admission, fence or budget and sends nothing.
  The SCM serializes controls, so a STOP that arrives during the hold is
  delivered after it, at most 1.5 s later.
- A preparation still running when the cap ends goes on; a system that
  sleeps first ends the work at its next authorization after resume.

Known limits, pinned by tests and left for the attended checks below:

- G3, an unactivated write lease. Only a console-captured mutation
  activates this process's write lease (`ReadSource::mutate`), and the record
  custody writes nothing before it. A process in which nobody has signed in
  since it started, such as a shutdown from the logon screen after a cold
  boot, therefore refuses the shutdown release over a loaded `Owned` record
  or a keyboard left in Driver mode: `Unadmitted`, nothing sent, and the
  record stays `Owned` and open, which Setup admits
  (`an_unactivated_process_refuses_the_shutdown_release`). Managed releases a
  fresh Driver read there, whoever set it. A Service-scoped activation bound
  to the loaded record would widen owner custody at the shutdown boundary;
  it waits for V6, whether Driver mode survives a cold boot.
- G4, the Owned Stop fence. Owned Stop pins the ordinary epoch, so a session
  or power notice that arrives during the 0.9 s shutdown release ends it at
  its next authorization. Notices before SHUTDOWN do not, because the
  release captures after them. Whether late logoff notices reach the Service
  during SHUTDOWN is not known; a session-tolerant fence waits for the V3
  trace.
- A shutdown while the gate is still set, after a missed resume, refuses the
  release with nothing sent, as managed blocks its Stop cleanup in low power
  (`a_shutdown_while_suspended_refuses_the_release`).
- A Fast Startup release left in doubt (`ReleaseIntent`) is not resolved
  after the hybrid boot while nobody is signed in. After this process's own
  release, only a confirmed `00/84` read by a client's ObserveState read job
  can resolve it, and no client runs at the logon screen. The first client
  read after sign-in resolves it, and that settle needs no console user
  (`a_fast_startup_release_intent_waits_for_a_client_read`). Until then
  every release reports `Uncertain` and sends nothing, Setup hands the
  intent to managed, and a full shutdown leaves the intent for the
  next process, whose first console-captured step resolves it read-only if
  that process follows a clean end.

Packaging blocker 2, the Driver-mode release at shutdown and Fast Startup
with no console user, is code-complete: the cleanup admission resolves the
identity half and the suspend hold the timing half. Remaining before
packaging admission, attended on RZ09-0581:

- V2: a Fast Startup shutdown with Driver mode owned. PBT_APMSUSPEND
  reaches the native Service, the release lands within the hold, the record
  is `Clear` after the hybrid boot and the keyboard reads Normal at the
  logon screen, with no reacquire before sign-in.
- V3: a full shutdown and a restart. The release and the fan handback land
  within WaitToKillServiceTimeout, the record is `Clear`, and the session
  notices seen during the release are recorded (G4).
- V4: a shutdown from the logon screen once after a sign-in and sign-out in
  the same boot (`Restored` expected) and once with no sign-in since boot
  (`Unadmitted` expected, G3).
- An attended timing of the Driver-mode record write against its 25 ms
  floor, and physical validation.

No owned Stop has written through the cleanup admission on a laptop yet. The
keyboard release, the fan handback that the owner's own capture refuses and
the HyperBoost exit each write there for the first time, and each authorization
reads the package, process, SCM and controllers again inside the drain, so V3
also records what those readings take.

#### Live readings (read-only)

A Service built with `service-live-readings-v1` serves an ObserveState that asks
for live readings instead of refusing it. The feature implies
`service-mailbox-observation-v1` and adds the capability marker
`service-live-readings-v1`. Both package readers refuse the feature and the
marker by name. A build without the feature still refuses the request with
"Live readings are unavailable."

- **Failed thermal read.** A job whose thermal read confirms nothing still
  answers the battery power, fan speeds and temperatures that were read, as
  managed's partial read does (`ReadObservedStateWithPartialAsync`). The
  reply confirms no performance state. With no reading, the request fails.
- **Fan speeds.** The read job sends the two 0D/88 getters of the exact
  RZ09-0581 capture (`rz09-0581-pid-02e0-bios-3.01-fan-rpm-fixture.json`,
  `productionWired`) after the thermal getters, only for an ObserveState that
  asks for `FanSpeeds`. They use the same serialized job, read custody,
  checkpoints and settle as the thermal read, with their own 1 s budget and
  never the job's last 500 ms. Both selectors must decode, as managed
  requires. A speed above the managed codec's 20,000 RPM bound counts as a
  failed read.
- **Fan speed budget and back-off.** No 0D/88 SET is sent unless the remaining
  budget covers that exchange's SET, settle and GET (130 ms: 50 ms for each
  transfer and the 30 ms settle), and the pair starts only when the budget
  covers both. A pair that cannot start sends nothing and stays due. A pair
  whose first SET went out and that confirmed nothing pauses the pair: no
  job sends it for 15 s, as the Driver-mode query waits, doubling per
  consecutive failure to 5 minutes. A confirmed pair ends the pause. A job
  that sent no SET, such as one whose thermal read failed, whose worker did
  not start or that lacked the time, leaves the pair due and the pause
  unchanged. The worker counts the pair as it submits the first SET, so a
  pair sent by an observation that a disconnecting client dropped still
  pauses the next one.
  Each unconfirmed pair quarantines at most one transaction ID (an answered
  first query's ID is reclaimed and an unsent second ID stays free), and the
  pool of about 253 IDs is shared with every thermal read and mutation.
  Without the pause, a pair that never answers would exhaust it in about
  8.5 minutes at the 2 s poll. With it, the first hour costs about 16 IDs
  and each later hour 12, so the pool lasts about 21 hours, as long as the
  thermal read's own exchanges are answered.
- **Fan speed retention.** Managed publishes null after a failed pair. Native
  keeps the last confirmed pair, under the same read admission, through two
  consecutive jobs that confirmed none (failed, paused or unable to start)
  within the 5 s retention window, then publishes null. A pair seconds old is
  still the last confirmed speed, and blanking it for one transient miss at
  the 2 s poll would show a failure rather than the laptop (rule 4). A
  retained pair is that earlier confirmation, never a fresh one: it never
  outlives the window or crosses another admission, and every mutation
  drops it, since a write may change the fans.
- **Battery power flow.** `CallNtPowerInformation(SystemBatteryState)`, only for
  an ObserveState that asks for `BatteryPower`, mapped as managed
  `MapBatteryPowerFlow`. A failure is null.
- **Battery health.** The battery class IOCTLs, summed as managed
  `MapBatteryHealth`, published as `batteryHealth` in every status of a
  Service that has a thermal reader. The first status captures it. While it is
  null, the first verified observation and each power-source change capture it
  again. A captured value is never cleared. A Service whose reader did not start
  (`MailboxSource::NoReader`) publishes diagnostic status only and no
  `batteryHealth`, where managed captures it at construction whatever the
  device.
- **Firmware versions.** Managed's `FirmwareVersions`, published as `firmware`
  in every status of a Service that has a thermal reader, every ObserveState
  reply and the subscription feed, whatever sensors a request asks for. A
  Service whose reader did not start (`MailboxSource::NoReader`) publishes no
  `firmware`, where managed captures it at construction whatever the device. Managed captures it once when the Service starts
  and never refreshes it, and so does this Service. A worker thread captures it
  after the first status publication, never on the read job, so it spends none
  of the job's HID budget. The record is published once, when the worker is done
  or 10 s have passed. A status before then has no `firmware` member, and a part
  still unread at 10 s is `Unavailable`. Every source is a Windows metadata
  read. The Service's laptop control handle is not used, and no command is sent
  to any device. A part that cannot be read is the managed text
  `Unavailable` and does not affect another part (the record has no null text).
  - BIOS, EC and model: the `HARDWARE\DESCRIPTION\System\BIOS` registry values
    `BIOSVersion`, `ECFirmwareMajorRelease` and `ECFirmwareMinorRelease`
    (`major.minor` with a two-digit minor, each an int that is a byte), and
    `SystemSKU`, mapped to the catalog's model number by its prefix. A string
    value stored with an odd byte count is decoded as .NET's
    `RegistryKey.GetValue` decodes it: the last byte is one more character.
    One difference stays: `RegGetValueW` returns a value of a single byte as
    empty text, where .NET reads one character. Device property strings and
    lists drop an odd byte, as managed's own reader does.
  - VBIOS and GPU name: the one NVIDIA adapter under
    `SYSTEM\CurrentControlSet\Control\Video`, whose adapter and BIOS strings
    must both be text, without a leading "Version".
  - Thunderbolt: the `DEVPKEY` firmware version of the one USB4 root router
    with the exact instance, hardware ID, service and parent, when it parses as
    a .NET `Version`.
  - Touchpad: the BCD version number from the HID attributes of the one
    093A:3001 collection with usage 000D:0005. The RZ09-0581 touchpad is HID
    over I2C (`ACPI\PIXA3854`), so its interface path does not name its
    vendor. The interface is found by the devnode hardware ID that hidclass
    builds for every top-level collection, `HID\VID_093A&UP:000D_U:0005`, from
    the discovery scan's path and hardware IDs, and only interfaces with that ID
    are opened. They are opened with no access and shared for reading and
    writing, as managed opens them, and only `HidD_GetAttributes`,
    `HidD_GetPreparsedData` and `HidP_GetCaps` are called. No report is read or
    written. The vendor, product, usage and BCD version checks stay on the
    attributes. Managed opens every HID interface and then filters; native does
    not, so the laptop's own control collections are never opened. Selection is
    proven against this laptop.s registry; the open, the product ID and the BCD
    version have not yet been compared with the managed Service on the device.
  - Thunderbolt and the touchpad are read only on the exact RZ09-0581, which
    also carries a `ReadOnly` access for each. Any other model has neither
    read and a null access.
  - **McuVersion** is the one part not read by the capture worker. Managed
    reads it with `IBladeDevice.ReadMcuVersionAsync` inside each full verified
    observation while the record's version is `Unavailable` and fewer than
    three reads were made, and publishes it with that observation. Native
    sends the same read-only 00/87 query as the last query of the serialized
    read job (`service-live-readings-v1`), after the thermal read, the device
    mode and the fan speeds, through the protocol crate's
    `mcu_version::McuVersionQuery` and the job's transaction matching. Its
    admission is the read job's exact RZ09-0581 `1532:02E0` identity, and its
    command is pinned by the captured exchange in
    `evidence/legacy-captures/decoded/rz09-0581-pid-02e0-bios-3.01-mcu-version-fixture.json`
    (1.5.0.0). The query has its own 1 s budget and keeps the job's reserve, and
    its request goes out only while one exchange still fits, checked again
    just before it is sent. A timeout, another transaction, a malformed reply
    or a failed status costs no other reading and leaves `Unavailable`. Only a
    version from a reading the source accepted is kept: one read across a
    device change or Stop is discarded. Once read it is never read again or
    cleared. Before the record is published the version waits for it; a later
    version republishes the record, as managed's changed record does. A
    Service without a firmware source sends no query. The budget is three sent queries since the last
    resume, which the low-power gate's generation identifies. As in managed,
    only a resume restores it: a lock, an unlock or a power notice advances
    the read admission's lifecycle epoch but leaves the budget spent. A query
    that gets no terminal reply leaves its transaction ID quarantined for the
    process, so native also caps one read source at 12 sent queries, four
    budgets, whatever the resumes; managed has no cap. Native counts an
    attempt when its request is sent, so a dropped observation still spends
    one where managed returns the attempt of a canceled read. It has no
    device-loss reset: a lost lease ends the native read source for the
    process, so no later query is sent. RZ09-0528 has only summary evidence
    and no native reader, and the source-reviewed models have no managed MCU
    read, so their version stays `Unavailable`. The read has not been
    compared with the managed Service on the device.
- **Temperatures.** The CPU temperature comes from the installed
  `OpenBlade.CpuTemperature.exe --worker` helper, as managed's
  `WindowsCpuTemperatureReader` reads it, only for an ObserveState that asks
  for `CpuTemperature` (see **Installed CPU temperature** below). The GPU
  temperature follows managed live
  readings, `SafeWindowsFanTemperatureSource.ReadForLiveReadingsAsync` since
  8331bbf4: the same user-mode `nvml.dll` behind the same two Windows reads,
  neither of which opens a GPU device or calls an NVIDIA API.
  - The workload: the NVIDIA adapter's WDDM
    `\GPU Engine(*)\Utilization Percentage` counters, opened fresh, primed and
    read again 150 ms later (`WindowsGpuActivitySource`). A process other than
    System (PID 4) above 0.1 % is a workload; unavailable counters are none.
    The counter query is the platform crate's
    `gpu_apps::NvidiaActivityQuery`, over the GPU-app sampler's reviewed PDH
    and DXGI reads.
  - The D-state: SetupAPI `SPDRP_DEVICE_POWER_DATA` of the one present
    display-class `PCI\VEN_10DE&` device (`WindowsNvidiaGpuPowerState`). None,
    several, a failed step or a property that is not a complete
    `CM_POWER_DATA` is unknown.

  NVML is loaded, started and read only for a D0 adapter, and a D-state
  other than D0 read right after the read discards the value. A sample with
  a workload reads NVML. A sample without one, idle or with unavailable
  counters, reuses the last valid D0 reading of any sample for up to 10 s
  while every sample since has reported D0. Otherwise it reads NVML once the
  samples have reported D0 for 3 s, so a GPU an idle app holds in D0 is read
  at most once every 10 s while its reads return a valid temperature and are
  not cancelled, and NVIDIA's own brief wakes open no NVML. Any sample that
  is not D0, the recheck after a read included, drops the reading and
  restarts the dwell. A sample cancelled right after its first D-state read
  changes neither, and a read cancelled by Stop keeps no value, as in
  managed.
  The 3 s dwell and 10 s spacing are managed's and have not been checked
  against NVIDIA's runtime-D3 idle timeout on the device. The session
  (`nvmlInit_v2` to `nvmlShutdown`) stays open across consecutive valid
  samples of an active D0 GPU and at most 5 s after the last one; an idle
  sample, even one that read NVML, a powered-down, unknown or failed sample,
  a sample cancelled after its D-state read and Stop end it before the
  sample returns. A sample that starts within 250 ms of the
  lease's end ends the session first, and the D-state read ends one whose
  lease ran out during the Windows reads, before NVML is called. Managed's
  timer ends a session on time even during a sample; native keeps it past
  5 s only while a PDH or SetupAPI read stalls. A missing driver, adapter or
  library, a failed call and a value outside 10..=125 C are null, as in
  managed. A value above the codec's 115 C bound is null where managed would
  refuse the reply. No failure status is kept: a failed NVML, PDH or
  SetupAPI call publishes null, and no diagnostics producer records why,
  except for a refused `nvml.dll` (below).
  `%windir%\System32\nvml.dll` is not NVML. It is the display driver
  package's `nvml_loader.dll`, a stub whose `nvmlInit_v2` loads
  `<package>\nvml.dll` by path and forwards every export to it: from
  `NVML_LOADER_ALT_PATH` verbatim when that variable is set, else from the
  package the NVIDIA adapter's D3DKMT `DRIVERSTOREPATH` names, else from the
  `nvlddmkm` ImagePath's package. Managed's `[DllImport("nvml.dll")]` loads
  the stub and lets it choose. The Service's one NVML loader
  (`nvml_library.rs`) never opens or loads the stub. It admits the package's
  implementation itself (the module `nvidia-smi` loads) through
  `driver_trust`, and resolves the exports from it:
  - The `nvlddmkm` kernel service must run `nvlddmkm.sys` directly in one
    DriverStore package directory, and that directory must hold
    `nvml.dll` and exactly one catalog.
  - Every display adapter with NVIDIA's vendor ID must report that package
    as its D3DKMT driver store (a read-only `D3DKMTQueryAdapterInfo`). Any
    other package is refused as `PackageMismatch`; with no NVIDIA adapter
    the ImagePath's package stands, as in the stub.
  - The library's embedded Authenticode signature must be trusted under
    current Windows policy, and its signer, read from the successful
    provider state, must be NVIDIA's identity (`CN`, `O`, `L`, `S` and `C`
    exact; an `OU`, which is not validated identity and can change at a
    certificate renewal, is ignored).
  - The hash Windows computes from the held file's own handle must be a
    member of that package catalog, which must be trusted under the
    Microsoft Windows Hardware Compatibility Publisher. This is the binding
    that applies to NVIDIA: `package::capture` binds a Razer endpoint whose
    service image is in `System32\drivers`, while a DCH display service runs
    from the DriverStore and NVIDIA's INF exceeds the INF contract's bound.
  - The verified file stays open, sharing only reads, until the loader has
    mapped it, so it cannot be written, renamed or deleted between the check
    and the load, as managed's THX adapter holds its verified file. While it
    is held, a module already mapped from the same path
    (`GetModuleHandleExW`) is refused unless this gate admitted it, because
    the loader would return that module without mapping the held file. The
    file is then mapped by its full path with `LOAD_LIBRARY_SEARCH_SYSTEM32`,
    so neither the search path nor the current directory is searched for its
    static imports (all System32). Modules NVML loads itself at run time (such
    as `nvapi64`, `nvcuda` or `nvldumd`) are NVIDIA's choice and are not
    verified by the gate; the process-wide
    `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` (`loaded_origin.rs`)
    keeps such a load by bare name in System32, while a load by full path goes
    where NVML names. The loaded module's own path
    (`GetModuleFileNameW`) must be the verified file's, or it is freed
    again; that check only detects, since the module's `DllMain` has run.

  The native gate differs from managed's import on purpose: it ignores
  `NVML_LOADER_ALT_PATH`, it refuses an adapter driver store that is not
  the service's package where the stub would follow the adapter, and it
  neither needs nor opens the System32 copy.

  Nothing is allowlisted by hash, build, version or thumbprint. A refusal at
  any step loads nothing and falls back to nothing: the reader publishes null
  and the clock-offset backend sees NVML status 12, as for a missing library.
  The refusal's stage, reason and message are recorded once, until they
  change or a load is admitted, under `OpenBlade.DiagnosticTrace` in the
  diagnostic history whenever the export is composed: the thermal runtime's
  history, or, in a live-readings build without it, a history `readiness`
  composes at startup, which the gate records into and the export reads. A build without the export has
  no history to record into. A refusal of an unchanged library and service
  image is reused for 60 s rather than verified again at every sample, and so
  is a library that lacks a function one caller needs, for that caller only.
  An admitted library is verified once per load, never per read.
  Verification, loading and resolution are serialized, and run inside the
  sample's NVML step on the sampler's own thread, so a slow first check only
  drops that sample past the 250 ms wait. `pdh.dll` and `dxgi.dll` are not
  loaded through this site: they are Windows components the image imports,
  resolved by the Windows loader at process start, so the same gate does not
  apply, and they stay with the package import-allowlist review below. The
  gate has not run against a real driver; `signtool verify /pa` and
  `/c NV_DISP.CAT` accept this host's driver 621.24 package `nvml.dll`, and
  a read-only D3DKMT query reports the adapter's driver store as that
  package, but that is not a run of the gate.

  The sample runs on its own worker thread, started by the first request,
  never on the read job. It starts beside the job, and the observation waits
  for it after the job's reading and before the admission check, at most
  250 ms and never later than 500 ms before its deadline, so a slow sample
  holds neither the reply nor the read source. A sample whose reading is not
  accepted or that has not arrived by then is dropped, and a reading that
  waited for its sample is never published over one from a later job. A
  sample whose observation stops waiting, or whose request's deadline,
  500 ms before the observation's, passes, before its NVML read stops after
  the step it is in. One that has started its NVML read by then still
  rechecks the D-state and keeps a valid reading for the next idle samples,
  as managed keeps one its token did not cancel; only Stop cancels it there.
  A sample that ends past its request's deadline publishes nothing. One
  request may wait behind a running sample and any other gets none; a
  waiting request whose observation went is skipped. Stop cancels without
  waiting: a running sample makes no call after the one it is in, a waiting
  request is skipped, and the worker ends the session when the call in
  progress returns, then exits. Managed reads the GPU only after a
  successful device read; native samples before the job ends, so a job that
  then fails may still have read an active D0 GPU and renewed its session for
  up to 5 s. It never starts NVML for a powered-down or unknown GPU, or for
  an idle D0 GPU before the dwell. `gpu-temperature-vectors.json` pins the
  activity decision, the power classification, the sampler's gate, idle
  reuse and dwell, session use and lease step by step, and the codec bound
  against managed
  (`ServiceControlRuntimeTests.NativeGpuTemperatureVectors`). The native
  sampler keeps managed's `ReadAsync` reader, which leaves an idle GPU
  unread, only to replay the rows that interleave both readers; the Service
  samples through the live reader alone. The image
  imports `pdh.dll` and `dxgi.dll`, which the package import allowlist does
  not admit; the live-readings image stays refused by its marker. The read
  has not been compared with the managed Service on the device.

- **GPU clock offsets.** `gpu_clock_offsets.rs`, in thermal-mutation
  compositions only, is the backend. Only `service-gpu-clock-tuning-v1`
  composes its production writer (`thermal_gpu.rs`), for the explicit
  performance requests, the exit of HyperBoost and the reconciliations that
  apply saved intent (see
  [native thermal mutation](windows-native-thermal-mutation.md#gpu-clock-tuning-service-gpu-clock-tuning-v1)).
  Without that feature, and on the thermal convergence loop and the fan
  handback with it, `Storage::gpu_incomplete` still refuses a GPU effect. The
  same feature serves `setGpuClockTuning`, the GPU-only request
  ([native thermal mutation](windows-native-thermal-mutation.md#setgpuclocktuning)).
  The controller ports managed `NvidiaGpuClockOffsetController`:
  exactly one NVIDIA GPU, whatever its name (managed PR #1070 removed the
  name admission; a reading needs only a well-formed name and ranges), the
  P0 ranges read with the versioned structure, core then memory written and
  read back, and each channel restored independently after a failure, with
  the fresh reading deciding between not applied and indeterminate. It also
  ports managed's support verdict (`ReadInstalledGpuClockOffsetSupport`): a
  range read the driver refuses with NVML status 3 or 13 settles an unknown
  verdict as refused, any well-formed reading confirms it, and the lane's
  first call probes once with a read-only query. A GPU whose driver refused
  offsets publishes `gpuOverclock` as `ObservedOnly`
  (`WithInstalledGpuClockOffsetSupport`); a performance step then drops its
  tuning and relinquishes, the HyperBoost exit drops the saved tuning, and
  `setGpuClockTuning` is refused as unsupported, each with no NVML write.
  Managed probes at its first capability read, native at the lane's first
  call (normally the startup reconciliation's observation); until then the
  record keeps the policy's ReadWrite, as managed's unknown verdict does. The management machine
  ports managed's six states, its policy clip to the RZ09-0581 envelope, its
  ungated first query of an uncertain submission, relinquish, resume
  invalidation and power-change rearm. A driver reading outside the envelope
  resolves to managed with no confirmation. As in managed, an uncertain
  submission is held in memory only: after a restart the state is Unknown and
  the next write's query reads the driver, so there is no durable journal by
  design. Stop, shutdown and low power write nothing, and the offsets stay in
  the driver, as in managed. The calls run on their own worker thread with a
  one-call queue. A call whose budget ends before it starts, or whose caller
  stops waiting, never starts; one that ends after it started, or that
  panics, is indeterminate. A panic leaves the worker serving, with its open
  NVML session shut down and an interrupted submission uncertain. The worker
  serializes single calls only: the integration must hold one exclusive
  thermal lane from a paired write's preflight through its completion, as
  managed's hardware-operation gate does, so a resume or relinquish cannot
  land between them. The submission itself rechecks the envelope and the
  reset rule, and reusing a confirmed reset is refused once a resume has
  withdrawn it. NVML is loaded through the same loader as the temperature
  reader (`nvml_library.rs`): the display driver package's `nvml.dll`, never
  the System32 stub, behind the same service, adapter driver-store, signer,
  held-catalog-membership and mapped-module gate (see **Temperatures**
  above), which the feature therefore implies (`driver-api-trust`). A
  refused library reports NVML status 12, so no query or write starts. Only
  `service-gpu-clock-tuning-v1` compiles the Windows writer, and the loader
  where the live readings do not;
  thermal-mutation builds without it compile the backend's scripted parts
  alone. The gate is not the last packaging blocker: both package readers
  still refuse the feature and marker by name until a packaging stage admits
  it, with the profile triggers it extends. The five session and device
  functions are resolved at load, where managed binds each on first use: a
  missing library or one of them reports NVML status 12 where managed reports
  the .NET load exception. The offset getter and setter are optional: a
  missing one answers NVML status 13, so a driver without the offset API is
  refused as unsupported, as managed maps its `EntryPointNotFoundException`
  for the getter. A missing setter alone fails the write as not applied with
  native's status-13 text where managed reports the exception's. `gpu-clock-offset-vectors.json`
  pins the controller's calls, messages and driver state against managed
  (`NativeGpuClockOffsetVectorTests`) for a loaded library; the management
  machine is pinned by unit tests of the managed rules, not by recorded
  vectors. Nothing has run against a real driver.

Live readings appear only in the ObserveState reply, never in the subscription
feed, as managed does not push a change of live readings alone. A request for no
sensors publishes `liveReadings: null`. Reads outside an ObserveState, such as a
trigger's, ask for none.

Still unavailable natively: a failed
thermal read refuses the whole ObserveState, where managed still publishes the
battery power flow. The vectors in
`tools/openblade-windows-host/tests/data/live-reading-vectors.json` pin the
codec and the battery mappings against managed
(`ServiceControlRuntimeTests.NativeLiveReadingVectors`), and the managed codec
decodes the native frames in `live-reading-native-frames.json`
(`NativeLiveReadingFrames_DecodeThroughTheManagedCodec`).

The vectors in `tools/openblade-windows-host/tests/data/firmware-version-vectors.json`
pin the firmware record against managed
(`ServiceControlRuntimeTests.NativeFirmwareVersionVectors`): each row feeds one set
of Windows reads through `WindowsFirmwareVersionSource` and the two device
selectors, writes the result through the v95 status codec and is replayed
through the native capture. The same file pins `Version.TryParse` and
`Convert.ToInt32`, the two framework parsers the native code mirrors. The managed
codec decodes the native frames in `firmware-version-native-frames.json`
(`NativeFirmwareVersionFrames_DecodeThroughTheManagedCodec`). The vectors in
`tools/openblade-windows-host/tests/data/mcu-version-vectors.json` pin the 00/87
request and reply codec through managed `McuVersionProtocol` and replay the
managed three-read budget, with resume, through the native read source
(`ServiceControlRuntimeTests.NativeFirmwareVersionMcuVectors`).

#### Capability record

Every status carries managed's `DeviceCapabilities` record, built by
`service_status/capability_record.rs` from the compiled feature groups and
whether a confirmed state identifies the exact RZ09-0581. `Snapshot::confirm`
sets it with the confirmed state, so a fresh read, a retained read, an
unavailable read, a battery reading and a mutation's rebased read publish the
same record for the same state.

- Without a confirmed state the record is `DeviceCapabilities.Unavailable()`,
  what managed publishes before it reads the device.
- With one, the record adds what managed's production factory publishes for
  the exact model whatever it composes: HyperBoost read only with the
  pad-less path observed only (managed's read-only fallback), THX audio for
  `rznb12`, which the unchanged Session Agent serves, and observed local
  dimming without Clear.
- Each compiled group then adds managed's members for its backend, restricted
  to what native serves: thermal (presets, Automatic fans, the Custom range,
  unclassified external power), fans (Automatic, Fixed and Maximum, the RPM
  range, direct transitions, manual fans on limited power, and the RPM range
  for every preset except Custom, the presets `fan_recipe::Plan::select` plans
  manual fans from), battery (charge
  limits 50 to 80 and protection off), temporary charge (the temporary full
  charge, which
  `setFullChargeOverride` refuses without `service-temporary-charge-v1`),
  lighting (the nine admitted effects, the 6x17 layout and the logo modes;
  keyboard brightness and refresh rates only with profiles, which serve their
  requests), HyperBoost (writable, both paths and base modes) and Fan Stop
  (evidence flags only, `supportsFanStop` false).
- HyperBoost is writable only with `service-hyperboost-v1` beside the
  lifecycle triggers, the one composition that sets HyperBoost's probes;
  `thermal_mutation` asserts this at compile time. With `service-hyperboost-v1`
  alone every HyperBoost request is refused, and the record keeps managed's
  read-only HyperBoost.
- GPU clock tuning publishes managed's `gpuOverclock` record only where the GPU
  clock lane is compiled. The tray commits tuning through
  `setPerformanceOverride` with `gpuClockTuning`, which the lane serves; its
  offset editor reads its ranges from `confirmedState.gpuClockOffsets`, which
  the lane publishes; and a GPU-only change while HyperBoost is active is sent
  as `setGpuClockTuning`, which the same feature serves. Each part has a
  tripwire: publishing confirmed offsets fails a debug build while the record
  keeps `gpuOverclock` absent
  (`capability_record::serialize_confirmed_state`), and `capability_tests`
  asserts that `setGpuClockTuning` is served exactly where the record is
  published.
- The special-key binding capability (`service-special-key-bindings-v1`)
  publishes `specialKeyBindingsAccess` ReadWrite and `writableSpecialKeySlots`
  31 (M1 to M5) only while the status's confirmed keyboard Driver mode is
  active on a verified state, the native equivalent of managed's open
  `ProductionLightingPort`; otherwise null and 0
  (`capability_record::set_special_keys`, applied by
  `Snapshot::with_special_keys`, applied last by every publisher through `ReadSource::project_device`). It adds no request; see
  [Native Service special-key binding capability](windows-native-service-special-keys.md).

`ServiceControlRuntimeTests.NativeCapabilityRecordVectors` records the
record managed produces for each group set through the v95 codec into
`tests/data/capability-record-vectors.json`, and `capability_record` replays
every row. A confirmed state names no model, so `capability_tests` binds the
identified record to its producers: every caller of `with_mailbox_read`,
`battery_projection` and `with_standard_performance`, over the exact
RZ09-0581 performance Reader and its battery fixture. The diagnostic export
summarizes the per-preset fan ranges as managed does.

Known differences from managed:

- With a pad connected native refuses HyperBoost entry, while the record
  admits the pad path. The contract has no member for a pad-less-only
  writable HyperBoost, and native's refusal tells the user to disconnect the
  pad.
- Native plans no manual fans under Custom, on any power source; managed enters
  them there on external power. Under every other preset native plans them as
  managed does, battery included, and refuses what managed refuses: a curve
  and an entry under Performance or Silent on battery, and manual fans in a
  battery preset on unclassified external power. There native also refuses to
  return such fans to Automatic, which managed does. The record's ranges are
  per preset, so they do not show these limits. [Fans on
  battery](windows-rust-native-fans.md#fans-on-battery) lists the stricter
  battery checks.
- Under Custom the dashboard still lists Fixed and Maximum, and choosing one
  reverts without a message
  (`MainWindow.xaml.cs` restores the authoritative selection when the fan
  command cannot run).
- The record stays identified while the device is verified or a confirmed
  state is retained, as managed keeps its last record. The confirmed state is retained for 5 seconds
  after the last completed read (`RETENTION_WINDOW` in `mailbox_read.rs`); a
  status refresh does not renew it. After that a verified status keeps the
  identified record with `confirmedState` null and writes open, and the tray
  keeps its controls usable beside the last settings it was shown. Only a withdrawn verification returns
  the Unavailable record.
- The special-key pair follows the Service's confirmed Driver mode and the
  device verification, applied to every publication
  (`ReadSource::project_device`, including the battery and message
  publishers). Managed keeps the pair while its lighting port stays open, so
  when a read finds the mode unconfirmed, or after a session, power or
  suspend notice until the mode is confirmed again, native withdraws it where
  managed keeps it, and the Agent's role passes keys through until the next
  confirmation.
- `deviceVerified` follows the read source's verification on every
  publication, a subscription refresh and `getStatus` included
  (`ReadSource::project_device`). A confirmed read verifies the device while
  reads stay admitted under the same device proof, across session, power and
  suspend notices and read failures, as managed's does. The metadata HID
  enumeration at each refresh is the presence probe: its third miss in a row
  withdraws the verification, as managed's `ObservationFailureThreshold`
  does; a stalled enumeration is no probe. The Service owes itself one
  read-only observation under each new read admission, and while the device
  is unverified and the probe finds it, at most one every 15 s, and less often
  while unanswered reads pause; none in steady state. Native also withdraws
  it in low power. See
  [Native Service special-key binding capability](windows-native-service-special-keys.md#device-verification-on-every-publication).
- One observation or write job uses the device at a time (the read lane,
  `ReadSource::enter_observation`). An ObserveState that finds another job on
  it, such as the read the Service owes itself as it starts, waits for its turn
  as managed's waits for its operation gate. The wait counts against the
  request's two seconds, and a suspend or a Fan Stop delegation that arrives
  meanwhile still refuses it. A write that still awaits its GPU clocks after its
  job lets a waiting ObserveState read first; the readings are ordered by their
  jobs, so that later one is answered, published and kept over the write's own.
  The Service's own reads never wait: one that finds the lane held is asked for
  again by its loop.

#### Diagnostic export (read-only)

A Service built with `service-diagnostics-export-v1` serves `exportDiagnostics`
instead of replying that the operation is unsupported. The feature implies
`service-mailbox-observation-v1` and adds the capability marker
`service-diagnostics-export-v1`, last. Both package readers refuse the feature
and the marker by name ("The diagnostic export is not admitted for packaging."),
so no packaged image carries it.

The archive is managed `DiagnosticArchiveProvider` and
`DiagnosticBundleExporter` over evidence the Service already holds: the status a
GET would answer the caller with, the diagnostic history, the host metadata and
the static HID descriptors of the recognized model. No firmware command is
sent, no report is read or sent, and the only stored file read is managed's
HyperBoost ownership journal. The
only HID handles it opens are the zero-access descriptor opens described under
`hid-descriptors.json`. The status is a fresh observation, though: the export runs
the Service's read worker once, which reads the power source, enumerates HID
devices through SetupAPI and PnP for the device metadata, and scans processes
for competing controllers. Entries keep
managed's names, order and text: `versions.json`, `device.json`,
`device-verification.json`, `capabilities.json`, `configuration.json`,
`command-results.json`, `service-history.json`, `firmware-queries.json`,
`hid-descriptors.json`, `hyperboost-ownership.json` and `logs.jsonl`, with native's own
`thermal-history.json` before the last, UTF-8 without a BOM, indented
with CRLF and escaped as `JavaScriptEncoder.Default` does. Redaction is
managed's: the sensitive-token plan (longest first, ordinal and case-insensitive)
over the same entries and members, and `DiagnosticText.Redact` with the
Service's own profile, local data, machine and user names on every history
value. The tokens are managed `ReadSensitiveTokens`, in its order: the
authorized users' SIDs, accounts and profile paths, the Service user and
machine, the profile and the program, common and local data folders with their
`OpenBlade` subfolders, and the image directory. An archive over 16 MiB fails
with managed's message, and the response frame has managed's 24 MiB bound.

| Entry | Native source |
| --- | --- |
| `versions.json` | The status `serviceVersion`, the RtlGetVersion text managed `Environment.OSVersion` prints, and the status `firmware` record (live-reading builds); `Unavailable` otherwise. No fresh firmware read runs. |
| `device.json`, `capabilities.json` | The status `firmware.modelNumber` against the contract's model catalog, and the status capabilities, as managed's status-only runtime. |
| `configuration.json` | The status members managed prints. The three `hyperBoostBase` modes come from the status `hyperBoostBaseModes`. The `capability.rz09-0581.*` keys are `Unavailable`: no native status carries them. The fan speed ranges by preset print managed's `Preset:minimum-maximum/step` entries in preset order (`Balanced:2000-5400/100, Performance:2000-5400/100` with fans), and `Unavailable` for an empty map. |
| `command-results.json`, `service-history.json` | The bounded history below. |
| `device-verification.json` | Managed's `NotObserved` record: native has no device verification cache. |
| `firmware-queries.json` | The bounded record of the firmware getters this Service sent (below). |
| `hid-descriptors.json` | Managed's `HidDescriptorDiagnosticReport` of the status model's exact VID/PID, read natively (below). |
| `hyperboost-ownership.json` | Managed's record of its ownership journal, in builds that read the journal (convergence or HyperBoost); `Missing` elsewhere. `restoreIntent` is null: it holds one user's saved settings and the journal names no owner. `valid` is null for a state other than `Relinquished`, which native does not check as managed does. |
| `thermal-history.json` | Native only: `sealedSegments`, how many sealed segments the thermal journal had when this process last read it. It is a count held in memory, so an export waits for no roll. Absent before the first read and without the thermal runtime. |
| `experimental-support.json` | Absent, as managed omits it without an experimental model. |
| `logs.jsonl` | Empty: native has no `ILogger` or trace producer. |

`capabilities.json` prints managed's typed summaries of `customPerformance`,
`localDimming` and `gpuOverclock`. A status capability member that no native
summary prints (`cpuPowerLimit`, `intelCpuPowerLimit`, `cpuVoltageOptimizer`
or a non-empty `observedPowerSourceBehaviors`) fails the export instead of
omitting it. No native composition publishes one today.

`firmware-queries.json` is managed `FirmwareQueryDiagnostics`, one record for
the Service's lifetime (`performance::firmware_queries`). The Reader's shared
transfer reports each step of a getter it was already sending, so recording
adds no query and changes no order, timing, transaction ID, retry, seal or
result. An observation is lost, never waited for, while an export copies the
record. It has one slot for each getter native sends on RZ09-0581 that managed
`CanRecord` accepts: `00/84`, `00/87`, `00/88`, `02/86`, `03/80`, `03/82`,
`03/83`, `07/8C`, `07/8F`, `07/92`, both selectors of `0D/82`, `0D/87` and
`0D/88`, and `0F/98`. The `00/86` layout query and every setter are refused, as
managed refuses them, and native sends no serial number query. A composition
records only the getters its features send, and another model needs its own
catalog and rejection rules. Each slot keeps the counts, the latest observation,
the first and last failure and the last failure with a reply, with managed's
outcomes, phases and faults.

The rejections of a valid reply are managed's too: an unrecognized adapter
power, `0D/82` channels that disagree, High CPU with High GPU levels and a logo
state and effect that name no mode. Managed's model rejection of a classified
adapter power has no case, because RZ09-0581 admits every one. As in managed the
reply payload, at most four bytes here, is kept only once the envelope,
correlation, status and length passed, and the entry bypasses substring
redaction.

`NativeFirmwareQueryVectorTests` records the entry's text from managed's
session, recorder and exporter for failures before the SET and at the SET
completion, GET completion and protocol validation phases, and the Rust tests
replay the same exchanges and compare it byte for byte. Managed writes the
`SetSubmit` and `GetSubmit` phases only for an exception with its `HRESULT`,
which native has no equal of, so native tests alone cover those two.

Deviations from managed:

- A getter refused before its SET has no observation: the job was canceled or
  expired, the admission or device identity check failed, or too few transaction
  IDs were free. Managed records each as a failure, because its callers hand the
  command to the session, which then refuses it. Native's Reader refuses before
  the getter's frame exists, in the checkpoint every step shares and in the ID
  pool, which do not know which getter would follow. The entry then keeps its
  last observation, which may be a success, so read its `timestamp` too.
  A limit that ends between the checkpoint and the submission is recorded, which
  is what the failures before the SET in the vectors replay.
- Native checks its admission again between a getter's SET and its GET, which
  managed does not. A refusal there is recorded as `Canceled` at
  `SetCompletion`, or as `Timeout` once the deadline has passed.
- A canceled or expired operation is recorded when the exchange is given up,
  before the driver confirms the cancellation. It has no Win32 error or byte
  count. Managed waits for the driver after an accepted cancellation, so it
  normally records 995 and 0 bytes, and has neither value only when Windows
  refuses the cancellation.
- A failed completion's byte count is 0: native's completion path reports the
  Win32 error alone. An error without a Win32 code has neither value, where
  managed prints a negative `HRESULT`.
- Native reads `0D/82` channel 2 and the `03/82` logo effect after a first
  reply whose value is not recognized, so the second getter also has an
  observation. Managed stops at the first.

`hid-descriptors.json` is the managed report (`HidDescriptorDiagnostics`) and
is built on the same blocking thread, after the host metadata. Only a catalog
model's exact vendor and product are read: an unrecognized model is
`ModelNotRecognized` and nothing is enumerated. Each present HID interface
whose path names that vendor and product (the `vid_`, `pid_`, `mi_` and
`col` segment, matched before any open) is opened with no access rights, share
read and write, existing only, which Windows opens without a share-access check
and without reading or writing a report. The reads are `HidD_GetAttributes`,
`HidD_GetPreparsedData`, `HidP_GetCaps` and the input
`HidP_GetButtonCaps` and `HidP_GetValueCaps`. The Service remains the only
owner of the control collection's read/write handle. The record carries each
collection's `MI_xx` and `Colxx` tokens, usage, report lengths and input caps
(at most 64 collections and 128 caps of a kind, with the counts Windows
reported), and never a path, instance ID or serial. A collection that cannot
be opened keeps `OpenFailed` and its Win32 error; a failed read keeps
`ReadFailed` with the Win32 error or the `HIDP` `NTSTATUS`; one that reports
another vendor or product than its path is dropped and counted. The entry
bypasses substring redaction, as managed does, which would corrupt short hex
values. The section never fails the export except by cancellation.

Deviations from managed: the report has no `Unsupported` status, which is
managed's non-Windows answer; interface enumeration is the discovery scan's
(`hid_interfaces`), which skips an interface whose devnode hardware IDs
cannot be read, and an incomplete scan is an `EnumerationFailed` report whose
`failureType` is `IOException` (managed's SetupAPI failure is a
`Win32Exception`, which native reports only if the shared scan ever surfaces
an OS code, so that arm is defensive today);
and the caps are read through the typed `windows-sys` `HIDP_*_CAPS`
structures, whose layout the tests pin to managed's byte offsets. A stalled
open can hold the build to its 20 s bound like any other uninterruptible read.

The history is managed `DiagnosticHistory`: 2048 entries, 4 Mi characters and
4096 characters a line, each value redacted, put on one line and truncated
with `...[truncated]`, oldest first evicted and an oversized entry dropped. Like
managed it lives only in process memory, so a restart starts empty and there is
no file or ACL. Stored requests record managed's `Service`/`Reconcile`
summaries, among them `updateProfiles`, a reapply of changed settings and a
firmware compatibility override. A reconciliation records each step it ran
under `Performance` or `Fans`, as managed's full transition does. Managed's
other summaries, such as a performance shortcut or the playback mute
indicator, have no native producer. A history
poisoned by a panicking producer is unreadable and fails the export with
"Diagnostic history is unavailable."

Admission is managed's default control admission: SYSTEM and the console
session's interactive caller export, and an inactive or remote interactive
caller gets "Another Windows session currently controls OpenBlade hardware."
A non-interactive caller closes the connection, the endpoint-wide native
convention, where managed replies "OpenBlade accepts control requests only
from an interactive Windows session." Native activates no user, so managed's
activation failures and its session-changed `Blocked` result have no native
step. The archive carries the caller's private status projection, so a caller
that no longer controls the session when the archive is ready gets no reply.
Any other failure is managed's "Diagnostic export failed: {message}".

One export builds at a time; a second waits. Managed serializes the export
with every finite request through its user gate; native reads only published
status, so only exports wait. The archive and its response frame, including
the base64 text, are built on the blocking pool with a 20 s bound, which
managed lacks, so a stalled build cannot hold the export gate. A requester
that disconnects, the bound and Stop (which aborts each connection task)
cancel the build at its next check. The build checks at each entry, between
the host token sources, and after at most 64 KiB of compression input plus one
match (258 bytes).

A build cannot be interrupted between checks, so one that passes its bound can
run on after its export has failed. The server remembers it: an export that
arrives while it still runs gets the same time-bound failure at once and starts
no second build, the rule of the status observation worker, so unfinished
builds never accumulate. The next export builds again once it ends. The gate
is server-owned state, not a process global.

Native writes its own deflate, so its compressed bytes and the exact content
size at which the 16 MiB bound is reached differ from managed's; entry text is
identical. Managed truncation counts UTF-16 units and can cut a surrogate
pair; native keeps whole characters. Native's user-path redaction matches
letters by Unicode alphabetic class where managed uses `\p{L}`.
Another deviation: managed's export refreshes nothing; native's status is the fresh observation
above, so an export can also fail with the status source's own error.

The managed vectors in
`tools/openblade-windows-host/tests/data/diagnostic-export-vectors.json` and
the contract in `diagnostic-export-contract.json` pin the redaction, history
retention and truncation, entry text for typed bundles and the refusal replies
(`NativeDiagnosticExportVectorTests`). The native tests replay them, and the
managed reader decodes the native responses recorded in
`diagnostic-export-native.json` through the v95 codec and compares each entry
with the archive the managed provider builds from the same status and history
(`NativeDiagnosticArchive_ReadsThroughTheManagedCodecAndMatchesTheManagedProvider`).
Set `OPENBLADE_REGENERATE_NATIVE_DIAGNOSTIC_ARCHIVES` to rerecord them. Neither
side enumerates the host's HID devices in these tests: the Service's
`HidDescriptors` source and managed's `IHidDescriptorDiagnosticSource` both
answer from the report recorded in each sample (`hidDescriptors`), or find no
collections for the model asked for, so the expected archive does not depend on
the machine that runs them. The bundle vectors pin the report's JSON text for
every status and cap shape.

#### Performance shortcut

A Service built with `service-performance-shortcut-v1` serves
`cyclePerformanceShortcut` and `setPerformanceShortcutPreview` instead of
replying that the operations are unsupported. The feature implies
`service-fan-mutation-v2` and adds the capability marker
`service-performance-shortcut-v1`, last. Both package readers refuse the
feature and the marker by name ("The performance shortcut is not admitted for
packaging."), so no packaged image carries it. A cycle writes only the
reviewed preset and Custom recipes through the ordinary performance request
path; a preview publishes status and reaches no firmware. See
[Performance shortcut](windows-native-thermal-mutation.md#performance-shortcut-service-performance-shortcut-v1)
for the selection, replies and differences from managed.

#### HyperBoost exit to a battery preset

A Service built with `service-thermal-hyperboost-exit-v1` leaves confirmed
HyperBoost for Battery Saver or Battery Balanced through managed's restore
recipe (the Balanced pair, an independent read that must confirm Balanced with
Automatic fans, then the battery pair) instead of storing the request and
replying Blocked. The feature implies `service-thermal-mutation-v1`, adds no
IPC operation, journals the restore setters as progress 80-83 and adds the
capability marker `service-thermal-hyperboost-exit-v1` after the performance
shortcut's. Both package readers refuse the feature and the marker by name
("The HyperBoost exit is not admitted for packaging."), so no packaged image
carries it. The recipe is source-reviewed and has not been run on a laptop.
See
[the HyperBoost exit](windows-native-thermal-mutation.md#hyperboost-exit-to-a-battery-preset-service-thermal-hyperboost-exit-v1)
for the recipe, the replies and the differences from managed.

#### Owned HyperBoost

A Service built with `service-hyperboost-v1` serves `setHyperBoost` on exact
RZ09-0581: pad-less entry with the `hyperboost-enable` pair from a confirmed
Silent, Balanced, Performance or Custom base with Automatic fans, or from
manual fans, and exit to the saved performance destination and, with the
lifecycle triggers, the saved manual fans. The feature implies
`service-thermal-hyperboost-exit-v1`, adds the IPC operation, journals its rows
as destination 100 and adds the capability marker `service-hyperboost-v1`
after the HyperBoost exit's. Native reads managed's HyperBoost ownership
journal read-only and refuses while it is pending; managed recovers an
unsettled native row through the `hyperBoost` handback family. The feature
also serves `recoverHyperBoostRestore`, which answers from managed's journal
and writes nothing, and fills the status members
`padlessHyperBoostEligibility`, `hyperBoostRestorePending` and
`hyperBoostBlockingControllers` from the metadata observation; all four are
in the managed contract at protocol 95. Both package
readers refuse the feature and the marker by name ("Owned HyperBoost is not
admitted for packaging."), so no packaged image carries it. It is
source-reviewed and has not been run on a laptop. See
[owned HyperBoost](windows-native-thermal-mutation.md#owned-hyperboost-service-hyperboost-v1)
for the gates, the journal decision and the differences from managed.

#### Display-brightness input

A Service built with `service-brightness-hid-usage-v1` serves
`setDisplayBrightnessHidUsage` on exact RZ09-0581 (`1532:02E0`), and publishes
`displayBrightnessHidAvailability`. It follows managed's
`SetDisplayBrightnessHidUsageAsync` (`ServiceControlRuntime.cs:3409-3510`) under
the thermal operation gate. Repeating a held usage answers "remains asserted"
without a write. The opposite direction is released before it is pressed. The
first press after a start releases first, because a restarted Service cannot
know what an earlier one left. Only an Applied release clears the held usage.
A press that may have reached the driver stays held and is never resent. That
covers a Failed reply, a submission that outlives its budget, and a request
dropped after its IOCTL started. Managed persists nothing for this input, and
neither does native. The feature implies `service-thermal-mutation-v1` and adds
the capability marker `service-brightness-hid-usage-v1` after owned
HyperBoost's.

Each press needs the caller to control the active interactive session. It also
needs a fresh Write capture at managed's device check, which re-checks exact
device, session, power and competing-controller admission. That capture is
asked again just before the IOCTL. A release needs no device admission, as in
managed. A fatal capture is retained and fails the Service closed. Before every
write the transport re-resolves the exact stack of the served model:

- the RzCommon control interface on `RAZER\DeviceContol`, and the
  `RzDev_02e0` virtual consumer collection
  `RZVIRTUAL\VID_1532&PID_02E0&MI_00&COL03` under the exact `1532:02E0`
  ancestor;
- each endpoint's installed driver package (`driver_trust::package::capture`,
  managed `WindowsRazerDriverApiDiscovery.Capture`);
- WinVerifyTrust of the package catalog and its members under the Microsoft
  Windows Hardware Compatibility Publisher.

`display_brightness_stack.rs` holds managed's two driver stacks, RZ09-0581
(`02E0`, `RzDev_02e0`) and RZ09-0528 (`02C6`, `RzDev_02c6`), one row per exact
model. A row's identities all come from its product ID and consumer service,
and the device search asks one row whether a device is admitted, so a control
interface of one model never pairs with the other's consumer. The Service
chooses its row once (`STACK` in `display_brightness_mutation.rs`), and its
transport and published availability use that choice. The RZ09-0528 row is
compiled into test builds only: a product build that names it does not compile.
The stage that serves the model removes that gate and chooses the row from the
admitted model; until then a test fails if the chosen row is not of a model in
`served::NATIVE_SERVED`.

The path rules (`driver_trust::paths`) are shared by every driver trust, NVML,
PawnIO and THX admission and are compared with .NET's own `Path`:
`DriverPathNativeVectorsTests` records `IsPathFullyQualified` and `GetFullPath`,
and the native replay checks each row. One deviation is stricter. `GetFullPath`
drops a period that ends a folder name and the periods and spaces that end the
last name, as Win32 opens do. Managed's PawnIO check refuses such a spelling,
but its other checks go on with the shortened path. The kernel reads a
service's `ImagePath` as written, so native gives no full path for it and
refuses it everywhere. A short (8.3) name is not expanded, where managed
expands one that exists.

No driver build or hash is allowlisted, so a compatible update that keeps the
binding and the trust is admitted. The usage then reaches RzCommon as one
type-10 Consumer Control IOCTL (`0x88883020`). Its completion is the only
confirmation the driver gives, and there is no readback.

Every Windows call runs off the Service runtime, so a stalled IOCTL never
holds it. Presses and releases run on the input's own thread, and availability
resolutions on a separate probe thread, so a release never waits behind a
probe. The driver-trust cache is locked only around its own entries, not
across WinVerifyTrust, so a write whose package trust is cached never waits
for a probe's verification. A press waits behind at most the call in progress and two queued calls,
and is refused at once beyond that. A repeat of the held usage and a release
answer without observing status first; a press that writes still takes its
fresh capture.

Stop releases a held usage before the keyboard release, within 300 ms taken
from the fans' part of the drain. A confirmed suspend releases it before the
keyboard returns to Normal mode, from what the suspend window holds beyond
the keyboard's 900 ms share. Either boundary first ends the wait of every
brightness request still waiting, at the gate or on the input thread, which
then answers status 3. Its release then needs no gate: it is queued at once,
even behind a press still running, and runs after it. So no press keeps the
gate from the keyboard release, which keeps its whole share. The input thread
keeps one queue place for such a release, so requests that timed out and wait
to be dropped never refuse it. A release that has not answered when its share
ends stays owed: until it answers no boundary queues another, and a later
press of the same direction is sent again rather than answered as still
asserted. When it answers Applied, the held usage is cleared; otherwise the
next request or boundary releases again. It may answer after Stop has
confirmed the drain. Its outcome is diagnostic only. The keyboard maintenance
step neutralizes on the first due step that finds the device verified, as
managed's does, tries a pending neutralization at most once every 15 s, and
records a failed release in the diagnostic history.

Native differs from managed in these ways, each failing safe:

- Only the RZ09-0581 stack is resolved, where managed tries each of its two.
  RZ09-0528 publishes Unavailable.
- The suspend release and the maintenance neutralization belong to the
  keyboard Driver-mode owner (`service-keyboard-driver-mode-v1`). Without it,
  a usage held across a suspend is released by the next request or by Stop.
- SYSTEM is refused as "The active interactive Windows user is required."
- A release that no press of this Service process owes, such as the key-up of
  a press the process before it sent, is refused while this process may not
  write yet. The driver cannot say whether the usage is still asserted, so the
  release is otherwise sent as managed sends it.
- A Stop or a confirmed suspend ends a brightness request still waiting, and
  its release does not take the operation gate.
- A pending neutralization is retried once every 15 s, also while the
  keyboard's record is closed or a release is in doubt.
- A press's fresh capture opens no profile store, as managed's device check
  needs none. The shared capture factory admits only `S-1-5-21-` users and
  opens their store, so the press takes its own capture instead.
- The published availability is the probe thread's last resolution, refreshed
  at most every 10 s. A status never waits on a resolution, so a changed
  availability reaches the status published after it resolves.
- With `service-diagnostics-export-v1`, the history records managed's warning
  for an Unavailable write that carries an error, and each driver-package
  rejection's stage, reason and installed state. Native records a rejection
  once until it changes; managed traces only rejections that throw.

Both package readers refuse the feature and the marker by name ("Native
display-brightness input is not admitted for packaging."), so no packaged image
carries it. `tests/data/display-brightness-hid-vectors.json` holds managed's
replies, transport usages and driver stacks.
`ServiceControlRuntimeTests.NativeDisplayBrightnessHidVectors` records them,
and the Rust tests replay them. The feature is source-reviewed and has not been
run on a laptop.
#### Keyboard lighting

A Service built with `service-lighting-v1` serves `setLightingOverride` on
exact RZ09-0581: the keyboard Off with every logo mode, through the
reviewed 03/83, 03/03, 03/80, 03/82, 03/00 and 03/02 commands (slice L1), and
Static through a Service-owned renderer on the keyboard matrix collection,
with the 00/86, 00/84, 03/0A and 03/0B commands and managed's 5 s keepalive
(slice L2), and the streamed effects on a Service-owned frame stream with
`stepKeyboardBrightness` and `setLightingRefreshRate` (slice L3), admitted by
managed's pinned semantic lighting manifest, layout fixture and validated
oracle. It classifies power inside the job
under its own admission, stores the override in managed's `manual-overrides.json`
format, reads back each setter, restores a confirmed mismatch, and stops on an
unconfirmed submission until a read-only resolution. Transitions and profile
reconciliation run no lighting yet.
The feature adds the capability marker `service-lighting-v1` last, after
display-brightness input's. Both package readers refuse the feature and the marker by name
("Keyboard lighting is not admitted for packaging."). It is source-reviewed
and has not been run on a laptop. See
[native keyboard lighting](windows-native-lighting.md) for the order, the
interim divergences and the differences from managed.

#### One-shot laptop controls

A Service built with `service-one-shot-laptop-controls-v1` serves
`applyOneShotLaptopControl` on exact RZ09-0581: the startup animation, the
function-key mode, Gaming Mode and the write-only microphone mute indicator,
through the reviewed 0F/18, 02/06, 00/08 and 18/04 setters and their getters.
It follows managed's executor: it saves managed's pending record before the
setter, reads each readable control back, and stops on an unconfirmed
submission until a read-only reconciliation. As managed's, an observation runs
it and then reports whether the record was resolved; with no client
observing, the Service runs it for the console user at its first tick and
after a lifecycle notice, at most every 15 seconds and never in low power,
each run bounded by an observation's budget. The reconciliation needs the
write lease, so a process that does not follow a clean end leaves the record
as it is ([restart continuity](windows-native-package-epochs.md#restart-continuity)).
A client that disconnects
does not cancel its request, so the request saves its own completion. A Stop
ends a running request with the Service, and its entry stays for the next
start. The write-only indicator has no getter, so, as managed's, its entry is
advisory: an unconfirmed indicator replies that its update is unconfirmed,
pauses no write, is never read back, and is replaced by the next indicator
request. An indicator entry that an earlier release saved as blocking is read
the same way, and a record for another laptop that holds only indicator
entries does not lock this laptop out. When an indicator claim that never
reached the firmware cannot be restored at once, observations and the
Service's own tick retry the restore without pausing writes, not even
briefly, as managed's do. The retry restores only a record whose bytes
still equal the claim, so a record rewritten to those same bytes in between
is restored too; as in managed's, that touches only the indicator's
advisory entry. While the
record requires
reconciliation, every native counterpart of a managed
`RequiresReconciliation` or `WritesBlocked` site
pauses with managed's reply: thermal, HyperBoost, fan, battery and lighting
requests, refresh-rate changes, display-brightness presses, the profile
triggers, the temporary-charge cancel on Battery, the lighting keepalive and
frame stream, the keyboard Driver-mode owner's maintenance and release, and
the owned HyperBoost exit at Stop, a suspend, a display-off and after the
cooling pad left.
A paused lifecycle cause runs once the pause clears, and a paused report's
reconciliation stays owed for the next report. With
`service-profile-triggers-v1` too, the saved function-key mode, Gaming Mode and
startup animation follow the power source, the application rules, the saved
profiles and the signed-in user
([Request-driven reconciliation](windows-native-thermal-mutation.md#request-driven-reconciliation)). The fan
handback at Stop still runs, unlike managed's: native reaches that firmware
handoff directly, and its writes touch none of the one-shot controls.

The feature adds the capability marker `service-one-shot-laptop-controls-v1`
after keyboard lighting's. Both package readers refuse the feature and the
marker by name ("One-shot laptop controls are not admitted for packaging.").
Native keeps its record in its own custody store. Its document is managed's, with
the run that made each request. A handback carries the
entries once, and managed takes them into its own record
([thermal history](windows-rust-thermal-history.md#native-to-managed-handback)).
Setup installs a later native build over the record only if that build has the
feature and the record's format, and nothing in the record is in doubt
([how](windows-rust-thermal-history.md#keyboard-driver-mode-record-in-setup)). The feature is source-reviewed and has not been run
on a laptop; its attended RZ09-0581 validation is a separate step.

#### Firmware compatibility override

A Service built with `service-firmware-override-v1` serves
`setFirmwareCompatibilityOverride` on exact RZ09-0581: it saves the user's
`allowUntestedFirmware` preference with managed's two reply texts, its
quarantine refusal and the active-session check, and publishes the value to the
active user. It touches no device, and on this model the value changes no
admission. The save needs no lifecycle, power or controller admission. See
[Firmware compatibility override](windows-native-thermal-mutation.md#firmware-compatibility-override-service-firmware-override-v1)
for the deviations. Both package readers refuse the feature and its marker by
name.

#### Disconnected requests

A client that disconnects cancels no mutation request, as managed runs every
handler on the listener's token (`NamedPipeControlServer.cs` 401) and watches
a disconnect only for a subscription (541). Once a mutation request is read,
the Service reads nothing more from its connection: the request runs to its
own completion or deadline, and only its reply is lost. That covers the
thermal, fan and battery requests; `SetHyperBoost` and
`RecoverHyperBoostRestore`; the four Fan Stop requests;
`SetDisplayBrightnessHidUsage`; `ReportApplicationContext`, `UpdateProfiles`
and `ReapplyChangedSettings`; the two thermal-policy requests; the
performance shortcut requests; `SetGpuClockTuning`, which finishes its readback
and commits its override after its NVML write began; keyboard lighting; and the
one-shot controls.
A recipe still waiting on its setter settles its journal row, so the store is
not fenced. A report or profile save clears the debt it reconciles, and a
reapply converges the drift it rearmed. A lighting request settles its claim
without latching the lighting doubt, starts its renderer and, with the
profile store, remembers the lighting it applied.

Each request keeps the bound a connected one has: its mutation budget, or
for the three requests that reconcile saved intent their own pace and
margin. Stop still aborts every connection task with its request in it, so
the drain's budget is unchanged, nothing a request does outlives the
Service, and an aborted request leaves its journal or record as it does when
its client is still connected. A runtime failure a request returns, from its
snapshot or its runtime, stops the Service whether or not its client is still
connected.

Two requests still end at a disconnect, where managed's run on: an
observation, after any laptop-control reconciliation it ran, and the
diagnostic export. Neither stores intent. A disconnected mutation request
keeps its connection slot until it ends.

#### Lifecycle operations

Two features serve the lifecycle requests other processes send the Service.
Each implies `service-thermal-mutation-v1`, whose operation gate the shutdown
waits on. `build.rs` appends each one's own capability marker to the native
artifact record, as it does for the other Service features.

A Service built with `service-lifecycle-shutdown-v1` serves the Tray's
`shutdownOpenBlade`, as managed's `RequestShutdown` does
(`ControlRequestHandler.cs:474-490`, `ServiceShutdownSignal.cs`). LocalSystem,
read from the token's user, is admitted, and so is a token that
`CheckTokenMembership` finds in BUILTIN\Administrators, as managed's
`WindowsPrincipal.IsInRole` does: a deny-only group or a restricted token is
not a member. Both are read whatever the caller's logon kind or session.
Every other caller gets "This operation requires an administrator.", and so
does a token whose membership cannot be read. Caller evidence that cannot be
read with the request, or at either refresh before admission, closes the
connection with no reply and no stop.

The request first waits, with no timeout, for the operation in flight. A
client that leaves while it waits cancels it, and nothing stops. Once the
operation gate is free, the pipe's state is read again before admission, as
managed checks the cancellation again after taking its gate
(`ControlRequestHandler.cs:174,185`). A pipe read retries every 20 ms, so a
client that left inside that window is cancelled then. An admitted request is
answered "OpenBlade is shutting down." (status 0). 500 ms after that reply,
the Service asks for its own STOP through SCM's STOP path
(`scm_host::deliver_stop`): the ingress revokes the origin, then the armed
stop is sent, and the existing drain runs its owned cleanup. The shutdown
adds no cleanup of its own. Only the first admitted request stops the
Service. A later one is answered the same way and changes nothing. An
uncertain write stays fenced and recorded for recovery; the drain handles it
as it would at any STOP.

A Service built with `service-session-power-relay-v1` answers the Session
Agent's `reportSessionPowerTransition`. The codec first refuses a nil
instance, a start or sequence below one and a stamp before the start, as
managed's `IpcMessageCodec` does, and closes that connection. The relay then
applies managed's checks in managed's order
(`ServiceSessionPowerTransitionCoordinator.cs:58-129`):

- the caller must be the active local interactive session ("Session
  automation reports require the active local interactive Windows
  session.");
- a report 1500 ms old or older on the Service's QPC clock, aged as of its
  receipt, or stamped after its receipt, is "unauthorized, invalid, or
  expired";
- a report from an older Agent instance, or a repeated or earlier sequence
  from the same instance, is stale;
- a report older than the newest accepted transition is refused as newer, and
  so is a suspend at that transition's stamp while it is clear.

A report that fails more than one check gets the first one's answer.

The relay answers and never applies a report. SCM's notices alone drive the
low-power gate, so a report can neither open nor end a boundary. A suspend
notice is held until its cleanup has run only in a build with
`service-keyboard-driver-mode-v1`, whose low-power owner arms that hold
(`Lifecycle::arm_suspend_hold`); the relay arms none. The relay reads the
gate without taking any lock the SCM callback takes (`Lifecycle::gate_view`),
and a poisoned lifecycle reads as no gate. The Agent instance and sequence it
last accepted are kept in its own record.

Native differs from managed in these ways:

- The shutdown waits on the thermal operation gate, not managed's
  user-request gate. A request that holds no operation gate does not delay it.
- Only the shutdown admits a caller whose logon is neither interactive nor
  SYSTEM, such as an elevated service account. Every other operation still
  closes that connection. The pipe's remote-client refusal still applies.
- An accepted report is answered at once with managed's deadline reply, "The
  notification was accepted; lifecycle completion was not confirmed before the
  deadline." (status 0). Managed waits for the lifecycle work it queued and
  answers Applied ("Synthetic Off confirmed.", "Resume notification processing
  completed.") or one of its superseded or failed replies. The relay queues no
  work, so it gives none of those.
- The newest accepted transition is the newer of the gate's last SCM notice
  and the relay's last accepted report. At an equal stamp it is clear if
  either is: managed's one gate accepts a clear that arrives second and
  refuses a suspend that arrives second at a clear's stamp, in either order.
  The refusal is therefore managed's.
- A lifecycle whose notice epoch is exhausted reads no gate, and the report
  gets the failure "Session power notification handling is unavailable."

Both package readers refuse both features by name, so no packaged image
carries them. `tests/data/session-lifecycle-vectors.json` holds managed's
replies: 15 frames recorded through `ControlRequestHandler`, 25 relay cases
through the coordinator and 7 report bodies through `IpcMessageCodec`, by
`ServiceSessionPowerTransitionCoordinatorTests.NativeLifecycleVectors`. The
Rust tests replay them and assert each deviation by its literal text. Both
operations are source-reviewed and have not been run on a laptop.

### Phase 10n ownership binding

The installed candidate's conditional firmware factory now requires a private
`Authority` port. It first obtains an opaque loaded-generation epoch, checks
its launch binding, and acquires one independent `OwnerLease`. The lease
must attest `Acquired` with that same epoch and the existing live firmware
admission. Only then can the factory construct the genuine Phase 10m worker.
`Lost`, `Releasing`, and exact-epoch `Retired` have distinct meanings.
Missing or mismatched evidence refuses the factory before hardware opening.
The installed composition supplies no authority while its independent source
is unavailable, so installed startup remains fail-closed.

The epoch token has no installed constructor. A production authority source
must retain the original process and pre-launch image binding, independently
confirm predecessor retirement, serialize ownership across replacement and
rollback, and preserve unresolved native and recovery fences. These facts
cannot be reconstructed from a PID, executable path, disk receipt, metadata
open, controller absence, local mutex, or request flag. The existing numeric
firmware epoch continues to bind session, controller, power and awake evidence.
A changed epoch or evidence loss seals this binding, even if earlier values
return. The exact RZ09-0581 selection and same-handle verification remain in
the reader before every transfer.

Shutdown revokes admission before awaiting worker retirement. The owner lease
can release only after terminal I/O, callback drain, handle closure and worker
join succeed. A pending shutdown retains the original independent lease. A native error,
failed release, or mismatched retirement quarantines it until process exit. Dropping the source retains
that fence for the process lifetime. Replacement and rollback require the
same independent authority to confirm retirement before successor acquisition.
No new source instance or process-local worker slot establishes that proof.

The managed reference paths explain the separate gates. The Service's
`WindowsVerifiedBladeDeviceProvider` owns a serialized hardware gate, while
`Rz090581FeatureCommandGate` coordinates its control and matrix sessions
within the managed process. `RazerCommandSessionGate` releases only after
successful native retirement. Provider disposal can return after its shutdown
budget while retaining a pending command and handle. Managed Setup stops the
service and checks guardian quiescence before payload activation. Its rollback
collects failures while restoring earlier lifecycle state. Those boundaries
require independent owner retirement before a successor can obtain authority.
The Rust role payloads use the same managed Setup transaction runner. The
conditional scratch receiver separately rehearses activation, fixture readiness
and commit, with payload rollback on failure.
The retained candidate verification contract binds the original process handle,
creation time, path and pre-launch build pin. Its concrete launch source and
the stronger writer-retirement gate currently belong to offline/scratch fixtures.
Native disk commitment and installed loaded-generation evidence remain separate
outstanding production gates.

Explicit in-memory fixtures exercise acquisition, loss during the real getter
reader, stale and mismatched epochs, refusal before the worker factory,
replacement/rollback refusal during unresolved retirement, and native drain
before owner release. Real Windows adapters are compiled and linked only.
One process-wide pool issues the transaction IDs 1 to 254 in pairs. The
firmware keeps its reply in a device mailbox that GET_FEATURE reads, and
neither canceling Windows I/O nor reopening the handle drains it. A request
whose SET did not take effect reads the older reply, which only the ID, class
and command tell apart, so the pool issues an ID again only with proof that no
reply bearing it can be read again:

- An ID that was never sent returns when its Reader retires.
- An ID whose correlated terminal reply was read (checksum, ID, class and
  command match; success, or a completed FAILED or NOT_SUPPORTED rejection)
  returns once a later request with the same class and command is answered.
  The firmware answers each request once, and the newer reply replaced it,
  whether the firmware keeps one reply buffer or one per command.
- An ID sent without such a reply (canceled, timed out, busy, malformed or
  uncorrelated) never returns in that process. A reopened handle proves
  nothing.
- IDs a fan record or a temporary-charge cancellation names stay pinned for
  the process: a later Reader sends them, and the journal requires a live fan
  owner's IDs to stay distinct from later battery IDs. A fan record pins them
  only once a setter may reach the device, so a fan request refused before
  its first setter, or one that prepares no record such as an Automatic
  no-op, returns them.
- A request is recorded as sent before it is submitted, and a pool whose lock
  is poisoned records nothing, so nothing is submitted.

Issue is round-robin, so a returned ID comes back only after every other free
ID. The process pool starts its round at a random ID; a fixed start would
issue first the IDs a previous process also issued first, whose replies may
still be in the mailbox. A random start makes such a collision unlikely but
cannot rule it out. So before the first job, the Service also quarantines up
to 80 IDs its thermal journal names whose replies an earlier process may have
left in the mailbox, answered or not. These are every ID of each family's
newest request and the live fan and temporary-charge owners' reservations,
then known-not-submitted requests and superseded sets (see
[thermal history](windows-rust-thermal-history.md)). IDs that only reads or
performance setters sent are not journaled, so for them the random start is
the only protection. Managed restarts its finite IDs at 1 for every reopened
session after a poisoned one; native does not, because the mailbox outlives
the handle and the process.

A read whose exchange keeps failing still spends one ID per job, so ordinary
thermal reads pause from the second in a row that was sent and not answered:
15 s, doubling with each further one up to 5 minutes (`thermal_pause`). One
missed reply alone pauses nothing, and the next poll reads again. A confirmed
read ends the pause. One pause covers the tray's polls and the Service's own
reads. So a laptop that answers again is noticed up to 5 minutes late. After a
session, power or suspend notice it is 15 s: the first unanswered read after
one waits only that long, and the next goes on where the pause was, which costs
at most one more ID for each notice. On a device that answers nothing, the 254
IDs last over 20 hours for these reads alone. Managed has no such pause, since
it starts its IDs again with each session.

A laptop without a reviewed usage pair has the pause of its
[kept collection](windows-native-model-contracts.md#transaction-ids-on-the-1f-models)
instead, and never both. It starts after the first failure, and a notice does not
shorten it. With 31 IDs, a collection that never answers is read for 1 hour and
48 minutes with Custom levels and maximum fans, 1 hour and 53 minutes with Custom
levels alone, and 1 hour and 58 minutes without Custom.

Two loops write by themselves and would otherwise try again every second or
two: the [fan curve](windows-rust-native-fans.md#entry-steps-and-hand-back) and
[HyperBoost's exit after the cooling pad left](windows-native-thermal-mutation.md#exit-after-the-pad-left).
While a request of theirs gets no reply, they wait 1, 2, 4, 8 and then 15 s
between tries, the exit at least its usual 2 s (`step_spacing`). A notice starts
that wait over in the same way. With an active
curve the 254 IDs then last 62 minutes instead of a few.

The keyboard Driver-mode owner reads `00/84` twice in 15 s with the special
keys composed, so alone it would use the 254 IDs in about half an hour. After a
step the device did not answer, its next one waits 15, 30, 60, 120, 240 and
then 300 s. The IDs then last over 20 hours beside nothing else, 10 hours
beside a client that polls, and 57 minutes beside that client and an active
curve. See [the owner's step](#keyboard-driver-mode-ownership).

One case has no wait of its own: automatic Fan Stop tries to enter once the
laptop has been cool for its set time, 30 s by default and 1 s at the least,
and only while the last adapter reading is under 15 s old, so a device that
stops answering costs it one try, or up to 15 at the 1 s setting.

The look at an [interrupted fan change](windows-rust-native-fans.md#interrupted-fan-changes) keeps
its fixed 15 s while the change is open, because every other write waits for it.
On a device that answers nothing it uses up the 254 IDs in about an hour.

- These read at once, and count when they are not answered: an ObserveState
  that asks for no live reading (the tray's "Check current state", and the
  Session Agent's one read after an unclear shortcut); the first read under a
  new read admission; and a change, with its own preread and readback. The
  tray's polls always ask for a live reading, which is how the Service tells
  them apart.
- A read that sent nothing, got a complete reply that confirms nothing, was
  canceled before its deadline or lost its admission neither starts nor
  lengthens the pause. A canceled read may still have spent an ID.
- A poll during the pause sends nothing and is answered as one whose read
  failed: with battery power, temperatures and a fan pair still inside its
  retention, over the last status. It is never shown as a fresh read and is
  not counted as a read failure.

Once the IDs are used up, a thermal, battery or temporary-charge request
refuses with its transaction-capacity reason, even when the baseline read is the first reservation to fail; read jobs
publish no reading. Pinned records no longer exhaust the pool. A fan record's
pins return once a durable row closes it: its own Automatic proof (50 or 51),
its known-unsubmitted Prepared row (6), or a newer owner's 30 or 50 row. A
temporary-charge enable's cancellation IDs return once the enable has left
every owner slot, any source-cancel claim on it is decided and its cancel has
joined. The settled pins wait in a per-Runtime queue until the next fan or
battery mutation Reader retires and unpins them, so reads and thermal requests
do not return them. A sent ID without a correlated reply stays quarantined, and
an unresolved or quarantined record keeps its pins. Measured on the in-memory
port, one process used to serve only about 12 manual fan set-point changes
(each pins 20 to 24 IDs), 14 alternations between manual and Automatic, or 30
temporary-charge enable and cancellation cycles (8 pinned cancellation IDs
each). The `pool_pins` readiness tests run longer sequences against a pool
already reduced below those budgets.
`Attempt::transfer` is the only path that marks a request sent or answered.
`transactions.rs` rebuilds the sent request to correlate its reply, which is
why the encoder guard lists it.

The replay in `tools/openblade-windows-host/tests/fixtures/get-status-v79.frames`
contains two consecutive managed codec frames recorded before the IPC80 bump.
The managed `IpcMessageCodec.WriteRequestAsync` wrote `GetStatusRequest(79, id)`,
then `WriteServerFrameAsync` wrote a successful `ServiceResponse` with the same
ID and the v79 replay status. The ID is `11111111-2222-4333-8444-555555555555`.
`observe-state-v79.frames` uses the same codec and request ID with confirmed
Performance on AC power. `subscribe-status-v79.frames` holds
`SubscribeStatusRequest(79, id)`, the correlated response and a v79
`ServiceStatusEvent` with the status revision incremented by one.

The Service status client and server now speak v95, so these three recordings
are rejection controls. `original_v79_wire_fixtures_are_rejected_before_dispatch`
replays each request in memory and checks that the installed dispatcher closes
it without a reply or a firmware read, then accepts the same request with its
version set to 80.
The installed server tests feed the managed replay into the same dispatcher
the candidate uses, including an update while the initial response is blocked.
The feed holds one latest revision and supplies both the active and inactive
views. The server rechecks the connected peer and resolves console-session
authority before selecting a view for the initial response and every event.
There are eight persistent status slots within a fourteen-connection budget.
Disconnect, inbound bytes, write timeout, publisher loss, lease rotation after
15 minutes, and shutdown release the stream and its slot.

After installed runtime admission, the startup `GetStatus` probe seeds the
subscription feed from the native read-only observer. Ordinary reads and
subscribers share that observer. The first subscription refreshes an observation
older than two seconds, and one service-lifetime poll checks for changes every
two seconds while subscriptions are open. Both caller views advance together
only when projected evidence changes. An expired observation replaces prior
evidence with unavailable status, and a fatal observer failure closes the feed.
The source reports observational metadata with writes blocked. Profile activation
and device ownership require separate admission. The offline exchange scripts
observer inputs and peer evidence over in-memory streams.

### Managed operations the installed Service does not serve

A well-formed v95 request that names a managed operation outside the
composition's typed decoder gets managed's own fallback reply: the correlated
`ServiceResponse` with `success: false`, error
`IPC request operation is unsupported.` and no body or error code
(`ControlRequestHandler.HandleUserRequestAsync`). The operation list is the
`operationFamilies` inventory in the
[managed replay contract](windows-backend-replay.md), which
`WindowsReplay_FrozenWireInventoryMatchesManagedRegistry` pins to the managed
`ServiceRequest` registry. Its 53 operations include `reportSessionPowerTransition`
and `updateProfiles`. An operation is served only when this build's features
dispatch it, so a read-only composition also refuses `setFanOverride` and the
other mutations instead of closing.

The refusal decodes only the object envelope: one `operation`, an Int32
`version` of 95 and a non-nil `requestId`, with duplicate members and serde
private member names refused. It never interprets the body, reads the status
source, opens the device or touches storage, so every caller the status
endpoint admits receives it. Unknown operation names, malformed frames, other
protocol versions and served operations that fail their own decoder still close
without a reply.

Managed reaches its fallback only after the session access policy and user
activation. Its codec rejects an invalid known-operation body before dispatch:
`NamedPipeControlServer` then replies `IPC request is malformed.` under a
fresh random `requestId` and closes. Native replies the unsupported refusal to
every admitted caller and does not validate the body. An inactive session
therefore gets the refusal where managed would send an access failure, and a
malformed body for an unserved operation gets the refusal, correlated to its
own `requestId`, where managed would send the uncorrelated malformed-request
failure. Neither path changes state.
`installed_unserved_operations_reply_with_the_managed_unsupported_failure`
contributes its actual frames to the `OPENBLADE_NATIVE_THERMAL_RESPONSES`
corpus, and the managed fact requires the unsupported reply to decode through
the v95 codec.

#### Retired managed operations

On the exact RZ09-0581 managed answers eight operations with a constant
refusal that reads no device, writes nothing and persists nothing. Native keeps
them in the unsupported list above. Nothing sends them on that model: the Tray
has no sender for `setExperimentalFeatures`, offers a resume only for an
experimental device, hides CPU tuning without a CPU capability and the
local-dimming Clear without `supportsClear`, and the two validation operations
come only from FirmwareSmoke.

| Operation | Why managed refuses on RZ09-0581 |
|---|---|
| `setExperimentalFeatures` | Retired on every model: always Blocked, "Experimental support is enabled automatically for recognized laptops." |
| `resumeExperimentalWrites` | Needs the experimental backend; the production factory builds this model, so it is always Blocked |
| `observeCpuTuning`, `setCpuTuning`, `restoreCpuTuning` | The model has no CPU capability, so each is Blocked at admission (the AMD tuning journals belong to other models) |
| `validatePadlessHyperBoostLifecycle`, `validateThermalExternalDrift` | A release Service never authorizes them: the managed assembly markers default to false and only developer builds set them (`build/Publish.ps1` for LocalDev, `build/Build-PadlessHyperBoostLifecycleValidation.ps1`) |
| `clearLocalDimming` | Managed offers the Clear only on RZ09-0510 (`02B7`) and RZ09-0509 (`02B8`), and there only with a mini-LED panel. Here local dimming is observed only and `localDimming.supportsClear` is false, so it is Blocked |

The stage that serves RZ09-0510 or RZ09-0509 must port the whole Clear: the
`0D/8F` panel query, the `07/8F` read before the write, the `07/0F` write, its
durable journal and its independent readback. Only managed's rules are native
today (`openblade_protocol::local_dimming`: the two models, the panel decoder
and the plan for one Power Mode Control byte), and nothing calls them.
`local-dimming-vectors.json` pins them to managed.

Differences from managed that stay, because the refusal is not observable to a
shipped client:

- Native replies `success: false` with the unsupported error. Managed replies
  `success: true` with a constant Blocked result, or an access failure for the
  validation and experimental-recovery requests from an unauthorized caller.
- The native refusal takes no per-operation access policy and no user
  configuration activation, and for `clearLocalDimming` it skips managed's
  controller refresh and lighting-renderer yield.
- Native has no validation-marker feature and serves neither validation
  operation. Native has no experimental backend, so its status never reports
  an experimental device or paused experimental writes.

Tripwires fail when a premise of this classification changes:
`unserved::tests::retired_managed_operations_stay_unserved_in_every_composition`
(the eight stay unserved), `the_record_keeps_the_premises_of_the_retired_refusals`
(no `supportsClear`, no CPU capability),
`status_never_reports_an_experimental_device_or_paused_experimental_writes` and
`no_native_validation_marker_feature_exists`. Serving one of the eight needs
this table reviewed against managed first.

#### Observation members of the status

Five members tell the Tray and the Agents how much of a status is confirmed.
`tests/data/status-observation-vectors.json` records managed's values
(`ServiceControlRuntimeTests.NativeStatusObservationVectors`), and the native
projections are in `service_status/observation.rs`.

| Member | Managed | Consumer | Native |
|---|---|---|---|
| `serviceVersion` | `OpenBladeProductVersion.Read`: the informational version, its revision cut to eight digits | The Tray's About page and exported diagnostics | The `OpenBladeVersion` in `Directory.Build.props`, which the build script reads and embeds (`product_version.rs`). A bound build states the version that the package scripts name, with a Nightly's channel; another build has neither a channel nor a revision to state. The build fails when the element is missing or repeated, or when a bound build names no version of this product and revision |
| `firmwareCompatibility` | `Tested` (1) for a BIOS version in `ValidatedBiosVersions`, else `ModelScoped` (4) | Diagnostics; only `UntestedBlocked` and `UntestedAllowed` change the Tray | The same list for RZ09-0581, from the BIOS version the host check read. Any other host is `Unknown` (0). It admits nothing |
| `unconfirmedWrites` | The subsystems with a write that may have been submitted and that no read confirmed | The Tray's "State not confirmed" and, without a `controlsOffReason`, "Check current state"; the Agent's profile roles hold | See below |
| `observationReason` | 1 and 2 for the first two failed probes and the first two failed reads of a verified device, then 3 for a retained power source | The Tray's transient labels; the Agents' confirmed performance | The read source's own counts of misses and failed reads (`Cadence::transient`), a write job whose own reading the laptop left unanswered included. 3 needs `service-power-observation-v1` |
| `externalPowerPresent` | Windows AC, while the device is verified, no transient reason stands and the caller holds the controls | The Tray's power label under an unclassified adapter | The same rule over the Windows power each publication carries |

`unconfirmedWrites` comes from the evidence native keeps:

- A journal row past its intent and not settled names its own subsystem:
  Performance (0, HyperBoost included), Fans (1) or Battery (2, temporary full
  charge included). Before the first capture the row comes from the journal
  read at start, so a restarted Service names it from its first status.
- An intent row whose save could not be confirmed, a journal that cannot be
  read and files of a roll that it does not explain name all three.
- A GPU clock submission that is not confirmed, or whose request ended before it
  did, names Performance and blocks writes until a read of the driver ends the
  doubt ([Writes blocked](windows-native-thermal-mutation.md#writes-blocked)).
- A lighting write in doubt names Lighting (3) for as long as it holds
  automatic lighting back, also after a read
  ([A lighting write in doubt](windows-native-lighting.md#a-lighting-write-in-doubt)).
  It blocks nothing. The Agent's Windows power mode waits only for Performance
  and its performance shortcut only for Performance and Fans, as managed's do.
- A write that its request or step still waits for, a failed save and a failed
  preparation name nothing: none is a submission in doubt. Writes stay blocked
  for the last two. A write whose request was dropped at its deadline names its
  row at once.

Four more members carry the user's saved automation, as managed
`ProfileAutomationState` holds it, from the user's first admitted step on:

- `activeApplicationProfileId`: the saved application rule that applies now.
  The Tray names it and the Agent's display automation applies its overrides.
- `effectiveLaptopBehavior`: the laptop behaviour of the published power class
  with that rule over it, unconfigured where no class is known. The Agent
  drives the function row and Gaming mode from it.
- `batteryPolicyOverride` and `batteryProtectionOverride`: the temporary charge
  limit and protection where they differ from the saved profile, else null. The
  Tray's Clear overrides uses them.

Differences from managed:

- Another user's status carries none of those four. Managed hides the profiles
  from an inactive session but leaves these.
- A row stays unsettled until a write reconciles it, so the member outlasts
  managed's, which an independent readback clears.
- Lighting does not set `writesBlocked`, where managed folds it in. The user's
  next lighting request is what ends a lighting doubt at the same power source,
  and a blocked status would disable the controls that send one.
- Managed keeps its published status while an observation is late, without a
  limit. Native shows clients the last completed observation for at most 30 s
  after it completed, and ends it at a session, suspend or resume notice (a
  power-setting notice, such as the display turning off, does not end it). See
  [a late status refresh](#a-late-status-refresh).
- Managed counts a read failure at its next observation, which the tray or the
  periodic loop asks for. A verified native device whose read failed owes the
  next one when the pause after a failed read ends, until one succeeds or the
  third fails. With an unanswering device that is about 45 to 55 s, or 18 s
  while a client polls every 2 s, where managed's third failed poll takes a few
  seconds. Writes stay open until then
  ([Writes blocked](windows-native-thermal-mutation.md#writes-blocked)).
- A read whose worker ends in an error revokes the read admission, so the
  status is unverified at once, with no reason 2 before it.
- `serviceVersion` is managed's for a Stable package (`X.Y.Z+<rev>`) and a Nightly
  (`X.Y.Z-nightly.N+<rev>`). For a local development deployment managed shows
  `65535.x.y.z+<rev>` and native `X.Y.Z+<rev>`. See
  [the version the images state](windows-native-role-build.md#the-version-the-images-state).

### A late status refresh

A status refresh that brings nothing within its second leaves its own facts
unknown. The Service then holds two views of one publication:

- **The current status** (`Snapshot`) says only what this refresh established.
  Every decision inside the Service reads it: saved intent, convergence, the fan
  curve, automatic Fan Stop, the battery reading and each write. The pending
  HyperBoost restore (`hyperBoostRestorePending`, `hyperBoostJournalSafetyBlock`)
  is the one fact it carries over, because it only blocks.
- **The client's status** (`ClientStatus`, in `service_status/client_view.rs`)
  is the form sent to the Tray and the Agents. It adds what the last completed
  observation showed, as managed's published status does.

`ClientStatus` can only be built from a status and serialized, so a retained
value cannot reach a decision. `client_view_guard_tests` keeps it that way: it
names each function that may add to the view or send a status to a client.

| Member | Shown while a refresh is late |
|---|---|
| Host message, `firmwareCompatibility` | As last observed |
| `activePowerSource` | Battery stays battery, with the user's settings for battery and the message that names saved ones the laptop does not run, unless the Service's own Windows reading says AC |
| `externalPowerPresent` | Stays true, and is cleared at once when the Service's own Windows reading fails or finds battery power |
| `potentialControllers`, `controllerDetectionWarning` | As last observed, as in managed: a reply to `observeState` then shows no warning that the controllers are unknown now, and the Service still refuses what needs that check. A controller named there also shows convergence paused |
| `unsupportedLaptop`, `displayBrightnessHidAvailability`, HyperBoost eligibility and its blocking controllers | As last observed |
| `fanStopStatus` | As last observed, with the guardian's current state. `canStop` follows everything a Stop needs now except the late evidence |
| `writesBlocked` | The current status's own blocks, over the power facts shown here: battery, or external power that Windows still confirms, blocks nothing by itself |
| `controlsOffReason` | Always the current status's own |

Where a client can still see a difference from managed:

- While a refresh is late on battery, convergence shows that power is not
  settled where managed keeps its last state.
- A Stop that is offered is refused until the next completed refresh.
- Once the last observation is 30 s old, or when the Service's own Windows
  reading fails, an unnamed charger is unconfirmed and `writesBlocked` is true,
  where managed keeps its flag until its next observation. What waits for it
  (automatic THX settings, the performance shortcut, the mute lights and Fn
  input) waits for the next refresh.
- Without a Windows reading, a completed refresh on AC shows an unknown source
  where managed keeps the last class.

## Compile the installed service launch boundary

The standalone Windows host workspace has a separate `openblade-windows-service-candidate`
binary with common installed-service-candidate runtime and an explicit
service-metadata-only-v1 composition. It compiles separately
from both fixtures and accepts no process arguments. The SCM callback must supply only the service name
`OpenBlade`. Startup checks the exact quoted image command for
`<Program Files>\OpenBlade\OpenBlade.Service.exe`, automatic own-process
registration, the LocalSystem token, session zero, and the same nonzero PID from
SCM in `START_PENDING`.

```powershell
cargo +1.99.1 check --offline --locked --manifest-path tools/openblade-windows-host/Cargo.toml --features service-metadata-only-v1 --bin openblade-windows-service-candidate
```

The metadata entry authenticates the original signed package, exact role image,
compiled identity, current/frontier and submission before publishing a launch.
Its v2 artifact grants Service private custody and metadata-only recovery;
the combined Agent retains the same actual Cargo features with capabilities
none. V1 bytes retain their schema and exact commitments. V1 cleanup can
retain its original public-read/no-unprivileged-write custody descriptor only
with complete matching drains; it gains no abandonment privilege.

Metadata production excludes the real firmware and HID acquisition constructors
at compilation. The separate service-hardware-compile-check composition covers
those constructors without granting metadata-only recovery. Firmware observation
remains unavailable; installed status reports truthful hardware fields.

Recovery authenticates the old artifact and holds epoch writer, original
exclusive custody and the same independent owner/writer.lock in that order,
through proof and retirement publication. Only authenticated v2 metadata artifacts
can classify valid unmatched launches as abandoned metadata. Paired drains stay
distinct. Malformed evidence refuses retirement, and so does unresolved owner
history, except a crashed thermal producer whose exit the reacquired custody
proves; that generation is handed to managed, as
[thermal history](windows-rust-thermal-history.md#native-to-managed-handback)
describes. Immutable proof snapshots (v2, v3 with thermal history, v4 with a
handback) bind the complete attempt-set dispositions and independently
validated owner chain. Public readers may still block legacy
custody. Recovery preserves descriptors, launches, drains, counters, snapshots
and partial staging evidence. The separate endpoint seam
requires the installed ACL, caller admission, and a successful correlated v95
`GetStatus` response with a status snapshot on `OpenBlade.Service.v2`, bound to
the admitted PID. The candidate publishes `SERVICE_RUNNING` only after that
evidence. Setup's external probe still runs afterward. The fixture endpoints
and their scripted status have separate roles.

### Protected path pins

The Service opens its ProgramData custody, the native package store, the owner
store, the mailbox and the configuration roots through
`windows_protected_path::pin_root`. It retains a handle on the drive, every
ancestor and the leaf directory, and the caller checks each one's owner and
DACL against its policy. Every handle also refuses reparse points, a changed
volume and, at the drive, a SUBST redirection. The caller then requires NTFS
and checks the records it opens below the leaf.

Each pin protects something different (#1022):

- The drive and every ancestor, including `C:\` and `%ProgramData%`, are held
  with only `READ_CONTROL`, `FILE_READ_ATTRIBUTES` and `SYNCHRONIZE`. NTFS
  neither checks nor records sharing for that access, so a standard user who
  holds one of these directories sharing nothing cannot fail or delay the pin.
  The handle still reads the owner, DACL, attributes, volume and final path,
  and it can be the parent of a relative open, as the mailbox anchor and the
  candidate scratch ancestor are.
- The leaf is held for reading and denies delete sharing, so nobody can rename
  or delete it while it is held. A holder of the leaf that shares nothing makes
  the pin fail with a sharing violation, which stays contention.
- The held leaf also protects its real ancestors. NTFS refuses to rename a
  directory while any handle below it is open, whatever that handle's access,
  and refuses to delete a directory that is not empty.
- Until the leaf is open, any held ancestor can still be moved by anyone with
  DELETE on it or DELETE_CHILD on its parent. The chain can even be rebuilt so
  that the leaf's path is right but a held ancestor handle is a directory that
  was moved aside. The ancestor policies admit only trusted principals with
  those rights. After the leaf opens, `pin_root` requires the leaf's final path
  to equal the requested path and every held ancestor's final path to equal
  its prefix, so either change refuses the pin, as does a short-name spelling.
  Only ASCII letters compare without case, so a path whose other letters
  differ in case from the disk is refused.

The current-user battery report and Agent diagnostics pin their Local AppData
and System32 paths the same way in `openblade-platform-windows`
(`custody::pin_directories`), without owner or DACL checks. A Users-readable
leaf, such as the public native root, can still be held; see
[native origin status](windows-native-origin-status.md).

### Rehearse startup before payload commit

`SetupCommandRunner.RunAsync` activates the payload, starts the Service and
checks its health before calling `SetupPayloadTransaction.CommitAsync`. The
scratch Setup receiver rehearses that order with a private readiness exchange.
Activation verifies the live Service and Session Agent files against the
authenticated package claim and publishes `candidate-package.startup.json`
while those files and the active deployment binding are retained.

The explicit fixture build pins the Rust receipt verifier by SHA-256. Setup
opens that image in the protected scratch tree, retains it across direct launch
and commit, and verifies the returned process handle, creation time, and image
path. The verifier derives the issuer PID from the connected local pipe peer,
then retains the process and reads its creation time and fixed scratch image
path. It checks that generation, the receiver image, the active binding and the
launch secret against the original broker launch evidence for the deployment
request. Setup passes the secret through the verifier's inherited stdin. The
observation channel exposes only the commitment to the test harness.

The verifier checks the provisional receipt and both role images before
replying on the protected first-instance pipe. Setup waits for the child to
reserve that first instance before connecting. The two exchanges bind the same
deployment request and startup commitment to distinct challenge IDs and steps.
Each side checks the peer on that connection. Setup retains the verifier
generation through readback and rechecks it just before publishing the committed
record. A standalone reader can inspect committed bytes only. The issuer proof
is scoped to the standard-token fixture and its trusted launcher and binaries
in the same-user scratch tree.

The verifier releases its record and role handles after accepting readback.
Setup independently rechecks both roles and the claim, retires the exact startup
record, and publishes `candidate-package.committed.json` by retained-handle
rename. A pre-publication failure rolls back the activated tree and restores the
prior receipt when present. A dead receiver or changed generation invalidates
the startup exchange. The committed reader still requires its separate phase
and commitment.

A Windows install rehearsal needs evidence that Burn authenticated the package
and the live Setup launch, and that SCM started the intended signed service
generation. Capture a trusted binding from SCM's process object to the actual
loaded image and its authenticated role identity, plus the private pipe peer
and same generation through Setup readback and publication. Verify production
endpoint admission only after commit, and observe registered lifecycle and
prior-install restoration when pre-commit readiness fails. Reboot and
interrupted publication need an authenticated recovery rehearsal. In the
scratch rehearsal the verifier is the launched process and the Service and
Session Agent role images are checked as files.

Managed Setup has a separate process observation seam for an explicit fixture
handoff. It duplicates the original Windows launch handle once. Each read uses
that same process object to confirm its PID, creation FILETIME, exact image path
and that it has not exited. Closing the caller's handle does not affect the
retained duplicate. A live observation is a snapshot and does not attest to the
loaded image bytes.

The offline Setup fixture supplies the expected Service-role length and digest
from a separate source before staging. Setup retains the local NTFS ancestor
handles without delete sharing and the exact image without write or delete
sharing. It checks the held objects' identities, paths, reparse status and ACLs,
and hashes the image through the same bounded read handle. The trusted fixture
launcher receives the pinned path and returns the original launch handle. The
combined `ISetupRetainedCandidateLaunch` rechecks both pins at the readiness
boundaries and rejects loss of either.

The fixture test launches a scratch copy of the Windows command interpreter.
Its build expectation is fixture authority only. Installed activation still
requires authenticated Service-role evidence from the package and a trusted
handoff for the actual SCM launch.

A separately authorized disposable VM must confirm the actual SCM callback
arguments, LocalSystem session, image command and PID availability in
`START_PENDING`. If SCM omits the PID, the candidate rejects the launch until
there is another independent binding. Once the installed providers are
integrated, verify the typed probe, stop and endpoint retirement, restart, and
rollback in that VM before any payload admission.

## Run the isolated test

Use the pinned Rust toolchain, Windows MSVC tools and the repository's .NET SDK. From the repository root in PowerShell:

```powershell
Push-Location rust
try {
    $manifest = '../tools/openblade-windows-host/Cargo.toml'
    cargo test --locked --manifest-path $manifest
    cargo build --locked --manifest-path $manifest
} finally {
    Pop-Location
}
$env:OPENBLADE_RUST_DEV_HOST_EXE = (Resolve-Path 'tools/openblade-windows-host/target/debug/openblade-windows-host.exe').Path
dotnet restore src/OpenBlade.Tray/OpenBlade.Tray.csproj
dotnet test tests/OpenBlade.Tray.Tests/OpenBlade.Tray.Tests.csproj --filter FullyQualifiedName~RustReadOnlyHostTests
Remove-Item Env:OPENBLADE_RUST_DEV_HOST_EXE
```

The integration tests launch their own foreground processes and assign fresh pipe IDs. To run the host interactively, invoke the executable with `foreground <id>` or `foreground-background <id>` and a 32-character lowercase hexadecimal ID. Use a fresh ID generated with `[Guid]::NewGuid().ToString('N')`. It prints `READY` after successfully claiming `OpenBlade.Rust.ReadOnly.Dev.<id>`. Send a newline or close its input to stop. The latter mode exercises inactive-session projection for an admitted same-logon client.


## Drive the runtime replay

Run `foreground-replay <id>` with a fresh development pipe ID. After `READY`, send one lowercase `n` to standard input for each step. With an interactive console, press Enter after each `n`. Close standard input to stop. The test harness controls the replay clock through these ordered steps. Pipe reads and subscriptions do not advance it.

| Revision | Input | v95 status |
| --- | --- | --- |
| 1 | Initial synthetic startup | Plugged-in profile, unknown function-key readback, writes blocked |
| 2 | Recovery getter returns no value | Readback stays unknown and the in-memory intent stays pending |
| 3 | Battery power observed | Desired performance comes from the battery profile. Confirmed performance stays unknown |
| 4 | Recovery getter reports Multimedia Keys | The observed mode becomes visible. The requested Function Keys intent stays as a tombstone |

The recovery inputs follow the managed restart cases in `service-runtime.json`. The existing Rust recovery reducer plans the getter and computes the settlement. The controller applies that settlement to its one-entry in-memory journal. Before the battery observation, the script cancels a recovery read and delivers its stale result. Neither event changes the snapshot or journal. The performance policy selects the battery preset from the fixture. The writes block stays set after settlement, as the replay omits the full observation that could lift it.

Each v95 subscription starts at the latest snapshot and can receive newer revisions. The stream keeps only the latest pending snapshot per receiver, so slow subscribers may skip revisions. Reconnect starts at the latest revision without repeating earlier effects. v51 uses its existing passive projection.

This phase exercises the startup recovery and power-profile paths with scripted observations, a fake journal and no transport setter. Full startup and run-marker orchestration, protected storage and its recovery gates, native observation and command execution, session ownership, and the remaining profile and feature paths still need parity work.

## Drive the durable configuration replay

The same Windows interoperability suite runs the durable scenario against the foreground host. The first process creates a fresh fixture directory with a host-generated ID below the Windows Local AppData known folder's Temp directory. It prints `ROOT <fixture-id> <file-identity>` for the harness, seeds the original three managed documents from the [configuration fixture](windows-configuration-recovery.md), and inspects them from disk before preparing status or claiming the pipe. The C# harness holds the fixture directory open without delete sharing until both processes finish. The fixture root and endpoint IDs are independent.

| Invocation | Behavior |
| --- | --- |
| `foreground-durable <pipe-id>` | After `READY`, one lowercase `n` commits the second managed aggregate. v95 publishes the new requested charge limit only after the writer verifies the commit and the startup inspector independently reads the committed bytes. |
| `foreground-durable-restart <pipe-id> <fixture-id> <file-identity>` | Reopens the pinned namespace read-only, verifies the root identity and inspects the exact stored documents before opening the pipe. |
| `foreground-durable-interrupt <pipe-id>` | One lowercase `n` injects an error after the profile replacement and before restoration. The process exits with the sidecar and remaining artifacts intact. A fresh restart refuses before readiness or pipe creation. |
| `foreground-profile-bootstrap <pipe-id>` | Builds the typed 80 percent battery policy and default Fan Stop settings over the managed fixture, commits to an empty root, and reads back the current aggregate before publishing status. |
| `foreground-profile-migrate <pipe-id>` | Seeds a synthetic schema 24 aggregate, decodes the 77 percent charge policy and saved Fan Stop settings, and commits the current schema 28 against the exact inspected preimage. The managed oracle checks that each cutoff rises by 10 °C up to 100 °C and that the other settings survive. |

The original replay reports an 80 percent requested charge limit before the step and 75 percent after the commit and restart. The profile modes report 80 percent for bootstrap or 77 percent for migration, including on restart. All modes use the existing synthetic recovery reducer with an unavailable getter result. Confirmed battery state stays unknown, writes stay blocked, and v51 keeps its passive fixture projection. The standard input command advances this fixture only. The pipe still refuses mutations.

The original replay compares the managed documents byte for byte. The profile modes compare JSON values with the managed bootstrap and migration oracle, verify marker digests over the emitted bytes, and check that restart preserves those exact bytes. The Rust serializer uses its own formatting and member order. The interruption test keeps the original marker visible, verifies backup and stage contents, and compares every retained artifact before and after refusal. It also rejects a changed root identity, a path argument and a directory junction. Successful runs end on standard input EOF. The managed harness removes its fixture after the processes exit. If driving the modes directly, use a fresh pipe ID each time and remove the reported fixture directory after inspecting the result.

The executable can write only a newly created fixture root. It pins plain directory components below the Windows known folder on a fixed drive and creates the fixture relative to the pinned Temp handle. It uses fixed filenames and embedded fixture data. A single worker runs the transaction while the pipe can still serve the cached snapshot. Shutdown joins an accepted transaction and surfaces any failure. The read-only restart gate accepts the two original complete aggregates and the two current aggregates generated by the explicit bootstrap and migration modes. It verifies the marker hashes before decoding the battery policy and Fan Stop settings. A damaged, older, or unexpected snapshot causes startup refusal and stays on disk. The private pipe reports the requested limit, and the managed oracle and process tests compare the migrated Fan Stop document. The remaining profile and preference fields must match the managed fixture. Schema 1–23 and profile-only migration, model-specific validation, and persistent overrides remain outside this slice. This developer boundary relies on the test account controlling its temporary files. Production still needs protected path and ACL admission, coherent snapshots and cross-process ownership, specialty journal integration, operator recovery, and native owner takeover gates. The interruption is injected and provides no evidence about sudden power loss.

## Compose battery policy with a migrated profile

Run `foreground-battery-profile <id>` on a fresh private pipe. The host migrates
the same managed schema 24 fixture before readiness. It loads that verified
profile into the scripted RZ09-0581 controller. The 77% saved limit, the
controller's 80% getter result, and the temporary override are separate.
The existing v95 `updateProfiles` request accepts only a charge-limit edit
against the otherwise unchanged fixture. As in the managed service, it stores
the profile without a setter and clears a temporary limit only if equivalent.
The existing battery operations require the battery scenario's fresh admission
and exact readback. A lost acknowledgement keeps the prior confirmed and
requested values visible with a pending write. A scripted getter can settle
the request without another setter.

With `foreground-battery-profile-interrupt <id>`, the first accepted profile
edit interrupts the same transaction after profile replacement and before
rollback. If the prior configuration cannot be verified, the process retains
the last verified saved policy, blocks further writes, and preserves the
sidecar and staged data. Independent battery observations still settle any
pending hardware result. A new
`foreground-battery-profile-restart <id> <root-id> <file-identity>` process
opens only a verified current snapshot and refuses unresolved artifacts before
claiming the pipe. On successful restart, the script supplies a fresh
independent device baseline. Temporary intent has process lifetime.
These modes own no hardware, and the restart mode has read-only configuration
access. Other profile edits, production recovery, and ownership transfer remain
outside the scenario.


## Exercise temporary full charge

`foreground-full-charge <pipe-id>` starts the unified foreground host with a
private migrated fixture and no profile writer. The existing v95
`setFullChargeOverride` request exercises the exact RZ09-0581 recipe through
encoded scripted Power Mode Control reports. Enable and cancel confirm the
override and unchanged charge cap and protection independently of the setter
reply. The fake also exercises an unavailable flag, firmware completion, a
battery-power enable refusal, an unrelated Power Mode Control bit, and a
lost SET response. Reconciliation requires both readings and performs no
setter. A completed one-shot is retired in memory. The managed client test
checks that every saved configuration file keeps its original bytes.

This mode uses a private pipe and an inert device. Production integration
still requires Windows owner, lifecycle and fresh exact-device write admission
and physical verification of the native host.

## Exercise standard battery policy

Run `foreground-battery-parity <id>` on a fresh private development pipe. The
same-logon v95 client can send `setBatteryPolicy` and `setBatteryProtection` to this
mode. All other mutations are refused. v51 keeps its passive status projection. The
foreground, runtime replay, and SCM modes keep their existing refusal behavior.

The fake device represents the RZ09-0581 (1532:02E0) [reviewed battery command
table](../src/OpenBlade.Protocol/Fixtures/Rz09_0581_02e0_3_01_BatteryProduction.json).
It starts at 80% with protection on and a confirmed inactive temporary-full-charge
flag. The capture-backed thresholds are 50% through 80% in five-point steps.
Protection off uses its dedicated typed setter. Turning protection on from off sets
the configured limit in one operation. A scoped limit change requires protection to be
on and the current and requested limits to be admitted. An unknown
temporary-full-charge flag blocks new policy writes on this query-capable path.

The scenario loads the baseline profiles from test-owned storage. Direct requests
update temporary intent after independent confirmation and leave the saved profile
intact. After a lost acknowledgement, the confirmed snapshot and committed intent stay
separate from the pending request. A fresh read-only observation may commit a matching
pending intent. An unavailable observation leaves it pending, and a mismatch publishes
the observed state without replaying the request. If the source changes while a request is unconfirmed, the next successful
observation selects the new profile without committing the old request or issuing
a setter.
On reconstruction from the same
saved profile, scoped overrides and pending intent are absent. Startup in this harness
observes state without applying a profile.

After `READY`, stdin accepts one lowercase `n` for each fixed scenario step. Use the
v95 status stream to observe the step before sending the next request.

| Step | Effect |
| --- | --- |
| 1 | Arm cancellation before the next eligible fake setter. The canceled request closes without a result or a write. |
| 2 | Arm a lost acknowledgement after the next eligible fake setter takes effect. |
| 3 | Run one read-only observation to reconcile any pending intent. |
| 4 | After recovery, select the battery profile and reconcile protection. The global limit override remains. |
| 5 | Select the USB-C profile through the same battery-only transition. |

The managed runtime test and Rust fake-device tests cover the same standard operation
sequence. The tray test checks the typed results and current status through the real
C# client. The scenario has no HID transport or production storage. Temporary full
charge, RZ09-0528 and source-reviewed model paths, real power and device admission,
and the rest of the full-service transition remain separate work.

## Exercise a standard performance override

Run `foreground-performance-parity <id>` on a fresh private development pipe.
The same-logon v95 client can send `setPerformanceOverride` with Balanced or
Performance, a temporary or persistent lifetime, or an explicit null to clear.
The scenario fixes the RZ09-0581 (1532:02E0) on full adapter power with Automatic
fans. It starts at Balanced, with no HyperBoost or manual fan ownership. The
[exact-device thermal capture](../evidence/legacy-captures/decoded/rz09-0581-pid-02e0-bios-3.01-thermal-write-validation-fixture.json)
records the pair and its independent readback.

The controller reads both thermal channels through the scoped coordinator check
and the port's own preflight. If the first read already matches, the operation
returns Applied without a setter. Otherwise the fake device receives the
destination's two `0D/02` commands in channel order and must echo each payload
exactly. Independent `0D/82` reads must agree before the confirmed preset changes.
Performance uses `01010200` then `01020200`. Balanced uses `01010000` then
`01020000`. The selected path leaves the fans on Automatic throughout.

The operation stores a persistent override before attempting hardware admission
or a write. A temporary override clears the persistent slot and changes in-memory
intent. Clearing returns to the saved profile without editing it. A canceled
request can leave accepted intent in storage while the last published snapshot
stays unchanged until the next publication. The test store survives controller
reconstruction in the Rust tests. Each new foreground process starts with a
fresh store.

After `READY`, send one lowercase `n` for each fixed step. Wait for the status
event before sending the next request.

| Step | Effect |
| --- | --- |
| 1 | Arm cancellation before the first eligible setter. The request closes without a result and submits no command. |
| 2 | Arm a lost echo after the second setter changes the fake device, and fail the immediate reconciliation read. The result is Failed and performance writes stay blocked. |
| 3 | Observe the fake device read-only. Matching readback publishes the preset and clears the block without replaying either setter. |

The managed runtime oracle checks the typed operation, storage order and
observed outcomes separately from the Rust replay. The tray test uses the
existing `ServiceClient` and v95 status stream. Rust tests also check the
exact payloads and partial-pair failure. Native admission, durable production
configuration and restart recovery, power-source transitions, other presets,
Custom, HyperBoost, manual fan ownership and handback, Guardian, and other
thermal routes remain outside this scenario. The installed service remains
the only live owner.

## Exercise ordinary fan ownership

Run `foreground-fan-parity <id>` on a fresh private development pipe. The
same-logon v95 client admits a persistent Fixed 4,000 RPM fan override. The
scripted RZ09-0581 (1532:02E0) starts in Performance with Automatic fans and
full adapter power.

The typed recipe follows the [managed port trace](../tests/Fixtures/Parity/rz09-0581-ordinary-fan-transitions.json).
Entry changes both fan selectors to manual while retaining Performance. A
paired getter confirms that state before either RPM target is submitted.
Handback changes only the fan selector pair. Fresh adapter checks precede
each write in both transitions. A repeated Fixed request on confirmed manual
topology sends the two targets directly because the getter cannot report the
requested RPM.

The host stores the Fixed request in memory and publishes the firmware's
Automatic or manual topology separately. Confirmed manual topology alone
does not establish ownership. Handback requires an owned, confirmed manual
state and current synthetic admission. A split or unavailable read preserves
the last confirmed topology and gates further writes after possible submission.
Read-only reconciliation never grants ownership or replays the saved request.

After `READY`, send a lowercase `n` for each step and wait for its status event.

| Step | Effect |
| --- | --- |
| 1 | Invoke synthetic lifecycle handback. Preserve the saved Fixed request and Performance. |
| 2 | Arm a lost reply after the first selector changes. |
| 3 | Read the split pair without issuing a write. |
| 4 | The scripted device restores the Automatic pair externally. A read-only observation clears the block. |

Native lifecycle integration still needs current owner-epoch continuity, fresh
controller and prior-authority cleanup admission, and durable production
recovery. This mode uses only the private foreground pipe, scripted device and
process-local intent. Fan Stop, HyperBoost and other presets or models are
outside its scope.

## Compose durable profiles with thermal replay

`foreground-thermal-profile <pipe-id>` loads the migrated configuration used by
the battery/profile scenario. One private pipe serves battery, profile, standard
performance and ordinary Fixed fan operations. The scenario guard serializes
these effects and publishes one status revision. The thermal recipes use the
existing exact-device scripted transports. The bounded composition runs at
full-adapter power with an Automatic baseline. Fan entry and handback require
confirmed Performance. Fixed entry also requires a fresh Automatic fan pair.
A manual pair observed during reconciliation stays outside the entry recipe.

The C# client exercises preset cancellation, explicit preset selection, Fixed
entry and owned Automatic handback. A lost final fan response leaves the last
confirmed topology visible until a later getter reads the pair. That observation
does not acquire ownership. The durable battery profile edit remains separate
from temporary battery and thermal requests. The temporary Fixed intent stays in
memory through handback. `foreground-thermal-profile-restart <pipe-id> <fixture-id>
<file-identity>` loads the verified profile from disk with a fresh scripted device.
Production override persistence and device recovery are separate work.

`foreground-thermal-profile-interrupt <pipe-id>` interrupts the same profile
transaction while the fan write is unresolved. Quarantine blocks further mutations
while a read-only fan observation can still resolve the device state.

## Private CPU temperature worker

The development host crate tests the CPU worker supervisor over an in-memory
duplex stream and a Windows-only protocol fixture behind the
`cpu-worker-fixture` feature. Both use the managed worker's 8-byte request and
20-byte reply formats. Readiness consumes a sequence without producing a
sample. Sequence numbers continue across worker replacement. A reading rounds
up and ages from its own request.

A caller may stop waiting for initialization while the worker continues under
its own startup deadline. A timeout after a send attempt, cancellation during
an exchange, or a terminal reply retires the stream. Replacement requires
confirmed exit and any retry cooldown. Unavailable readings never reuse a
temperature.

The fixture launcher supplies the absolute image path and an explicit stdio
handle list to `CreateProcessW`. Windows assigns the child to the unnamed,
non-inheritable kill-on-close job as part of creation. The launcher releases the
private pipe stream to the supervisor after creation and pipe registration
succeed. Each pipe is a first instance with a protected DACL for LocalSystem
and its creating owner alone, and its client must be this process. The parent uses overlapped I/O and the child writes only two typed
replies. Standard error goes to `NUL`. The original process handle must signal
before replacement. The stop deadline bounds the caller's wait, while the
observer retains the handle and keeps checking after a timeout or a failed
wait. A one-shot thread-pool wait on the process handle wakes the observer,
as managed `WaitForExitAsync` does, so nothing wakes while the child runs. A
failed check, or a wait that cannot be registered, is retried after 10 ms,
doubling to once a second. Diagnostics distinguish the native launch or I/O stage from the
exit-observation stage.
[Process creation attributes](https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-updateprocthreadattribute) ·
[Job objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects) ·
[Process handle waits](https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-waitforsingleobject)

Run the CPU worker unit tests and the no-image test on Windows with the pinned
toolchain. Run the ignored smoke separately in the ordinary-user sandbox. It
copies the Cargo-built fixture to a fresh task-owned directory and launches it
once.

```powershell
$manifest = 'tools/openblade-windows-host/Cargo.toml'
cargo +1.99.1 test --offline --locked --manifest-path $manifest --features cpu-worker-fixture --lib cpu_worker
cargo +1.99.1 test --offline --locked --manifest-path $manifest --features cpu-worker-fixture --test cpu_worker_windows
cargo +1.99.1 test --offline --locked --manifest-path $manifest --features cpu-worker-fixture --test cpu_worker_windows -- --ignored --exact exchanges_with_an_inert_job_owned_fixture
```

The fixture returns a constant synthetic value and the development host has
no CLI mode that launches it.

### Installed CPU temperature

`service-live-readings-v1`, which now also implies `driver-api-trust`,
supervises the installed helper with the same supervisor and transport
(`cpu_worker::windows::InstalledLauncher`, `installed/cpu_temperature.rs`):

- **Helper.** `%ProgramFiles%\OpenBlade\OpenBlade.CpuTemperature.exe
  --worker`, created inside its kill-on-close job, with the Service's
  environment as managed `Process.Start` gives it. Standard error goes to
  `NUL`; managed leaves it inherited. The launch path has no `\\?\` prefix.
  The directory is resolved for each launch, so a failure there is a failed
  start, retried after the back-off.
- **PawnIO admission.** Before every launch the Service runs a port of
  managed `PawnIoRuntimeAdmission.VerifyAvailable` (`pawnio.rs`, which the
  Fan Stop guardian also compiles):
  SCM Connect and service QueryConfig/QueryStatus, a demand-start kernel
  driver bound to `PawnIO.sys` in a `pawnio.inf_amd64_*` DriverStore
  package, `PawnIO.cat` trusted under the Microsoft Windows Hardware
  Compatibility Publisher with the driver as its member, exactly one present
  `ROOT\PawnIO` device bound to the service and its hardware ID, and a
  running service. Every step only reads. Managed runs this check only inside
  the helper, which still runs its own; a refusal here launches nothing and
  counts as a failed start. The driver's file version is not read.
- **PawnIO setups before 2.1.0.** The same admission also takes managed's
  older layout ([CPU temperature source](so6120-cpu-temperature-source.md),
  `pawnio/legacy.rs`): an auto-start kernel service whose
  `ImagePath` resolves to exactly `%ProgramFiles%\PawnIO\PawnIO.sys`. This
  layout has no package catalog, so the driver file itself must carry a
  trusted signature of the Microsoft Windows Hardware Compatibility
  Publisher. The vendor signs first, which leaves Microsoft's signature
  nested, so the first four embedded signatures are checked one by one
  (`driver_trust::windows::verify_embedded_signature`); an untrusted or
  unrelated one neither satisfies the check nor hides a trusted one. A
  missing driver file and a present `ROOT\PawnIO` device beside the service
  are refused, each with managed's text. A stopped service of this layout is
  installed but not started, never absent. Every other configuration keeps
  the checks and messages above, except that an auto-start kernel service
  whose path does not resolve is refused for its path, as managed refuses it.
  The helper opens PawnIO by its device name, so nothing after the admission
  depends on the driver's path, a catalog or a package version. The installed
  helper admits this layout only from the release whose managed admission
  does; an older helper still refuses it, and the temperature stays null. No
  2.0.x installation has been tested, and no native test calls Windows for
  the signature settings.
- **Reads.** The reader runs on a task of its own, never on the HID read job.
  An observation's sample starts beside the job, and the observation waits
  for it as for the GPU's: at most 250 ms after its own reading and never
  later than 500 ms before its deadline. Managed waits for its sample up to
  the 1 s read timeout, so a reply slower than 250 ms after the HID reading
  is published there and is null here. One sample runs and one request may
  wait; any further one gets null, where managed waits up to 1 s for its
  semaphore. A started sample is not cancelled when its observation stops
  waiting, so a slow reply does not retire a healthy helper; managed retires
  it when its caller cancels. A value above the codec's 115 C bound is
  published as null.
- **Failures.** A refused PawnIO, a helper that cannot start, a cold start,
  a timeout, a malformed or terminal reply, an exit mid-read and the
  back-off all publish null. Supervisor and launcher diagnostics are kept
  but not exported, where managed traces them into its diagnostic history.
- **Stop and suspend.** Stop drops a running sample, which retires its
  helper without waiting, and ends the task. Suspend changes nothing: with no
  requests the helper exits on its 10 s idle timeout and a later sample
  starts another.

The native Service has no fan-curve or Fan Stop loop, so the CPU temperature
feeds no thermal policy; the installed thermal policy still needs fresh
sample evidence before it may use one. The live-readings image stays refused
by its marker. The reader has not been run against the installed helper or
compared with the managed Service on the device.

## Replay a power-source profile transition

Run `foreground-power-profile <pipe-id>` with a fresh ID. The private host loads
the same migrated profile documents as the thermal replay. Each stdin `n`
advances one scripted lifecycle or effect step. The C# ServiceClient reads and
subscribes on the private pipe. Only the script can apply effects in this mode.

Windows external power starts as ExternalUnknown. The existing scripted adapter
query confirms a source after two matching known adapter states within five
attempts. Conflicting known states stop classification, even when both supply
enough power. The last external profile can stay visible with writes blocked.
Battery and limited adapter notifications select their saved profiles for
display. Their preset command and thermal admission are outside this replay.

A limited-power notification supersedes a pending full-adapter effect. The old
callback remains stale even after another full-adapter notification. The current
effect applies the saved Balanced preset directly from confirmed Performance
with a freshly observed Automatic pair. Scripted adapter reads guard the two
typed channel setters. Independent readback confirms Balanced and the stored
profile documents remain byte-for-byte intact.

Run `foreground-power-profile-uncertain <pipe-id>` to lose the final setter
response and immediate readback. The previous confirmed preset stays visible.
A newer limited-power notification cannot consume its transition while the
write remains unresolved. A later getter settles the preset without replaying
a setter. A fresh notification can then select the limited-power profile.

Live Windows notification delivery, protected recovery, and exact-device
preflight and submission through the production lifecycle are separate gates.
The broader lifecycle also needs owned HyperBoost and fan handback, the
appropriate battery and limited-power preset recipes, and session admission.


## Replay keyboard Off

`foreground-lighting-off <pipe-id>` admits the existing v95 keyboard Off
override on a scripted RZ09-0581 (1532:02E0) with no owned renderer. The
saved profile selects Off, so clearing the override selects that same
profile setting. The fixture records persistent and temporary intent in
separate process-local slots. A temporary override clears the persistent
slot. The profile documents remain byte-for-byte intact.

The managed port and Rust replay use the scoped brightness getter, the
port's preflight getter, the zero-brightness setter, its verification
getter, and the final scoped getter. A scoped zero skips the setter.
The independent logo observation remains separate. Nonzero keyboard
brightness leaves the active effect unknown. No renderer is acquired.

After `READY`, send one lowercase `n` per step and wait for the status event.

| Step | Effect |
| --- | --- |
| 1 | An external controller restores nonzero brightness. New Off intent can be stored while writes are blocked. |
| 2 | The controller leaves. The next setter's port verification sees zero, then the final scoped getter loses its response. |
| 3 | A read-only getter still observes nonzero brightness and the write fence stays set. |
| 4 | A read-only getter observes zero after an external change and clears the fence. |

The getter fault expires at the next script step if unused.
A matching setter echo or intermediate read cannot settle an unavailable
final read. The replay keeps the accepted override while the final state is
unknown and never repeats the setter during reconciliation.

Use `foreground-lighting-off-owned <pipe-id>` to start with one
synthetic Spectrum frame in flight. Submit keyboard Off after the
"Renderer frame in flight" event. Admission closes while the renderer
still owns its simulated port. Send two `n` steps within 60 seconds
of closure. The first completes the frame and the second releases
the port so a connected caller can continue to the brightness checks.
An early `n` leaves the fixture waiting for Off. If the caller
disconnects, wait for the host's disconnect status before advancing.
Retirement and stored intent survive that disconnect. A fresh request
can apply Off after verified release. If the deadline expires, late
steps can drain the worker while the fence stays in place. The four
brightness steps above follow successful retirement.

`foreground-lighting-off-uncertain-owner <pipe-id>` follows the same
first two steps but returns an unverified port release. The third `n`
probes replacement ownership and supplies an external brightness zero.
The fixture retains its fence without confirming Off. The managed
ordinary Off path joins the frame on the same port. The managed
invalidation path separately retains the closing port until cleanup
completes, even when a caller cancels its wait.

Production native renderer transport and lifecycle, fresh hardware
admission, protected override persistence, restart and power/session
transitions, logo changes, visible effects, and other devices remain
separate work.

## Application context replay

Run the existing managed client against `foreground-application-context <id>`
with a fresh development pipe ID. This foreground mode accepts v95
`ReportApplicationContext` only after the same native pipe peer check used by
the other modes. A scripted authority stands in for the active local interactive
session. It is checked again where the report changes state.

The in-memory fixture has one enabled executable rule with different AC and
battery intent. A matching report leases it for 15 seconds. Only increasing
sequences from the current agent instance can renew it; a new agent instance
can start a fresh sequence. A null or unmatched executable clears the selection.
Expiry clears the selection while retaining the sequence watermark, and process
restart clears both. The executable is only evidence supplied by the Session
Agent. The development host does not inspect process lifetime or treat a path
as proof that an application is running.

Successive `n` steps change the scripted session to inactive and back to active, then
records a persistent performance override, selects battery power, disables the
application rule, and enables it again. The managed test checks typed results
and status updates, including precedence, expiry and recovery. This mode only
projects desired performance and gaming behavior for its fixture. It has no
configuration writer or device adapter, and leaves the durable profile format
and the other modes' effect admission unchanged.

## Replay application selection in the composed runtime

Use `foreground-integrated-application <id>` for a disposable private writer.
The companion mode `foreground-protected-integrated-application <id> <root>`
uses the existing protected-writer admission for a precreated test root.
Both modes use the same private v95 pipe, composed runtime, and renderer
shutdown sequence as the integrated fixture. The executable rule is a
fixture input in memory. Lease reports, expiry, and selected presets leave
the saved profile aggregate untouched.

An accepted report selects the current source's application override. A
temporary manual preset takes precedence until cleared or until power
changes. Reports and lease expiry publish desired intent. They leave
confirmed state to the scripted preset and independent readback path.
Battery and limited power select their desired profiles while the scoped
preset recipe stays closed. Each full-adapter effect still checks the
session, exact-device admission, fresh adapter, and Automatic fan pair.

After `READY`, report the fixture executable with the managed client.
The first `n` reconciles that preset. The next steps select battery,
revoke and restore session control, then classify and apply full-adapter
power using the currently selected profile. Let the lease expire on full
power before continuing. The next step loses the setter response and
immediate readback while returning to the saved full-power profile. The
following step is fenced. The final step performs a read-only observation
to settle the result. The renderer keeps its independent release signal
and drains on STOP even if an application lease is active.

## Compatibility boundary

- Each connection accepts one request. Every mode serves v95 `getStatus` and `subscribeStatus` and v51 `getStatus`. Mutations use v95 in the explicitly scoped foreground modes. The v95 response and event use the [managed replay fixtures](windows-backend-replay.md). In the fixed replay modes, the subscription first sends the preceding synthetic revision and then one exact newer fixture event. v51 returns only the CLI fixture's approved fields and closes. Request IDs correlate replies. Every read uses in-memory fixtures and has no activation or state changes. It closes every other version, including the frozen v79, v80, branch v85 and v90 to v94 requests, without a reply.
- Framing uses a signed 32-bit little-endian byte count and caps bodies at 64 KiB. There is a two-second first-frame deadline and a two-second deadline per write. Invalid lengths, malformed envelopes, invalid identity and unsupported versions close the connection. Each mode returns a correlated refusal for operations outside its allowlist. The host allows eight concurrent handlers and four concurrent subscriptions, with one additional listening instance and a private first-instance claim. The host promptly closes connections above capacity and retries a temporarily busy listener replacement for up to two seconds.
- Windows claims the first instance exclusively and rejects remote connections. The explicit DACL restricts access to the host account. After reading the request bytes, the host resolves the pipe token and requires the same SID, logon authentication ID and Windows session. This is a same-logon development trust boundary. The ordinary duplex C# client asks for generic write, which also gives its SID permission to create pipe instances. It does not establish server trust against another process in that logon. Both projections exercise synthetic authorization inputs behind the native identity check. They do not replicate active-session selection or LocalSystem access policy.
- Rust tests cover the wire fixtures and native endpoint checks, including first-instance contention, listener saturation and recovery, an anonymous client, and start/stop ordering through the shared lifecycle with an injected SCM reporter and stop signal. The .NET tests exercise the real tray client through the foreground endpoint, including initial status, event, cancellation and reconnect. They supplement that path with managed codec and v51 raw frames. The Windows job in the Rust workflow runs both sets on stacked PRs.

### Known compatibility gaps

- The tray's `ProfileAdmissionPolicy.Supports` admits profile drafts from the [capability record](#capability-record) of the compiled groups. Native profile admission stays authoritative, so the tray is unchanged.
- Session Display IPC stays at version 2 although main changed what it means. Manual setters now admit `ExternalUnknown` with fresh Service external-power evidence, and the display checkpoint admits source 3 as an unowned manual hold. The native Agent implements both. A version-2 peer built before that change refuses an `ExternalUnknown` manual request and treats a source-3 checkpoint as invalid, so automation pauses with every field uncertain. Both outcomes fail closed. The version number cannot tell the two behaviours apart.
- The read-only protocol-51 projection keeps a confirmed Custom preset whose levels the firmware did not report, with `customPerformance` null. Protocol 94 and later admit that state; every v51-era managed reader rejects it, because `ValidPerformanceState` requires `IsWellFormed`, so such a status fails closed. This branch made that choice before the reconciliation and did not revisit it.

### Protocol 95

Protocol 95 adds one status member, `controlsOffReason`: why every laptop
control stays off until the Service process ends. A managed Service sends `None`,
or `TakeoverRefused` or `TakeoverRecordsUnavailable` when it did not take over the
laptop. [How the native Service maps it](windows-native-package-epochs.md)
lists the values. The protocol-51 projection leaves the member out. The branch
v94 `service.json` and `service-runtime.json` are frozen under
`tests/data/ipc94`, and the development host closes every request in them
without a reply.

### Protocol 94 after main 863952f3

Main 863952f3 (#1094 to #1112) published its own protocol 94. It admits a
confirmed Custom preset with unknown levels, which was this branch's only wire
change of its own (its protocol 93), and adds the GPU and panel mode readouts
of nine models. At that merge the branch spoke main's protocol 94 without a
difference.
The branch v93 `service.json` and `service-runtime.json` are frozen under
`tests/data/ipc93`, and the development host closes every request in them
without a reply.

What the native side does with each managed change:

| Managed change | Native |
|---|---|
| 15 more models, shared product numbers and Windows names (#1102) | mirrored in the model contracts, the default Fn catalog, the evidence inventory and discovery ([Which model a laptop is](windows-native-model-contracts.md#which-model-a-laptop-is)). No backend is added for them |
| Raw selectors 3 and 6 read as Battery Saver and Battery Balanced on every source-reviewed model (#1108) | mirrored in the contracts. RZ09-0581 already read them |
| Custom levels a model does not offer (#1110) | mirrored for RZ09-0581, see below |
| Automatic fans from a battery selector on an unread or rejected charger (#1109) | ported for RZ09-0581, see [Manual fans under a battery selector](windows-rust-native-fans.md#manual-fans-under-a-battery-selector) |
| Custom GPU Boost, profile schema 29, override schema 11, export schema 20 (#1103, #1105, #1106) | the stores, validators and migration are ported. Schema 28 and override schema 10 documents that hold GPU Boost are refused. RZ09-0581 does not offer it |
| Undecodable member names end no server loop (#1101) | already refused as a malformed frame, now pinned by a test |
| GPU mode and panel mode readouts (#1100) | in the contracts and the diagnostic export. RZ09-0581 has neither, so the Service publishes neither and sends no `0D/89` or `0D/8A` query |
| Cooling pad status publication (#1104) | no native cooling-pad backend |
| One-time full charge on seven more models (#1098) | in the contracts only |

An unoffered pair is evidence, not a missing read, as in managed
(`UnofferedCustomPerformance`). Moving to it, from it or between two of them is
an external performance change, and it contradicts any saved Custom levels, so
Maintain desired state can converge it. It never enters the wire, the
convergence ledger or a journal, and no setter accepts it. HyperBoost still
starts directly from it, because entry needs no levels.

One case is stricter than managed. When firmware leaves owned HyperBoost by
itself and lands on an unoffered pair, managed counts that state as its own and
applies the saved preset over it. The native drift tracker owns a reading only
as a destination it could write (`Tracker::own_reading`), so it reports an
external performance change and keeps the pair.

The recordings that carry the protocol version were rerecorded, as for protocol
93 below. The diagnostic export also gains the capability keys
`display.gpuMode.read` and `display.nativePanelMode.read` and the device keys
`laptop.gpuMode` and `laptop.nativePanelMode`, and it reports no USB product
for a product number that two laptops share.

### Protocol 93 after main 455b4823

Main 455b4823 published its own protocol 92, which adds cooling pad settings
to power profiles and application overrides (#1090). The branch protocol 92 (a
confirmed Custom preset with unreported levels) therefore moved to protocol
93. Protocol 93 keeps main's protocol 92 contracts, and its JSON fields and
types equal protocol 92, so the wire-shape manifest reuses main's 92 golden.
The native host, the reporter pipe, the native test frames and the managed
replay fixtures spoke 93. The branch v92 `service.json` and
`service-runtime.json` are frozen under `tests/data/ipc92`, and the
development host closes every request in them without a reply.

The recordings that carry the protocol version, or the codec's version in
their text, were rerecorded by their managed recorders
(`session-lifecycle-vectors.json`, `session-power-relay-vectors.json`,
`diagnostic-export-vectors.json`, `firmware-version-vectors.json`,
`gpu-temperature-vectors.json`, `gpu-clock-offset-status-vectors.json`,
`lighting-policy-vectors.json`, `fn-input-reset-vectors.json` and
`performance-shortcut-composition-vectors.json`) and by their native recorders
(`firmware-version-native-frames.json`, `live-reading-native-frames.json`,
`special-key-native-subscription-frames.json` and the two
`diagnostic-export-native*.json` recordings). The renumbering changed only the
version in each of them.

Main's profile schema 28 is ported with it: a native Service that serves
profiles publishes `coolingPad` inside `profiles` when a profile holds one (see
[the thermal mutation guide](windows-native-thermal-mutation.md)). The status
member `coolingPad` stays absent without `service-cooling-pad-v1`.
The development host's protocol 51 projection publishes named fields without
`profiles`, so it cannot carry the entry. Managed's
`EnsureProfilesFitStatusFrameAsync`, which refuses a save whose status frame
would exceed the 64 KiB limit, is not ported.

### Protocol 92 after main 2e043d71

Main 2e043d71 published its own protocol 91, which adds
`DeviceCapabilities.KeyboardEffectReadbackUnavailable` (74de7a2b). The branch
protocol 91 (a confirmed Custom preset with unreported levels) therefore moved
to protocol 92. Protocol 92 keeps main's protocol 91 contracts, and its JSON
fields and types equal protocol 91, so the wire-shape manifest reuses main's
91 golden. The native host, the reporter pipe, the native test frames and the
managed replay fixtures spoke 92. The branch v91 `service.json` and
`service-runtime.json` are frozen under `tests/data/ipc91`, and the
development host closes every request in them without a reply.

`keyboardEffectReadbackUnavailable` is a capability member that managed writes
only when it is true, which is only on RZ09-0370 (`1532:0270`) with its
controls enabled (`ExperimentalBladePort.UsesIntentOnlyMatrixEffects`). Native admits no
RZ09-0370 backend, so the capability record omits the member and a managed
reader decodes it as false, the right value for every model native admits.
Its only consumer is the managed Service's lighting coordinator; the Agent
and the tray do not read it. A native reader keeps an unknown capability
member verbatim (`FeatureRecord`), so a managed peer that writes it still
decodes. No native status or test frame carries it, and the managed
`*-v92.frames` fixtures changed only in their version bytes.

Every managed vector recorder passed against the merged managed code. Only
the recordings that carry the protocol version or the codec's version in
their text were rerecorded: `session-lifecycle-vectors.json`,
`session-power-relay-vectors.json`, `diagnostic-export-vectors.json`,
`firmware-version-vectors.json` and `gpu-temperature-vectors.json` from their
managed recorders, and `firmware-version-native-frames.json`,
`live-reading-native-frames.json` and the two `diagnostic-export-native*.json`
recordings from their native recorders. No other native replay changed.

Managed changes from main 2e043d71 that do not apply to anything native
admits:

| Managed commits | Behavior | Why no native port |
|---|---|---|
| 74de7a2b, ed6d24a2 | RZ09-0370 keyboard effects accepted without effect readback, and its brightness rounded up | `ExperimentalBladePort` admission only (RZ09-0370). Native has no RZ09-0370 backend, and the `ControlCoordinator` acceptance is gated on the capability native never sets |

### Protocol 91 after main e9852834

Main e9852834 published its own protocol 90, which adds
`CoolingPadStatusSnapshot.LightingKept` (b5f246b7). The branch protocol 90 (a
confirmed Custom preset with unreported levels) therefore moved to protocol
91. Protocol 91 keeps main's protocol 90 contracts, and its JSON fields and
types equal protocol 90. The native host, the reporter pipe, the native test
frames and the managed replay fixtures speak 91. The native roles and the
scratch candidate receipt fixture read one constant,
`service_frame::PROTOCOL_VERSION`; the receipt fixture had still required
protocol 80. The branch v90 `service.json`
and `service-runtime.json` are frozen under `tests/data/ipc90`, and the
development host closes every request in them without a reply.

`lightingKept` is a member of `status.coolingPad`. A native Service without
`service-cooling-pad-v1` ([Native cooling pad](windows-native-cooling-pad.md))
publishes no `coolingPad`, so a managed reader gets
its default cooling-pad status, with `lightingKept` false. A status that
native carries verbatim from a managed peer keeps the member as that peer
wrote it: the managed `*-v91.frames` fixtures and the two
`diagnostic-export-native*.json` recordings, whose statuses come from those
fixtures, gained `"lightingKept":false`. Their archive bytes are unchanged.

Every managed vector recorder passed against the merged managed code with its
committed vectors, so no native replay changed. The frozen model inventory
took main's repository link (2e51b00d); native discovery reads only its model
identity columns.

Managed changes from main e9852834 that no managed vector covered in this
refresh. None is still a gap: 178a779e does not apply, because a native restart
forgets drift latches (`thermal_drift.rs`), and the Agent's SnapTap driver and
function row port the rest:

| Managed commits | Behavior | Native area |
|---|---|---|
| 178a779e | After an unexpected exit, firmware Automatic fans that match an Automatic intent are not latched as fan drift | unexpected-exit recovery, fan drift |
| 10560483, c224a7b2, 0f009824, d7877c60, dec3d44a, 7bb80b67, a871b6d8, 29db6aef, 188464cb | Driver keyboard stall rearm, delivery check and key release at stop | Agent function row, SnapTap adapter |
| f7e2aea7 | The driver function row starts with Fn released | Agent function row |

Managed changes from main e9852834 that do not apply to anything native
admits:

| Managed commits | Behavior | Why no native port |
|---|---|---|
| 9a0e4ec0, 3968bdc8, da456db0, 37111d25, 749ac7da, 62279b9d, 57321c97, b5f246b7 | Cooling-pad outside changes, bounded retries, session reopen, kept pad lighting and `lightingKept` | Ported since, behind `service-cooling-pad-v1` ([Native cooling pad](windows-native-cooling-pad.md)) |
| ac05d85d | The run marker is cleared when only the cooling-pad cleanup fails | It separates the pad's Stop outcome from the laptop's. Native Stop reports no failed pad cleanup, only a pad thread that does not end |

### Pending parity with main a8aea95f

The merge of main a8aea95f moved the branch protocol 85 (a confirmed Custom
preset with unreported levels) to protocol 90, because main had assigned 85
through 89. Every managed vector recorder was rerun through the real managed
code. The only native replays that then differed were the eight `reader: live`
GPU sampler rows of 8331bbf476ab4f17a2c70d4945a77782049aa4a8, which gave
managed live readings `ReadForLiveReadingsAsync` and its idle D0 reads. They
were held in a `PENDING_PARITY` allowlist in `gpu_temperature_tests.rs` until
the native sampler ported that path (see **Temperatures** above). Every
sampler row now matches, so the allowlist and its companion test were
removed. A later replay that differs and cannot be ported at once goes into
such an allowlist again, with its case and the full managed commit.

Wire members the native Service does not publish at protocol 95. Each decodes
as its managed default, which is the honest state for a native build that has
no backend for it:

- `status.windowsDynamicLightingAdvisory` is absent and decodes as `Unknown`
  without `service-dynamic-lighting-v1`; with it the Service publishes the
  [advisory](windows-native-lighting.md#windows-dynamic-lighting-advisory).
- `capabilities` is the [capability record](#capability-record). It omits
  main's `intelCpuPowerLimit` and `firmwareGamingGpuOverclockAccess`, which
  decode as null.
- `capabilities.keyboardEffectReadbackUnavailable` is absent and decodes as
  false. Managed sets it only on RZ09-0370, which native does not admit.
- `capabilities.gpuModeAccess` and `nativePanelModeAccess`, and the status
  readouts `gpuMode` and `nativePanelMode`, are absent. Managed reads them on
  nine models that native does not admit.
- `confirmedState.localDimmingActive` is absent and decodes as null
  (unknown). The native Service has no local-dimming read.
- `coolingPad` is absent in a build without `service-cooling-pad-v1`
  ([Native cooling pad](windows-native-cooling-pad.md)), which then publishes
  neither the protocol 85 Auto mode and its profile nor protocol
  90's `lightingKept`, which decodes as false.
- `reportWindowsDynamicLightingAdvisory` gets managed's unsupported reply
  without `service-lighting-policy-v1`, and `clearLocalDimming` in every
  composition ([Retired managed operations](#retired-managed-operations)).

Managed changes from main a8aea95f that the refresh did not port. Their
rerecorded vectors are unchanged, so no native replay fails, but no vector
exercises the new behavior either. Unless its row says it does not apply, each
one stays a gap until it is ported and pinned by a managed vector. Since
ported: 3b692b95, 445f17b7 and 2b141ccd by `service-hyperboost-v1`, and
d379614f, 677608a4, 4570d54c and 5b2b549d by the Agent's SnapTap driver
supervisor.

| Managed commits | Behavior | Native area |
|---|---|---|
| 85182893 | A pending write block is released on a power change | thermal mutation, drift. Native holds no published write block for a power change to release: admission never reads `writesBlocked`, and the pending-confirmation fence (`Storage::pending`, which makes `admit_trigger` return Fenced) deliberately outlasts a power change until read-only reconciliation, so porting this would mean releasing that fence |
| 374e4847, 66c6e902, 72137077, 26db283c, cc2dea76 | GPU clock offset confirmation, resend and NVML submission recovery | the RZ09-0581 NVML backend ports the controller's submission recovery and the management states. With `service-gpu-clock-tuning-v1` the explicit performance requests reach it through the paired and GPU-only setters; the reconciliation paths apply the saved tuning, except the convergence loop and the fan handback ([reconciliation](windows-native-thermal-mutation.md#reconciliation-with-a-saved-gpu-tuning)); `setGpuClockTuning` and the status projection of confirmed offsets are served, and that feature is refused by both package readers |
| 24966354, c91181b8 | GPU clock offsets on RZ09-0529 and RZ09-0530 (5e638b96 later removed the NVIDIA laptop-form gate) | does not apply: the native GPU clock offset writer (`service-gpu-clock-tuning-v1`) admits exact RZ09-0581 only |
| a26e1519 | A HyperBoost exit whose Maximum Fans restore was refused and whose journal cannot be retired reports the restore failure and blocked writes | does not apply: native never admits the Maximum Fans flag on RZ09-0581 |
| 0cf60756 | Writes stay open after a refused Maximum Fans restore | does not apply: native never admits the Maximum Fans flag on RZ09-0581 |
| 4afe8fe2 and the cooling-pad series | Cooling-pad Auto mode and profile | ported since, behind `service-cooling-pad-v1` |
| 5dec9093, a1728389 | Windows Dynamic Lighting advisory | `service-dynamic-lighting-v1` and `agent-dynamic-lighting-v1`, not admitted for packaging |
| 7c56a32c, 4cca8813, 8bb17a4d, 736f6d8a, b82a614d, 5e74b33f | Observed CPU power, Intel ranges, GPU overclocking and local dimming | no native backend |
| 520b7d03 and the lighting series | RZ09-0530 MCU edition key maps and MCU host lighting frames | no native backend |

Ported from main a8aea95f and pinned by a managed vector:

| Managed commits | Native behavior | Pinned by |
|---|---|---|
| 3f7b3838, 1a03e358 | Native latches no power-only block, so the destination already applied at the next classified power change. The origin tick now publishes the classified Windows source once per lifecycle epoch before it reconciles; see [Power change after conflicting adapter classes](windows-native-thermal-mutation.md#power-change-after-conflicting-adapter-classes) for the deviations | `power-only-release-vectors.json`, `readiness_tests/power_only_release.rs` |
| 05ec5381 | `Snapshot::verify` refuses a status whose capabilities carry a `oneShotLaptopControls` or `hostManagedLaptopControls` member that is present and not an array; an absent one stays accepted. The rest of the capability record stays opaque | `service-object-frames.json` rows run through both codecs, `service_status/object_tests.rs` |

Managed changes from main a8aea95f that do not apply to anything native
admits:

| Managed commits | Behavior | Why no native port |
|---|---|---|
| e4f19946, b3b2b5ae | The limiter stays off while the override was last on; an unreadable 07/8F blocks only override enable and cancel | Both change the experimental 0x02A0, 0x02C5 and 0x02C7 backends (`ExperimentalBladeModels`, `ExperimentalBladePort`) and their `ChargePolicyIndependentOfTemporaryFullCharge` capability, and admit temporary full charge on ExternalUnknown power. Native admits battery commands only on exact RZ09-0581 (`02E0`), where battery policy and temporary full charge need classified power. The shared read that reports protection off with bit 04 as an unknown override is already an unavailable native battery group (`BatteryObservation::projection`), with thermal reads independent of it. The `ResolveExplicitBatteryBaseline` fallback runs only on ExternalUnknown, which native refuses for battery |
| e481be77 | Raw 6 off battery is a transitional DC Balanced only after a transition from battery | The service rule needs a capability table with writable HyperBoost that lists Balanced but not Battery Balanced (`ReadsRawSixAsTransitionalDcBalanced`), which only the RZ09-0483 and RZ09-0482 experimental backends have; 02A0 never matches. Native admits thermal writes only on RZ09-0581, whose table lists Battery Balanced. Native decodes 0581 raw 6 as Battery Balanced on any power |
| ea5bd41e | Raw 6 off battery reads as transitional DC Balanced | `ExperimentalBladePort` only, gated by `UsesRaw6AsBatteryBalanced` (029F and 029D, Synapse products 671 and 669) |
| 70cbb567 | Custom can be entered from raw 6 off battery | `ExperimentalBladePort.Custom` only, for 029F, 029D and 02B7 |
| 06577e09 | A firmware-only lost acknowledgement is judged from the preset | The fix stops the unresolved-NVML predicate from judging writes without GPU tuning. A native step with no GPU half never consults NVML, so its lost acknowledgement is judged from the preset readback |
| a63f884c, 262c543c, 561c43bb, 927c2e18, b872ba70, ac6b1215 | Deferred presets under manual fans and their reconciliation | Each targets backends whose capabilities set `ReportsPerformanceWithManualFans`, which only `ExperimentalBladePort` sets, or the preset-ranged fan restore, which needs the experimental `FanSpeedRangesByPerformancePreset`. Managed runs RZ09-0581 on the shared-selector shape, where Balanced under manual fans reads as Maximum with no preset, and the commits leave that shape unchanged. Native matches it: a preset chosen under manual fans is stored with the `ManualDeferred` reply, and a fan return to Automatic applies the saved destination |
| 1aee2bd6 | The fan exit on preset-reporting backends skips an undeclared Performance restore | Only backends that set `ReportsPerformanceWithManualFans` (experimental) are affected. Native fan recipes have no declared-component step runner |
| acdb3bf2, 185c145a | HyperBoost stops report cleared Maximum Fans, and an unrepresentable flag keeps the refusal | `ExperimentalBladePort.HyperBoost` only. Native HyperBoost is admitted on exact RZ09-0581 |
| e22d97ac | Custom matches compare the confirmed Maximum Fans flag | It is gated by `SupportsMaximumFans` (029F, 029D and 02A0). Native never admits the flag on RZ09-0581: `Destination::custom` names no destination when `maximumFans` is true, and native publishes `maximumFans: false`, so a flag-only change cannot reach a native comparison |
| d4249eca | Custom Maximum Fans on RZ09-0482 | Experimental RZ09-0482 admission only |
| cc9b97ff, 363805c9 | Product 669 Power Mode Control acknowledgements | `ExperimentalBladePort` and `ExperimentalBladeModels` only (RZ09-0482). Native has no RZ09-0482 backend |
| db536537, b5a3aa6f | Temporary full charge on RZ09-0530 and RZ09-0529 | `ExperimentalBladeModels` admission only. Native temporary full charge is exact RZ09-0581 |
| 0426e6a4, a4bc0874 | HyperBoost entry by SKU with a Balanced handoff, and the RZ09-0510 Turbo base | Native HyperBoost is admitted on exact RZ09-0581 only. The contract members they add are protocol 86 shapes that native already writes as managed defaults at protocol 95: `hyperBoostEntryRestriction` is null and `hyperBoostBaseModes` is null, so there is no Turbo slot. Native publishes a confirmed HyperBoost only with Automatic fans, which the widened check still accepts. Managed's RZ09-0581 production port is unchanged |

Diagnostic export. Main added these managed `DiagnosticArchiveProvider` keys.
Each reads only status members, so the native export prints them from the
status it publishes, and the managed archive comparison
(`NativeDiagnosticArchive_ReadsThroughTheManagedCodecAndMatchesTheManagedProvider`)
pins them. No export case is allowlisted:

| Managed commit | Keys | Native value |
|---|---|---|
| b82a614d7800ddd8367d2a57d51c90ea17a78c50 | `performance.intelCpuPowerLimit.{observed,write,rangesKnown}`, `display.localDimming.{observed,clear}` | False. `intelCpuPowerLimit` and `localDimming` join the capability records that refuse the export when present. |
| b82a614d7800ddd8367d2a57d51c90ea17a78c50 | `performance.firmwareGamingGpuOverclock.{observed,write}` | Read from the status access member, as `hyperBoostAccess` is; absent, so False. |
| 5dec9093266deb4169eba33b2e592b0029bb5e93 | `lighting.windowsDynamicLightingAdvisory` | The status member, absent, so managed's `Unknown`. |
| 0426e6a4efd66bb99ef350af409ade09ebf20861 | `capability.hyperBoostEntryRestriction` | The status capability member, null, so `None`. |
| a4bc0874790d6d7b18e9e72d95524e75158bdc1f | `capability.hyperBoostBase.Turbo` | `Unavailable`, as the other base modes. |

The export gaps listed under [Diagnostic export](#diagnostic-export-read-only)
are unchanged: no log lines or device verification record.

## Native SCM gate

The executable links the native dispatcher and registers the stop/shutdown handler from its `--scm` entry point. That mode is reserved for an externally provisioned development service named `OpenBladeRustReadOnlyDev` and the fixed pipe `OpenBlade.Rust.ReadOnly.Dev.scm`. It uses the same account/logon admission, so a regular desktop client should be denied across the service logon boundary. The development executable does not provision a service.

The Rust workflow runs the native lifecycle smoke only on GitHub-hosted Windows VMs for same-repository pull requests. It checks a clean namespace, stages a hash-verified copy of the tested binary, and registers the demand-start service as LocalService. It verifies that a pre-existing pipe causes startup to fail, then observes RUNNING with an available listener and STOPPED with the pipe retired on two start/stop cycles. The runner's different-account pipe open must be denied. Cleanup stops and deletes the service and removes the staged binary.

The foreground interoperability suite still owns admitted-client and in-flight connection coverage. The hosted service smoke uses a separate account and does not test an admitted service-logon subscriber during SCM STOP or establish product multi-user policy. A test requiring those conditions needs a separately authorized disposable Windows VM.

## Exercise the private Session Battery report

Build `openblade-rust-session-agent` from `tools/openblade-windows-host/Cargo.toml` with the pinned toolchain and `--bin openblade-rust-session-agent --features session-test-support`. Set `OPENBLADE_RUST_SESSION_AGENT_EXE` to that binary and run `OpenBlade.Tray.Tests` with `--filter FullyQualifiedName~TrayBatteryClient`. These tests use the existing managed `SessionBatteryReportAdapter` with a fresh private pipe name.

Run `openblade-rust-session-agent battery-foreground <id> <scenario>` for a manual fixture. The ID is 32 lowercase hex digits. The scenario is `available`, `missing`, `malformed`, `oversized`, `failed`, or `stalled`. The host prints `READY` after reserving its first instance of `OpenBlade.Rust.Session.Battery.Dev.<id>`. Send a newline or close stdin to stop. The fixture reuses the private pipe owner and per-request peer admission. Its only inputs are the fixed scenario names. Append `battery-available` to the existing `integrated` command to serve the fixed available report alongside Display and GPU. All three listeners must claim the same fixture owner before readiness. Without this option, the integrated fixture leaves Battery off.

The reference is merge commit `d4ee4c367a2d0b01c7ed99a7b02eddba9515512a`. The managed source is `src/OpenBlade.Session/SessionBatteryIpcCodec.cs`, `SessionBatteryMessages.cs`, and `WindowsBatteryReportModels.cs`, plus `src/OpenBlade.SessionAgent/SessionBatteryPipeServer.cs`, `SessionBatteryRequestDispatcher.cs`, `WindowsBatteryReportProvider.cs`, and `WindowsBatteryReportParser.cs`. The synthetic timeline comes from `TryParse_ReadsStatusAndClipsTypedTimelineToTheAvailableDay` in `tests/OpenBlade.SessionAgent.Tests/WindowsBatteryReportParserTests.cs`. The same test project has `WindowsBatteryReportIpcTests.cs` and `WindowsBatteryReportProviderTests.cs` for wire and acquisition behavior.

Rust projects the Windows XML report fields through the inbox text reader. It enforces the managed 4 MiB XML, 1,024 usage entry, 512 interval, 24 hour window and 256 KiB IPC caps. The timestamp parser handles the report's ISO dates and timestamps at 100 ns precision, with explicit offsets normalized to UTC and missing offsets treated as UTC. The managed invariant date parser accepts additional free-form date strings. The inbox XML reader also has its own structural quotas. Both parsers preserve report order for equal interval starts.

The Rust acquisition seam has no live caller. Inert tests cover the private attempt directory, 15-second deadline, bounded stop confirmation and output, and nonrecursive cleanup. Before considering live wiring, separately verify actual Windows report encoding and timestamp forms, current-user process launch, process-tree ownership, and cancellation cleanup. The managed provider remains the default.
