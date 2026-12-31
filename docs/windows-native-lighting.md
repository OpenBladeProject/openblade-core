# Native Service keyboard lighting (slices L1 to L4f)

A Service built with `service-lighting-v1` serves `setLightingOverride` on
exact RZ09-0581 (`1532:02E0`). Slice L1 admits the keyboard Off with every
logo mode. Slice L2 adds the keyboard matrix on its second HID collection and
the Static effect, drawn by a Service-owned renderer with managed's 5 s
keepalive. Slice L3 adds the animated effects on a Service-owned frame
stream, `stepKeyboardBrightness` and `setLightingRefreshRate`. Slice L4a
(`service-lighting-policy-v1`) adds the lighting policy status members, the
typed bodies of the nine lighting policy and host-input requests, managed's
refusals for the four it refuses on this model, and the OpenBlade keyboard
lighting control mode ([The lighting policy](#the-lighting-policy-slice-l4a)).
Slice L4e adds the ownership and restore
([Ownership and restore](#ownership-and-restore-slice-l4e)), and slice L4f
the lifecycle lighting: the startup, suspend and resume candidates and,
beside the keyboard Driver-mode owner, the keyboard Off before a suspend
([Lifecycle lighting](#lifecycle-lighting-slice-l4f)).
The features are source-reviewed against managed and the reviewed capture
evidence, have software failure and recovery tests, and have not been run on
a laptop. Both package readers refuse each by name, so no packaged image
carries them.

## Commands and admission

The job sends only commands the reviewed RZ09-0581 lighting evidence admits:

| Command | Use | Source |
|---|---|---|
| 03/83 | keyboard brightness query | `Rz09_0581_02e0_3_01_LightingSemanticAdmission.json` `brightness.query` |
| 03/03 | keyboard brightness set | `brightness.setPrefix` |
| 03/80 | logo state query | `logo.queryState` |
| 03/82 | logo effect query | `logo.queryEffect` |
| 03/00 | logo state set | `logo.setStatePrefix` |
| 03/02 | logo effect set | `logo.setEffectPrefix` |
| 00/86 | keyboard layout query, once per session | `Blade16KeyboardLightingLayout.json` `selector.query`; oracle `transitionRequests[0]` |
| 00/84 | device-mode query before the handshake | manifest `deviceMode.query`; oracle `transitionRequests[1]` |
| 03/0A:0500 | lighting transition handshake, exact echo | oracle `transitionRequests[2]`, `transitionResponses[2]` |
| 03/0B | matrix frame, a 375-byte feature report on the matrix collection | manifest `matrix` |

The setters, the matrix frame encoder and the handshake exist only behind the
protocol crate's `lighting-setters` feature, which only `service-lighting-v1`
enables. One fixed-length builder encodes each control report
(`openblade-protocol/src/lighting.rs`, `lighting/matrix.rs`); the encoder
allowlist (`device_mode_guard_tests.rs`) records both, and the lighting guard
(`lighting_guard_tests.rs`) pins their users and IDs.

The matrix codec is managed `Pid02E0MatrixReportCodec`: a 374-byte envelope
of 102 slots in 6 rows of 17, sent behind report ID 0, with the 16 canvas
holes black. Static paints every canvas key one color and projects it onto
the physical map the layout byte selects (managed
`Pid02E0RegionalFrameProjection`),
from the exact MCU source maps in managed's embedded
`Blade16KeyboardLightingLayout.json`. Native loads that file once, refuses it
unless its SHA-256 (`18771140...2AE0FB`) and every source identity managed's
static constructor requires hold, and leaves the matrix inadmissible
otherwise (`performance/lighting_layout.rs`). Matrix transaction IDs cycle
through 1 to 255.

Admission mirrors managed `ProductionLightingEvidenceSource.IsProductionLightingImplementationApproved`
(`ProductionLightingFactory.cs:74`): the embedded semantic admission manifest
must hash to managed's approved SHA-256 (`5B73F15B...81691F`), and its device,
control envelope, device-mode, brightness, logo and matrix sections, with Off
and Static among the supported effects, must equal what the native codec
builds (`performance/lighting_admission.rs`). The matrix section is rebuilt
from the codec: its geometry, holes, layout pin, the regional projection
fingerprint and the known-answer feature report (transaction 90, color
`47E10C`, SHA-256 `7AFEE96E...76C98F`). The validated oracle must hash to its
pin (`5177FA9F...`) and carry exactly its reviewed members, capture pins and
protocol notation, built from the native codecs. Any difference refuses every
lighting write. Managed checks the oracle only in its tests, so this check is
stricter.

Each exchange and each frame runs under fresh exact-device,
competing-controller, power, session and ownership admission
(`Fresh::authorize`), through the Service's own HID lease. Streamed
frames take the narrower admission described under Streamed effects. The Service stays
the only HID owner. The matrix collection is opened in the same job: exactly
one HID interface of the admitted device may report usage page 0x0C, usage 1
and a 375-byte feature report (managed's opener), of the exact model and
device (`select_matrix`), its descriptor is read again before each frame,
and the handle is released with the job (`RoleIdentity`, `MatrixLease`). A
frame is one `IOCTL_HID_SET_FEATURE` of the fixed report, so a short write
cannot be expressed. A frame refused before the call (the lease, identity or
deadline) is unsent. Once the call is made the frame is in doubt, whether
the driver refuses the call or its completion fails, as managed classifies
every native matrix I/O failure as indeterminate.

## Request order

The order is managed `ExecuteScopedMutationAsync` (ServiceControlRuntime.cs
14868-15060) for the Lighting subsystem:

1. Low-power gate set (lifecycle triggers): the intent is stored and nothing
   is read or written. The reply is Stored with the committed message (see
   the interim divergences). A temporary override needs Windows battery, the
   one class known without an adapter read; otherwise it is Blocked with its
   own text naming the low-power state (see Stricter than managed).
2. A possible earlier submission left unconfirmed: a read-only job runs, the
   reply is managed's pending refusal (`PendingWriteBlockedResult`, 19255),
   and after a complete read the next request may write. Nothing is replayed,
   and automatic lighting stays held back
   ([A lighting write in doubt](#a-lighting-write-in-doubt)).
3. Keyboard delegated to Windows Dynamic Lighting in the stored preferences
   (`IsKeyboardLightingDelegated`): Blocked, managed's delegation text, before
   anything is stored. Managed checks it in the apply, after the store, and
   replies with the committed prefix (14965, 15054, 15213); see Stricter than
   managed. Without a profile store there are no stored preferences, and
   managed's defaults do not delegate.
4. Power, inside the job under its own admission (`Reader::lighting_power`):
   Windows battery is the battery class with no adapter read. On Windows AC
   one fresh 07/8C reading, the query every thermal recipe reads, classifies
   the adapter, and Windows must still report AC after it. A classified
   adapter admits lighting. An unclassified one needs managed
   `CanAdmitUnclassifiedExternalControl` for Lighting
   (UnclassifiedExternalPower.cs 60-77), each clause from native's own fresh
   evidence: fresh Windows AC presence; no unsettled journal step
   (`Storage::pending`: the store's quarantine or an unsettled last row of the
   one native journal, which holds the thermal, fan and battery rows; native
   keeps no other battery or HyperBoost doubt, so it stands for managed's
   pending indeterminate HyperBoost intents, and it is not managed's
   `WritesBlocked` status flag); and, with owned HyperBoost, managed's journal
   absent or Relinquished and no native ownership in the history. Native also
   requires a fresh firmware observation that HyperBoost is not engaged, and
   a failed one admits nothing; managed's Lighting arm has no such clause (see
   Stricter than managed). Windows unknown, an adapter battery
   reading Windows AC contradicts, or a refused clause is Blocked with
   managed's unclassified-adapter text (14935-14943), before anything is
   stored.
5. The class becomes current, with its Windows power generation, as a
   thermal step's store makes it, so a temporary override survives the next
   thermal step on the same power. The intent is stored
   (`SetLightingOverrideCoreAsync`, 14820) in `manual-overrides.json`
   `overrides.lighting`, in managed's format and member order, normalized as
   managed `SaveAsync` normalizes it. Only a persistent override is saved; a
   temporary one clears the saved one and is held in memory for its power
   class. A failed store is managed's rejected intent (`RecordRejectedIntent`,
   20495). Only a quarantined override document refuses the store: no thermal
   journal row or recovery rewrites the lighting member, so an unsettled
   thermal step does not. A clear is stored first. On a classified adapter
   the lighting then in effect, the active application rule's or the power
   profile's, is applied under the same admission (`apply_cleared`): the
   reply is the apply's when it is Applied, and otherwise "Lighting override
   was cleared. Hardware result: ..." with the clear kept. On an unclassified
   adapter nothing is written, the renderer of the cleared choice ends, and
   the reply is managed's Stored "Override cleared. Power-profile application
   waits for adapter classification." (15012).
6. Apply. Off: read the baseline, write the brightness, read it back, then
   the logo effect (for a lit mode) and state, each read back, then managed's
   aggregate read. Static: see the renderer below. A confirmed mismatch
   restores the baseline. A setter or frame that may have been submitted
   without confirmation, or a final read that cannot confirm a written member
   (managed's indeterminate write with confirmation unavailable), stops the
   request and latches the doubt in step 2. A reply other than Applied is
   prefixed "{committed} Hardware result: ", as managed prefixes it.

Native's fresh admission confirms competing-controller absence before the job
(`capture_intent`) and at each of its checkpoints, the one before the 07/8C
read included, so a controller blocks before anything is stored. Managed's
refresh after power resolution
(`RefreshControllerPresenceAndRelinquishLightingAsync`) only observes the
controller and relinquishes lighting: it stores at 14965 and refuses the
apply afterwards (see Stricter than managed).

A zero brightness confirms Off only after a second zero sample 750 ms later
(managed `OwnedRendererOffObservation`), at the baseline and at the final
read, for every Off write: a keyboard lit again between the samples is
written. The read-only resolution samples a zero twice too, and a single zero
sample, such as a brightness setter's readback, confirms nothing, so status
publishes the Off record only from a double-sampled read
(`a_single_zero_brightness_sample_publishes_no_confirmed_off`).

## The Static renderer

A Static request runs managed `ProductionLightingPort.SetLightingAsync` for a
lit effect (`performance/lighting/render.rs`):

1. Open the matrix collection. One that does not open sends nothing and
   replies "Lighting write was not applied: The keyboard matrix collection is
   unavailable; no lighting setter was submitted."
2. Read the baseline brightness, the logo when one is requested, and the
   00/86 layout byte when this session has not read it.
3. A request for the owned renderer's color, unless the keyboard wakes from
   dark, keeps the renderer (managed `CanRetainRenderer`) and writes only the
   brightness and logo that differ.
4. Otherwise: the brightness first unless waking from dark; the 00/84 read,
   which must report Normal or Driver mode, and the 03/0A:0500 handshake; the
   first frame; the brightness when waking from dark, so the keyboard stays
   dark until the frame is shown; then the logo. Every setter is read back.
5. After a known failure (a readback of another value, a device mode outside
   Normal and Driver, or a frame refused before submission) the job restores
   the confirmed brightness, the previous renderer's handshake and frame when
   this job's handshake may have replaced it, and the logo, each once, as
   managed's rollback does. A restore that is itself in doubt stops there
   (managed `RollbackIndeterminate`) and latches the doubt.

A completed request replies Applied with managed's `AppliedWithoutReadback`
text: "Lighting command completed, but this laptop does not report the
resulting state." The lit state is never published as confirmed:
`confirmedState.lighting` stays null for a lit brightness.

The Service then owns the renderer. The origin tick, after the power check
and before the keyboard Driver-mode step, sends one keepalive frame when it
is due: every 5 s (`Pid02E0LightingTiming.IdleKeepaliveInterval`) on a grid
that starts when the request that drew the renderer completes. The next
instant is the first on that grid after the frame's job ended, so a late
tick skips the instants it missed (managed `AdvanceFrameDeadline`, from the
instant observed after the write). The
frame goes at the first 500 ms tick at or after its instant that finds the
operation gate free: it is late by up to one tick, plus the time a request
holds the gate, and its own job then takes its time. A tick never reads or
changes the renderer while a request holds the gate. Each frame takes the
owning request's fresh write admission. A frame refused before submission
keeps the renderer for the next instant; one that may have been submitted
unconfirmed latches the doubt.

A latched doubt always ends the renderer, so no keepalive draws over what an
unconfirmed submission left, and the request after the read-only resolution
draws anew. A request or keepalive dropped while its job may still run, such
as a request whose client went away, latches the doubt too. The renderer
also ends without a write when an Off may have changed the keyboard, after a
low-power boundary, and at Stop, where the mutation worker's stop cancels a
keepalive job still running and the stream is settled (below). A renderer has crossed a low-power boundary when the
gate reads set, unreadable or exhausted, or when the lifecycle's low-power
generation has moved since the renderer was drawn, which catches a suspend
and resume that both arrived while requests held the gate. It ends at the
first tick that finds the gate free or at the next request, whichever comes
first, so a same-color request after the resume draws anew. After a
low-power boundary and Stop the session's layout byte is read again.

Managed's lighting port enters Driver mode when it opens
(`EnsureDriverModeAsync`, ProductionLightingFactory.cs 226-242). Native sends
no 00/04 for lighting: the mode setter belongs to the keyboard Driver-mode
owner (`service-keyboard-driver-mode-v1`), which keeps Driver mode itself when
composed, and the lighting contract admits no mode setter. The handshake's
00/84 read admits Normal and Driver, as managed's does. A Service without the
keyboard owner therefore renders in Normal mode, the mode of the bounded
OpenBlade run managed's handshake comment records. That is source-backed
inference; the attended validation below covers it.

## Streamed effects (slice L3)

Spectrum, Breathing (Single, Dual and Random), Wave, Wheel, Tidal,
Starlight and Fire are admitted through managed `CreateEffect`'s mapping:
Breathing Single needs its primary color and Dual both, Random needs none,
Starlight's durations are 500, 1500 and 2000 ms, and Fire's parameters admit
only Fire. Reactive, Ripple, AmbientAwareness, AudioMeter and Sequence are
stored and refused as managed refuses an effect its capability table lacks
(`deferred_effects_are_refused_by_the_table_divergence`). The
[capability record](windows-rust-development-service.md#capability-record) lists exactly the nine admitted
effects, the 6x17 layout and the logo modes, and keyboard brightness and
refresh rates only when profiles serve their requests.

The frame math is managed's effects, ported exactly
(`performance/lighting_effects.rs`). `NativeLightingEffectVectorTests`
records managed's frames, delays, cadences and deadlines into
`tests/data/lighting-effect-vectors.json`, and the Rust tests replay every
row with no deviation. A random palette comes from `BCryptGenRandom` behind
an injected source; the tests script it.

The request's own job draws the first frame at elapsed zero, as the Static
recipe draws its frame, and the job renders it before anything is sent, so a
failed random source refuses the job with nothing submitted. The Service
then owns an animated renderer, and a dedicated stream task, beside the
origin tick and the request mailbox, draws each later frame (managed
`RunStreamAsync`): the animation at the time elapsed since the effect
started, which is the new renderer's handshake as in managed, the first
deadline one delay after the start, and each next deadline advanced from the
instant observed after the write. A request for the owned effect and color
keeps the renderer and its phase.

On Windows the stream writes through its own lease on the exact matrix
collection, opened as a render job's is (`select_matrix`, the same access, a
fresh identity verification), on a dedicated thread (`matrix_lane.rs`, with
the Win32 calls behind `MatrixIo` in `windows/stream.rs`). An animated
request opens that lease, or confirms that the open one still describes the
selected collection, before anything is sent, waiting at most 1 s. One
whose collection does not open in time, or whose open handle no longer
describes it, is stored and replies that the matrix collection is
unavailable, with no setter sent; an open that outlasts its 1 s is recalled,
which cancels its collection selection. The lease stays open while one
animated renderer replaces another and closes when a request leaves none.
A frame opens the lease again when the thread no longer holds one, as after
a recalled open while the previous renderer kept streaming; such a lease
closes the same way. The thread's request queue is bounded: while it is
stuck in a slow open or a report, a request that does not fit is refused,
an open or a frame unsent and a settle not known to be settled, and a
recall that does not fit has still recalled every frame. Before each report the thread checks, in order, that the frame was not
recalled, that the handle still describes the selected collection, that the
frame's deadline has not passed, and that it holds the process's matrix I/O
flag (`MATRIX_IO`), which serializes every matrix report, the jobs' and the
stream's. It checks the recall token once more immediately before the
SET_FEATURE. A report holds `MATRIX_IO` from its issue until its terminal
completion: one still outstanding at its deadline is cancelled and in doubt,
and the thread keeps polling it between requests, so its late completion
releases `MATRIX_IO` and lets a retired lease close. After its first second
outstanding, the thread polls it every 100 ms instead of every 10 ms. A
report that never completes keeps both, and every render job then refuses
when it opens its collection, before any setter. Since the thread sees a
completion only at its next poll, a job can also refuse this way for up to
100 ms after a long-outstanding report completed. The Service remains the
only HID owner.

The stream starts only from a request that passed its full fresh admission.
Before each frame it:

1. takes the operation gate without waiting, and otherwise tries again one
   refresh interval later;
2. ends the renderer without a write at a low-power boundary, as the
   keepalive does;
3. needs a clean reading no older than 1 s: the drawing request's admission,
   then each origin tick's full capture, whose own admission pass, the
   competing-controller inventory included, is the reading. A stale or
   refused reading writes nothing, and the stream waits for the tick that
   confirms a clean one; a competing controller in a tick's inventory
   retires the renderer without a write;
4. takes that reading's admission for a frame (`Fresh::authorize_frame`) at
   the same Windows power generation: the pinned lifecycle epoch, which
   every suspend, resume, session change and power notice advances; the
   same console session (a Static keepalive needs it unlocked; the stream's
   reading admits a locked console, Q7); a known AC line status; and the
   custody's frame admission (`ReadCustody::authorize_frame`), which checks
   the custody's latched state, its retained failure, the loaded origin's
   lifetime, which a revocation, a lost trust or Stop ends at once, and the
   active lifecycle epoch. The order is one function (`admit_frame`), and
   the custody's part another (`authorize_original_frame`); the test
   fixtures run both over their own suppliers.

Per frame, the loaded-origin process, package (ACL and `current.bin`) and
SCM verification, the original mapping (`managed-handoff.bin`), the journal
custody, the primary SID and logon and the controller inventory are not
repeated: the tick's full capture runs them once, for a reading no older
than 1 s. This is deliberate, since a per-frame pass would run those file,
SCM and inventory queries at frame rate; a change to any of them is seen at
the next tick.

The origin tick waits, until the frame's deadline, for an operation gate a
stream frame holds, so the stream's own frames never cost it the clean
reading. It still skips a gate a request holds.

Every wait on the stream is bounded: a frame by its 500 ms budget, the
request's open by 1 s within the request's deadline, and Stop's settle by
its own 300 ms share of the drain.
A frame refused before submission ends the renderer and the stream. One that
may have been submitted without completing, or that outlasted its budget,
latches the doubt too, recalls the stream's frames and releases the gate, so
the next request resolves read-only and replays nothing. Stop and a
low-power boundary recall every frame not yet submitted. Stop recalls them
and closes the lease whatever the session recorded, then waits, for at
most its 300 ms share, until no report is outstanding, before the
display-brightness and keyboard releases and the fan handback. If that is
not confirmed in time it latches the doubt and the rest of the drain still
runs. The build checks that these shares and at least 1.4 s for the fans
fit within the drain, with or without the keyboard's share.

## Keyboard brightness steps and the refresh rate (slice L3)

Both are served with `service-profiles-v1`, which holds the preferences and
profiles they read.

`stepKeyboardBrightness` is managed `StepKeyboardBrightnessAsync`. One job
under the operation gate classifies power as a lighting request does, then
resolves the desired lighting there: the override in effect, otherwise the
profile's lighting with the active application's layer (the lighting member
of managed `ResolveHardwareDesired`).

- Desired Off: a decrease replies "Keyboard brightness is already at its
  minimum." An increase writes managed `ResolveVisibleLightingBaseline` at
  6% (`LastKnownLighting` when lit, else the base power profile's lit
  lighting without the application layer, else Static `47E10C`), keeping
  the logo, through `setLightingOverride`'s own
  path, and replies as that request does.
- Otherwise the job reads 03/83, or reuses the raw value the previous step
  set, and steps it by 0x10, saturating. A changed value is sent with the
  03/03 setter, confirmed by its acknowledgement with no readback. The
  rounded percent is saved as the override with the request's lifetime and
  as `LastKnownLighting`, and the reply is "Keyboard brightness changed to
  {n}%." At zero the keyboard is Off with its logo and the renderer ends.
- During a low-power transition: "Keyboard brightness input is deferred
  during a low-power transition." A setter that may have been submitted
  latches the doubt.

`setLightingRefreshRate` saves managed's `LightingRefreshRate` preference
(30 or 60 Hz) under the request's fresh admission. Like managed, it is
refused on an unclassified adapter that fresh evidence does not admit for
lighting: the change classifies power as a lighting request does and stores
nothing there. It then retimes the stream from its current phase, as managed
restarts its stream without resetting the effect's start. It replies "Keyboard lighting is running at {30 Hz|60 Hz}."
A request that arrives while a frame is in flight waits for it on the
operation gate. Undefined directions, lifetimes and rates are refused by the
codec.

Every applied lighting request saves its override as `LastKnownLighting`, as
managed's `TryPersistRememberedLightingIntentAsync` does.
`setExternalLightingOverridePolicy` is served with `service-lighting-policy-v1`
(slice L4b); without it the generic unsupported reply remains.

## Status

The status projects `lightingOverride` and `desiredState.lighting` (source 4
for a persistent override, 3 for a temporary one) from the store, in every
request's status, the thermal and fan requests' included
(`Runtime::project_saved_members`). A request's fresh reading joins the
confirmed state a thermal read established: `confirmedState.lighting` is the
Off record for a zero brightness and null otherwise (managed
`ReadStateCoreAsync`, ProductionLightingPort.cs 186), and
`confirmedState.logoLighting` is the managed wire value. A member whose setter
may have been submitted, or whose last read was outside the contract, is null
until a read confirms it. The doubt also names Lighting in
`unconfirmedWrites` for as long as it holds automatic lighting back
([below](#a-lighting-write-in-doubt)), and does not set `writesBlocked`
(see [Observation members of the status](windows-rust-development-service.md#observation-members-of-the-status)).
A keepalive publishes nothing.

Lighting records are written with `kind` first in every object
(`openblade_domain::kind_first`): managed binds `LightingParameters` with a
polymorphic `kind` discriminator and refuses it out of place. The status
records (`FeatureRecord`) and the thermal convergence record use it.

## Interim divergences

Each is named by a test where one applies:

- Without `service-lighting-policy-v1`, or with no saved profile to take
  lighting from, clearing the override on a classified adapter applies
  nothing and replies Stored, "Lighting override was cleared. The profile's
  lighting was not applied." (`a_clear_is_stored_and_says_what_waits`).
- Without `service-lighting-restore-v1` a profile, application or power
  change applies no lighting
  ([Lighting that follows power and apps](#lighting-that-follows-power-and-apps)),
  a restart writes no lighting
  (`a_restart_keeps_the_saved_intent_and_writes_nothing`), and a request
  stored while the low-power gate is set is not applied after standby, and
  its reply is the committed message, Stored, instead of managed's "Lighting
  intent was stored and will be applied after standby."
  (`the_low_power_store_promises_no_resume_apply_interim_divergence`).
  Slice L4f retires both with that feature
  ([Lifecycle lighting](#lifecycle-lighting-slice-l4f)).
- Without `service-lighting-restore-v1` the renderer ends at the low-power
  boundary without a write and nothing restores it after the resume
  (`low_power_retires_the_renderer_without_a_write`). With it the resume
  restores it; the keyboard Off before the suspend also needs
  `service-keyboard-driver-mode-v1`, whose low-power preparation runs it.
- The periodic thermal observation does not read lighting, so the next
  thermal read publishes the lighting members as null until a lighting
  request reads them again. Managed reads lighting in every observation
  (`a_thermal_read_publishes_no_lighting_members_interim_divergence`).
- The status carries no `lightingRendererOwnership`.
- `setExternalLightingOverridePolicy` is served only with
  `service-lighting-policy-v1` and otherwise gets the generic unsupported reply
  (`every_absent_managed_operation_gets_the_typed_unsupported_reply`).

## Other differences from managed

- A Static request takes managed's setter-completion evidence from its own
  setter readbacks and does not repeat managed's final aggregate read, whose
  lit brightness confirms nothing.
- Managed's retain test compares effect, color and parameters. Static's
  parameters carry only its color, which well-formedness makes the settings
  color, so native compares the color and the session layout.
- A known failure before this job's handshake restores no frame: nothing
  changed the matrix, so the previous renderer keeps drawing. Managed redraws
  it.
- A device mode outside Normal and Driver is a known failure that restores
  the brightness and latches nothing; managed raises it as an indeterminate
  write after its rollback.
- The keepalive grid starts at the drawing request's completion, after its
  logo setters, and a frame waits for the next origin tick that finds the
  gate free; managed's stream starts its grid with the effect and wakes at
  each instant.
- Managed's stream defers a frame only when its recovery write gate refuses
  it (ProductionLightingPort.cs 1669); any other failed frame faults the
  stream (1695-1706), which ends the renderer. Native's Static keepalive
  keeps the renderer through every refusal before submission (a fresh admission, the matrix
  identity or the pacing) and tries again at the next instant, with fresh
  admission and identity checks each time.
- Managed's stream runs under its Advisory controller policy, so it keeps
  sending frames while a competing controller is present. Native's fresh
  admission refuses each Static keepalive frame while one is present, and
  the frames resume by themselves when it leaves; an animated renderer
  retires. Slice L4e replaces this with managed's yield and the override
  policy's admission.
- Managed's stream has no session gating. Native's Static keepalive takes the
  owning request's session admission, so it pauses while that console session
  is locked or inactive, and resumes when it is active again (slice L4e
  keeps it for the locked console session). The streamed
  effects' frames continue while the console session is locked and pause only
  when it is inactive (Q7 below).

## Slice L3 differences from managed

Each is named by a test where one applies:

- Competing controllers are inventoried by the origin tick, not per frame:
  a frame needs a clean reading no older than 1 s, so a controller that
  appears between two ticks may see up to 1 s more of frames before the
  renderer retires
  (`a_clean_reading_older_than_a_second_writes_no_frame`).
- A frame due while a request or the origin tick holds the operation gate
  is skipped and tried one interval later, a visible pause
  (`a_held_gate_skips_the_frame_one_interval_later_divergence`). The origin
  tick waits for a frame instead
  (`ticks_during_in_flight_frames_keep_the_clean_reading_and_the_stream_running`).
- While an effect streams, the origin tick's other steps that take the
  operation gate without waiting (thermal convergence, the keyboard
  Driver-mode step and the lifecycle triggers) skip a tick whose gate a
  frame holds and run at a later tick. Managed's stream runs outside its
  gate.
- Any frame refused before submission ends the stream; managed defers a
  frame its recovery write gate refuses.
- A failed request whose handshake may have replaced an animated renderer
  does not redraw it: the renderer ends. Managed restarts the previous
  stream.
- A failed random source refuses the request with nothing sent; managed's
  generator does not fail. A failed Tidal seed, drawn when the effect
  starts, stores the request and replies that the capability table does not
  admit the value; a failed palette draw for the first frame replies that
  the matrix collection is unavailable.
- The desired lighting omits managed's startup temporary from
  `LastKnownLighting`, and on an unclassified adapter the visible baseline
  does not fall back to the confirmed lighting.
- Nothing saved to resolve replies "The saved lighting could not be
  resolved; keyboard brightness was not changed."; managed always resolves
  its default profiles.
- A step reuses only the raw value the previous step set. Every
  `setLightingOverride` request clears it, and so does a step that set no
  value, so the next step reads 03/83 again; keepalive and stream frames
  keep it.
- A step from Off that fails replies with `setLightingOverride`'s committed
  prefix.
- Without the Service's read source, both operations reply with the custody
  refusal instead of managed's stored texts.
- The refresh preference save is the last step that can fail, so managed's
  rollback replies have no native path.
- Steps and refresh changes are served only with `service-profiles-v1`.

## Stricter than managed

Each of these is refused before anything is stored; managed stores it:

- A keyboard delegated to Windows Dynamic Lighting. Managed stores the intent
  and replies "Lighting override intent was stored. Hardware result: ..."
  with its delegation text (ServiceControlRuntime.cs 14965, 15054, 15213)
  (`a_keyboard_delegated_to_dynamic_lighting_blocks_before_any_store`).
- A competing controller. Managed's refresh only observes the controller and
  relinquishes lighting, so it stores and refuses the apply afterwards
  (`refused_admission_stores_and_sends_nothing`).
- An unclassified adapter while firmware reports HyperBoost engaged, or when
  that fresh observation fails. Managed's Lighting arm has no
  `HyperBoostActive` clause (UnclassifiedExternalPower.cs 60-77)
  (`an_unclassified_adapter_admits_lighting_only_without_hyperboost_or_a_pending_step`).
- A temporary override while the low-power gate is set, off Windows battery.
  Managed stores it with no power class (14903-14918); native's refusal names
  the low-power state
  (`a_low_power_temporary_override_needs_windows_battery_divergence`).

Also stricter:

- Every Off write, and the read-only resolution, confirms a zero brightness
  with the second sample; managed samples twice only while it owns a
  renderer.
- A setter, handshake or frame that may have been submitted without
  confirmation stops the request in doubt with nothing replayed; managed
  attempts its rollback (`an_unconfirmed_frame_stops_the_job_in_doubt`).
- A legacy Static request without parameters is refused before any write;
  managed refuses it inside its recipe, after the brightness.
- The validated oracle is checked at admission.
- The matrix collection is chosen only from a complete HID scan: a row the
  scan cannot read refuses the selection, where managed opens every interface
  (`hid.inventory` in [Windows backend replay](windows-backend-replay.md)).
- The saved-override loader refuses a document managed would migrate (an
  older schema, or lighting that managed's visibility normalization changes)
  and preserves its bytes for managed.

## The lighting policy (slice L4a)

`service-lighting-policy-v1` implies `service-lighting-v1` and
`service-profiles-v1`. It sends no command: each request below refuses,
saves a preference or publishes status. The shared rules are in
`openblade_domain::lighting_policy`; the host reads the published status,
the low-power gate and the saved preferences
(`installed/lighting_policy.rs`, `service_status/lighting_policy.rs`).

### Status members

Every status carries managed's lighting policy members:

| Member | Native value |
|---|---|
| `lightingRendererOwnership` | the renderer this process owns, by managed's `OwnershipFor`, in every view and on every publication, a metadata refresh and a power-source observation included: the runtime's public projection (`ReadSource::project_public`), which no user's policy replaces or fails; None once a low-power boundary ended the renderer, or while the custody refuses the renderer's frames (`ReadCustody::authorize_frame`), which is native's lost device (see below) |
| `lightingSuppressions` | `[]`: native has no suppression yet |
| `keyboardLightingControlMode` | the saved mode in the owner's view, OpenBlade otherwise |
| `alwaysOverrideExternalLightingChanges` | the saved policy in the owner's view, false otherwise |
| `lightingRefreshRate` | the saved rate when the published capabilities list it, otherwise 30 Hz; 30 Hz outside the owner's view |

The owner's view reads the committed preferences once per projection
(`Runtime::project_lighting_preferences`); a foreign user's view, the inactive
publication and a status without a private projection keep managed's
inactive-session values (`ControlRequestHandler.ProjectStatus`). Every
projection of the owner's saved members carries them
(`Runtime::project_saved_members`), so an accepted fan request publishes
them with its reply. Where a status read's write capture admits nothing, as
in low power, the thermal policy's read-only projection
(`Runtime::project_saved_read_only`, built with Fan Stop and the triggers)
shows them too, since they read the store alone.

Two known deviations remain until the saved-preference projection reads
every saved member through the preferences capture
(`Runtime::preferences_storage`):

- A competing controller refuses the write capture, so the owner's view
  keeps the inactive-session values, the mode save's own publication
  included.
- After a fan request, its retained projection has no read-only fallback:
  whenever that request's write capture is refused, as in low power, after
  a session or power notice, or with a lost device, the owner's view keeps
  the inactive-session values until a request retains the thermal policy
  again.

Managed publishes no ownership for an unverified device
(ServiceControlRuntime.cs 19952, 20187), which in its steady state is a lost
one: absent, removed, or arrived again and not yet verified. Native's
published `deviceVerified` follows the read source's verification
(`ReadSource::project_device`): it holds across lifecycle notices and read
failures and lapses after the third presence-probe miss in a row, as
managed's does, but also in low power and while read custody is lost, so it
is not that condition.
Native masks the ownership when the custody refuses the renderer's own
frames: the custody's sticky revocation when the device's original custody
is lost, a retained fatal failure, the loaded origin's lifetime, or no
active lifecycle epoch (`Runtime::lighting_ownership`). A renderer that
custody refuses cannot draw. Every publication takes the ownership the
runtime decides as it is published, one that rebases a step's result on the
latest status included (the fan request and the battery update), whatever
`deviceVerified` it copies.

### Requests

The nine operations decode to typed bodies with managed's codec rules
(`IpcMessageCodec.IsWellFormed`). A malformed body closes the connection.
Four are served:

| Request | Reply on exact RZ09-0581 |
|---|---|
| `setIndependentLightingOverride` | Blocked, "The exact model has no independent lighting contract." No gate. |
| `pushUniformLightingFrame` | Blocked: standby, then the delegation, then unavailable controls, then "Uniform host-rendered lighting is unavailable for this laptop." No gate. |
| `setKeyboardLightingControlMode(WindowsDynamicLighting)` | Blocked, "Windows Dynamic Lighting is not available for this keyboard.", before the saved mode is compared |
| `setKeyboardLightingControlMode(OpenBlade)` | under the gate and the device-free preferences capture (the session's exact identity, with no lifecycle, power or competing-controller admission, as managed admits it): Stored "already" unless the saved mode delegates; otherwise the mode is saved, the other preferences kept, and the status published with managed's message, "OpenBlade keyboard lighting control is enabled. No lighting change was applied.", which the diagnostic history records as a Stored summary |
| `reportWindowsDynamicLightingAdvisory` | under the gate: the control session, then Blocked "does not match the verified laptop", since the exact model is not a listed LampArray model; [recorded](#windows-dynamic-lighting-advisory) for a listed one with `service-dynamic-lighting-v1` |

`setExternalLightingOverridePolicy` and `setLightingSuppression` are served by
slice L4b (below). `pulseReactiveKey`, `pushAmbientLightingFrame` and
`setPlaybackMuteIndicator` are decoded and refused in every composition, so
they keep managed's unsupported reply until their slices land. A ladder that would admit a
request to a backend native does not have replies managed's unsupported text
and changes nothing; no native capability record reaches one.

Before the first status publication after a start, each of the four served
requests is refused with "Status is not initialized." and reads nothing.
Over the pipe only these four operations can receive that reply, and managed
never returns it: it initializes its status before any request
(`EnsureInitialized`).

Managed's codec rows, runtime replies, status members and renderer ownership
are recorded by `ServiceControlRuntimeTests.NativeLightingPolicyVectors` in
`tools/openblade-windows-host/tests/data/lighting-policy-vectors.json` and
replayed by `service_status/lighting_ops_tests.rs` and
`readiness_tests/lighting_policy.rs`.

### Differences from managed

- Native reads member names in camelCase and numbers as JSON numbers only,
  where managed's web defaults read any case and quoted numbers
  (`mode/pascal-case`, `uniform/quoted-red`).
- Without `service-dynamic-lighting-v1`, native has no active-user SID apart
  from the caller's token: a report from another user of the control session
  is answered as the active user's (`advisory/other-user`), where managed
  refuses it with the session text. A caller outside the control session is
  closed without a reply, as every native mutation is
  (`advisory/lost-session`).
- The uniform ladder reads the delegation and the controls from the latest
  published status, as managed reads its cached status. Native publishes
  `deviceVerified` while a retained read and its admission hold, and every
  native status is write-blocked between fresh reads, since each write takes
  fresh admission. A uniform frame therefore stops at the controls step
  ("blocked while laptop controls are unavailable") where managed's unblocked
  cache reaches the capability
  (`uniform/color` in the verified scenario); both are Blocked before any
  device. Native publishes the saved mode only in the owner's private
  projection, so a delegated keyboard without one is refused as unavailable
  controls rather than as delegated. Native's metadata publishes every
  external power, classified or not, as unknown (3), so any external power
  reads as unavailable controls, where managed may admit fresh evidence and
  then refuse on the capability.
- A status without the owner's private projection (before the first
  mutation after a start, or when the projection failed) carries the
  inactive-session preference values, where managed shows the saved
  preferences.
- The control mode compares the committed preferences, which read as
  managed's defaults while the configuration is quarantined, so a fenced
  aggregate replies "already" as managed does after a quarantined load.
  Managed, quarantined after it loaded the delegation, replies Blocked with
  the quarantine text.
- The saved mode's publication keeps the renderer ownership, where managed
  publishes None with it until its next status. Its message leads every
  view, followed by the standing diagnostics each native view appends.
- A ladder that would reach a backend native does not have answers in a
  successful response frame with a Failed result, where managed's dispatcher
  answers an operation it does not serve with `success: false` and no body.
  No exact model's request reaches it.

## Suppression and the override policy (slice L4b)

`setLightingSuppression` and `setExternalLightingOverridePolicy` are served
with `service-lighting-policy-v1`. The table, the ladders and managed's
literal replies are `openblade_domain::lighting_policy` (`Suppressions`); the
host owns the locks and the stores (`installed/lighting_suppression.rs`) and
writes only through `Runtime::apply_at`, the one apply the job owner
(`lighting_mutation.rs`) exposes. No command ID or value is new: managed's
`forceWrite` skips only the shortcut that ends a write whose baseline already
matches (`LightingJob::forced`); the per-setter comparisons and a retained
renderer stay, as managed's port keeps them.

### Suppressions

The reasons (display off, user idle), the write an aggregate change still
owes and the console display's own report are in memory, never saved, and the
reasons are published as `lightingSuppressions` in every view, with the
ownership. The ladder follows managed's (ServiceControlRuntime.cs 5180-5317), with the
differences listed below:

| Step | Reply |
|---|---|
| a delegated keyboard | Blocked, the delegation text |
| the reason already in the requested state and nothing owed | Stored, "Lighting power policy state is already current." |
| suppress a reason the profile at the last classified power does not enable | Blocked, "The requested lighting power policy is not enabled." |
| the low-power gate is set | the change is recorded and, on an aggregate edge, the write is owed; Stored, "...without a firmware write while the low-power gate is active." No read or write |
| another controller present (the write capture refuses it) | the same record; Stored, "...without changing externally controlled lighting." |
| power is not classified | Blocked, "...the external power adapter could not be classified; lighting power policy writes are blocked." |
| no aggregate edge and nothing owed | Stored, "Lighting power policy state was updated." |
| otherwise | the desired lighting is applied with `forceWrite`; Applied becomes "Keyboard lighting was switched off by the lighting power policy." or "...restored from the current OpenBlade settings." and clears what was owed |

The desired lighting is the override or profile lighting at the classified
power (`apply_at`), with the suppressions applied: any reason turns it into
Off with no logo mode (managed `ResolveHardwareDesired`). `setLightingOverride`
applies the same projection, so an override stored while a reason holds writes
Off. `LastKnownLighting` remembers the unsuppressed lighting.

The console display is read by the origin tick (`observe_console_display`,
with `service-profile-triggers-v1`): each off or on transition is recorded
whatever the policy, and outside the low-power gate it requests the
display-off reason for the console user, as managed's lifecycle loop does. Owned
HyperBoost exits first at a display-off
([Owned HyperBoost](windows-native-thermal-mutation.md#owned-hyperboost-service-hyperboost-v1)). A
user activation on the lifecycle tick clears the reasons and what they owe,
and a saved profile removes the reasons its policy at the last classified power
no longer enables.

### The override policy

`setExternalLightingOverridePolicy` saves `alwaysOverrideExternalLightingChanges`
under the device-free preferences capture and publishes the preferences with
managed's message. Enabling it while the keyboard is delegated is refused.
Enabling then applies the desired lighting with `forceWrite` (a Failed result
is prefixed "The preference was saved, but the last lighting effect could not
be reapplied."). Disabling replies Stored, "External lighting changes will be
preserved." and releases the renderer when the write capture finds another
controller.

### Differences from managed

- A competing controller is refused by the write capture whether the override
  policy is on or off, so no write reaches the keyboard beside one. A request
  that managed applies beside a controller with the policy on is recorded and
  owed as managed records it for a yielding policy. Slice L4e writes it with
  the policy on (Q2).
- Without `service-lighting-restore-v1` a power change runs no lighting step,
  and `AdoptDisplayOffSuppressionForPowerSource` runs when
  `setLightingOverride` next resolves its lighting, not at the power change.
  The policy and class it reads are then the profile's at the last classified
  power, which a lighting job, a thermal step or the lifecycle tick classifies.
- Every L4b write takes the writers' gate before it classifies power
  (`lighting_write_gate`, shared with `setLightingOverride`): the Fan Stop
  startup fence and the pending laptop-control record pause it, and a
  latched lighting doubt is resolved by a read, never written over. The reply
  is managed's pending refusal. The table keeps the change and owes no write.
  A request that needs no apply (a second reason) meets the same gate.
- A locked console session is not refused by managed's lighting write, and
  native's write capture refuses it. The change is recorded and owed (Stored,
  "...the next policy request writes it once the console session is
  unlocked."). The next suppression request that names a reason the policy
  enables applies it; one that names a reason it does not enable is refused
  first and applies nothing. The display tick asks only on a transition, so it does not retry
  the owed write, and a user activation clears it. The Service's display
  tick records a display-off the same way. Slice L4e writes the locked console
  session's change at once and retires this fallback.
- Any other refusal of the write capture, and an adapter that cannot be
  classified, submit nothing (`refuse_unsent`). What follows depends on who
  asked:
  - The Session Agent gets its refusal (Blocked), and nothing is recorded or
    owed, so the Agent that retries finds the table as it was. Managed records
    an unclassified refusal for the Agent too.
  - The Service's own display report is recorded and its write owed, as
    managed's `RecordLightingSuppressionBlockedByPowerClassification` does
    (20562): the origin tick consumed the transition, and a display-on lost
    here would leave the display-off reason held, at which every restore stops,
    so the keyboard stayed dark until the display went off and on again. With
    L4e the restore pass makes one attempt before it restores
    (`apply_owed_display`, managed 14462 and 20588), every 15 seconds or at a
    lifecycle boundary. It goes through the report's own ladder with a fresh
    capture and classification, at the state the table holds then. Another
    refusal before any submission owes it again. A pause, the low-power gate
    and a latched doubt keep it owed without a read. It is spent when a write
    is made, by the pass or by a request, so a write that may have been
    submitted is not repeated. Without L4e the next policy request writes it.
    Managed owes only the unclassified refusal; native also owes a refused
    capture, which managed's display report does not meet.
- A profile save that removes the last held reason restores the lighting
  through the full admission and the gate. When the restore is not Applied
  the save replies Stored (a Failed reconciliation stays Failed): a save that
  only stored the profiles says "Profiles were stored. Lighting restore
  result: ...", and a save whose reconciliation ran, or that deferred it in
  standby or behind a pending GPU clock confirmation, keeps its message and
  appends " Lighting restore result: ...".
  Native removes the reasons after its reconciliation, whose lighting step
  still finds them held and keeps the keyboard Off. So the restore always
  runs, where managed skips it for a save that changed the active
  application's intent (`activeApplicationIntentChanged`); the keyboard would
  otherwise stay dark. The restore is not attempted after a reconciliation that left a
  write in doubt (as a thermal write pauses on the same record), once the
  save's deadline has passed (it would wait on a dropped step's worker under
  the gate), or in standby. The reply is the save's own, and the removal
  stays owed: the Agent's next release applies it under its own admission,
  as managed continues a deferred lighting step. A restore that cannot be admitted (another
  controller, a locked session), and an adapter that fresh evidence does not
  classify (managed restores only at PluggedIn, Battery or UsbC), leave the
  keyboard as it is. The lighting members the restore confirmed are
  published with the save, as the suppression release publishes its own. A
  save has the recipe budget without profile triggers, as the other writers
  have.
- A suppression switches the keyboard off whatever the desired lighting is.
  Managed keeps `controlsKeyboardEffect` on the projection, which this
  model's capability table refuses, so native projects a flagged desired
  lighting to the unflagged Off. The restore writes the desired lighting
  itself and keeps the capability refusal for a flagged value.
- The configured check reads the profile at the last classified power. A
  fresh Service has classified none, so an enabled reason reads as not
  enabled until a job classifies power; classifying first would read the
  device before a check that managed makes without it.
- Native checks another controller before it classifies power, where
  managed classifies first, and publishes the saved preference's status
  message with the other standing diagnostics of its views.
- Disabling the policy in standby replies as managed does and releases
  nothing; disabling beside another controller releases the renderer and
  publishes the ownership.
- The independent-lighting reply (5278-5289) is unreachable: the exact model
  has no independent lighting contract. The domain keeps its text and rule.
- Disabling releases the renderer on any competing controller. Managed keeps
  an explicitly owned renderer beside Synapse; native has no explicit
  ownership yet.
- `AcknowledgeIntentionalWithoutReadback` clears a lighting external-change
  latch that no native path sets yet.
- The Service's own display transitions publish with the next status read,
  which carries every public member.
- A reapply with nothing saved is refused ("The saved lighting could not be
  resolved; lighting was not changed."); managed resolves its default
  profiles, which are Off. Enabling in standby saves the preference and
  applies nothing.
- A suppression request checks the classified power class again when its
  write job runs: a class that changed in between writes nothing.

## Lighting that follows power and apps

With `service-lighting-restore-v1`, a change of power source, foreground
application, saved profile or signed-in user also applies the lighting then in
effect, after performance, fans and the battery policy (`lighting_step.rs`,
managed `ApplyFullTransitionAsync`). That is the manual choice while it lasts,
then the active application rule's lighting, then the power profile's. While a
suppression holds it is Off, and a power change first adopts a display-off
report that the new source's policy enables.

The step is not a new write path. It takes the automatic writers' capture,
classifies power, and runs the one lighting job, which reads first: a
keyboard that already shows the lighting, drawn by the renderer OpenBlade
still owns, gets no write, and the step reports nothing. Around it:

- The Fan Stop fence, a pending laptop-control record, the low-power gate, and
  a thermal or battery write in doubt stop the step.
- After a lighting write in doubt the step first only reads, and then writes
  nothing at that power source
  ([A lighting write in doubt](#a-lighting-write-in-doubt)).
- Lighting changed outside OpenBlade is kept, with managed's "Automatic
  lighting profile application is paused because the setting changed outside
  OpenBlade.", unless the user turned the override policy on. A user's
  activation applies over it, and so does that user's lighting startup, which
  lasts until a reconciliation has applied the lighting once or a competing
  controller dropped the one it was owed (`Started`). It is apart from
  the startup of performance and fans. A keyboard that then reads as saved gets no
  write, and its renderer's keepalive goes on. Another controller found during the step
  yields the keyboard as for every automatic writer.
- A keyboard turned Off while another controller was detected is such a change
  too; a failed look for controllers alone is not. Native reads no lighting
  beside a controller, so it remembers that one kept it from the keyboard, and
  the first step after the controller left reads before it writes: Off where the saved lighting is lit is kept and reported
  as changed outside OpenBlade, unless OpenBlade wrote that Off
  (`Runtime::keep_external_off`). A lighting job that confirms OpenBlade's own
  lighting ends that. A keepalive frame does not: it does not read whether the
  keyboard is lit.
- A refusal before anything was sent stays owed when its cause may clear by
  itself. Its retry repeats no step that may have been submitted.
- A lighting refusal holds back no performance, fan or battery retry.

Three differences from managed:

- A keyboard delegated to Windows Dynamic Lighting counts as needing nothing.
  Managed skips it too, but reports it as paused and the whole change as not
  applied.
- A competing controller present when the change arrives refuses performance,
  fans and the battery policy, as before. With the override policy on, the
  lighting for a power change, an activation or an ended application is then
  drawn by the restore pass at the next origin tick
  (`Runtime::owe_lighting_beside_controller`); with it off, nothing is owed.
  Native records no new foreground application beside a controller, so an
  application rule's lighting waits until the first report after it left.
- An Off set beside a controller is found at the first change after that
  controller left, where managed reports it while the controller still runs.
  An Off with another cause in between is kept as well.

### A lighting write in doubt

A lighting write that may have been sent and was not confirmed leaves the
lighting in doubt at its power source: the Windows power generation and the
adapter class. The session keeps that in one place (`Session::doubted`, managed
`PendingWriteConfirmationTracker`), and `Claim` sets it for every writer: a
request, an automatic step, a keepalive or stream frame, and the standby Off.
A request or step dropped while its job runs leaves the doubt too, at the class
that job read. One dropped before the lane registered the job sent nothing and
leaves none.

While it stands, no automatic cause writes lighting at that power source: a
retry, a report, an expired lease, an activation, a profile save, a restore, a
suppression, a resume or the standby Off. `Runtime::lighting_held` decides it
directly before the write. Managed excludes the pending lighting from every
transition and refuses its scoped writes, restore and standby Off in the same
way (`GetWriteExclusions`, ServiceControlRuntime.cs 17314-17316 and
19661-19668; 15293; 14526; 13667). The reply is "The keyboard lighting was not
changed because an earlier lighting change could not be confirmed. Set the
lighting again if the keyboard does not show it." A restore pass held back says
nothing, so that reply stays. The status names Lighting in `unconfirmedWrites`
until the doubt ends.

It ends in one of these ways:

- The power source changes, to another generation or another class. Its
  lighting is a new destination, so it is drawn (managed 18865 and
  19425-19433). A class that a reconciliation at that adapter read ends it too
  when that step only read the keyboard and the first adapter is back by the
  next one. Three cases stay held, and any other way below or an unplug ends
  them: a class that only a thermal or battery request read, one whose
  reconciliation stopped before its lighting step, and a write dropped before
  its job had read a class.
- The user sets, steps or clears the lighting. Managed refuses that too while
  the write is pending (15006, 15293). Native only reads at the first request
  if nothing has read the keyboard since the write, and writes at the next one.
  That first reply says that OpenBlade must confirm the current laptop state
  first. It does not say that a second try writes.
- A lighting job confirms OpenBlade's own lighting.
- A read finds the keyboard Off after an Off in doubt, as managed settles it
  (`ReconcilePendingWriteConfirmations`, 19441). No other read ends it, since a
  lit effect has no readback. Here native is stricter: managed also drops a
  pending lit write once the keyboard reads Off with no other controller
  running (19561-19575).

One reading of the adapter is enough for the first way, and it counts before
the write that follows is admitted. A wrong one replays nothing: the write in
doubt is never sent again. The next one has its own admission, sends the
lighting saved for the class its own job reads, and leaves a doubt of its own.
Managed ends its pending entry at one classification too.

A Fan Stop is refused only until the keyboard was read once. Managed refuses it
for as long as the write is pending.

A profile save or an activation that changes the lighting is stored and not
drawn while the doubt stands, as in managed. There an activation (1738-1745)
takes the second branch at 17316, which still leaves the pending lighting out,
and a save (2223-2231) applies nothing at all while a pending write blocks
writes (16566). Native still applies performance, fans and the battery policy.
The new lighting appears at the next power source or when the user sets the
lighting.

## Host-rendered effects (slice L4c)

`service-lighting-effects-v2` implies `service-lighting-v1` and adds the
effects managed renders on the host: Reactive, Ripple, Ambient Awareness,
Audio Meter and an imported Sequence. Each draws through the same 03/0B matrix
frame, 03/0A handshake and collection as the streamed effects, so no command,
report or setter is new (`the_host_rendered_effects_build_no_command`). Package readers refuse the feature and its capability
marker by name.

### Admission

Audio Meter and Sequence are listed in the semantic admission manifest
(`Rz09_0581_02e0_3_01_LightingSemanticAdmission.json`), amended in its own
commit with managed's list and both pins, with evidence in
`evidence/source-reviewed-blades/2026-12-09-rz09-0581-host-rendered-effects-admission.json`.
The evidence is the code: managed builds Audio Meter as the Ambient Awareness
session-frame effect, whose frames and a Sequence's decoded frames both reach
the device only through `WriteMatrixCoreAsync`, which projects the frame and
sends the admitted 03/0B report. Reactive and Ripple were already listed.
A request is admitted only when the manifest it embeds lists its
effect (`lighting_lists`, applied in `target` for Off and for every lit
effect): `a_request_for_an_effect_the_manifest_omits_sends_nothing` pins that
a request for an unlisted effect is stored and refused with nothing sent, and
`only_the_effects_the_manifest_lists_are_admitted` and
`the_renderers_effect_names_are_the_manifests` fail if the manifest and the
renderers' names differ (a new effect variant needs an ordinal there and a
raised `VARIANTS`, and then the test requires it drawn and listed). A Sequence naming another layout is stored and refused, as
managed's effect constructor refuses it.

### What each effect shows before input arrives

Key pulses, session frames and the mute overlay belong to the input slice.
Until then Reactive and Ripple draw their idle frame (black, per-key content)
and keep it alive on the 5 s idle interval at either refresh rate, and Ambient
Awareness and Audio Meter draw uniform black once and hold: managed's
`GetNextFrameDelay` is null, so its stream ends and nothing keeps the frame
alive. The seam is `Animation::pulse`, which records a pulse exactly as
managed's `Pulse` does (the layout holes refuse it) and is exercised by the
vectors.

### Timing

Managed's `NextFrameDelay` moved from `Effect` to `Animation`, because the
key-triggered effects and the sequence derive it from state: the active
pulses, or the timeline's frame position. `Animation::next_delay` and
`advance` return `None` for an effect with no further frame; the stream's
deadline is then `None` and the loop waits to be woken. Reactive and Ripple
follow the selected refresh rate (`UsesSelectableCadence`); the session frame
and the sequence do not. A Sequence plays its decoded frames in whole
milliseconds, wraps when it loops, ends after drawing its last frame when it
does not, and holds a single frame.

### Records

The capability record gains a `lightingEffects` group publishing
Reactive, Ripple, Ambient Awareness, Audio Meter and Sequence beside the
streamed effects, and the ownership states 4, 10, 11, 12 and 14 follow the
renderer. `supportsUniformLightingFrames` stays false: the session frames
that would use it are not accepted yet.

### Differences from managed

- Native starts a stream's first deadline from elapsed time zero, as the
  streamed effects do, not from the elapsed time at the stream's start.
- Without the input slice no pulse or session frame can arrive, so a
  Reactive or Ripple renderer never leaves its idle frame.
- A held renderer with no further deadline (Ambient Awareness, Audio Meter, a
  single-frame or ended Sequence) still has its competing-controller check on
  every origin tick (500 ms), which captures the request's full admission each
  time, where Static takes its capture at the keepalive cadence. Managed
  relinquishes lighting on a competing controller from its periodic
  observation loop every 15 s, so native checks more often than managed. The
  capture is kept because a separate cadence would need new state in the
  shared owner.
- After a pause the stream's deadline is caught up exactly as managed's
  `AdvanceFrameDeadline` walks it, boundary by boundary; a looped Sequence
  adds whole loops at once (the deadlines repeat every loop once the cursor is
  on one) so a long pause costs constant time under the operation gate. The
  skip is pinned equal to the walk (`skipping_loops_equals_the_boundary_walk`)
  and a 12 hour pause over 1363 one-millisecond frames
  (`a_long_pause_is_caught_up_in_bounded_steps`).
- A refused chance at or past an unlooped Sequence's end keeps its deadline,
  so the last frame is drawn once a reading admits it.

## Host lighting input (slice L4d)

`service-lighting-input-v1` implies the policy and the host-rendered effects
and serves `pulseReactiveKey`, `pushAmbientLightingFrame` and
`setPlaybackMuteIndicator` for the active console session's Agent. Package
readers refuse the feature and its capability marker by name. It adds no
command: every frame goes through `Runtime::submit_frame`, the stream's own
submission of the admitted 03/0B report, and the one recovery through the
recipe owner's `apply_at` (`the_host_lighting_input_builds_no_command`).

| Request | Managed | Native |
|---|---|---|
| `pulseReactiveKey` | The ladder, a queue of 1024 trimmed to 256, a stream wake, no gate | The same ladder (`pulse_input`), the same queue on the renderer's stream, a wake, no gate and no hardware |
| `pushAmbientLightingFrame` | The ladder, the frame in the effect, one write | The same ladder, the frame in the animation's single slot (latest wins), one frame drawn at once by `Runtime::input_frame` |
| `setPlaybackMuteIndicator` | The flag and one redraw of an active effect, restored on failure | The flag (slot 2 painted FF0000 before the regional projection) and one redraw of an animated renderer, restored on failure |
| `pushUniformLightingFrame` | Accepted | Still refused (L4a): the exact model has no uniform frame |

### Frames

`input_frame` is `stream_frame` without the due check and with the same
admission order: the gate, the low-power boundary, the port, a latched doubt,
the Fan Stop block, a clean controller reading no older than 1 s
(`Clean::admits`, which runs the frame admission), the frame budget, the
claim and settle, and a retire on failure. It waits for the gate at most the
500 ms frame budget and then replies Blocked, "Keyboard lighting is busy with
another request. The frame was not written." A written frame is Applied. A
refused or unconfirmed frame is Failed, ends the renderer and publishes
`Faulted` ownership (9); an unconfirmed one also latches the doubt. A pulse
drains into the animation at the next frame, stamped from the Agent's QPC
reading by its age at receipt, or at the drain when the stamp is missing or
not later than the effect's start.

### Persistent connections (G10)

After a first Pulse, Ambient or Uniform request a connection serves only that
class, with no read deadline between requests (each frame keeps its frame
budget). A request of another class, or one from a caller that lost the active
console session, is answered with managed's failure response (`Success: false`,
"A lighting input stream accepts only one request type." or "Another Windows
session currently controls OpenBlade hardware.") and the connection closes,
as managed's pipe server does for a transport failure. A Failed operation result
is an ordinary reply and keeps the connection open. At most two lighting streams exist; a third gets
CapacityUnavailable, "The service has reached its lighting stream capacity."
The connections count against the 14 of the pipe server. One source-lock take
per connection yields the `LightingInput` handle; every request re-checks the
caller against the active console pair. Mute is an ordinary unary request.

### Locked sessions (Q7)

The Agent's frames continue while the console session is locked, as managed's
do. The stream's clean reading uses `Capture::Frame` (`FrameGuard`), which
admits the console session whether or not it is locked and is never a read or
write proof, so no exchange, setter or keepalive job can use it; the frame
admission (`authorize_frame`) requires only that the session the reading was
taken for is still the console's (`frame_session`). Another session or user is
refused before the runtime. The thermal capture keeps its lock refusal.
Without slice L4e a Static renderer's keepalive job still pauses while the
session is locked; with it the keepalive continues.

### Recovery (Q8)

A frame known not to have been submitted ends the renderer, publishes
`Faulted` and owes the pair one automatic recovery. The next origin tick
captures the intent, passes the lighting write gate and power classification
and applies the desired lighting once (`recover_lighting`, forced, consumed
before the write). A locked session keeps it owed (slice L4e runs it, and
folds it into the restore candidate); a competing controller, a
pause, a latched doubt or low power drops it, as does a suspend and resume
since the frame failed that no tick saw (the recovery carries the low-power
generation its renderer was drawn under, as managed clears its candidate at the
boundary), and so does anything that ends or replaces the renderer it was owed
to: a request that draws a new renderer, a retire at a boundary or at Stop
(`Session::clear_fault`). A frame that may
have been submitted owes none: the doubt resolves read-only on the next request
and nothing replays. A renderer a recovery drew owes none in turn until one
of its frames has been written, so a refusal that persists is one retry, not a
loop at the origin tick's rate (managed: a persistent failure must not become an
unbounded retry loop), while a later transient refusal is owed its own recovery
again, as managed re-arms after a successful recovery. A request that draws the
renderer anew also clears the mark; one that keeps it (the same settings) does
not.
`Session::arm_recovery` arms it; with slice L4e an applied unmute runs it at
once.

### Differences from managed

- A frame waits for the gate only for the frame budget and then replies busy
  (managed's port waits without a bound).
- A frame with no clean reading replies as for unavailable controls; managed
  writes. The stored frame draws with the next push.
- The input ladders read the laptop-control pause, which holds the Fan Stop
  block (a frame also checks the block itself after the gate wait), but
  not a cached verification: every native status is write-blocked between
  reads, so reading it would refuse every frame. An unverified device reaches
  the renderer check, and the frame admission is the hardware gate
  (`readiness_tests/lighting_policy.rs` documents the four affected replies).
- The capability record publishes `supportsPlaybackMuteIndicator`; a verified
  mute with no renderer is kept as the flag and Applied (managed: unavailable
  for this laptop).
- A mute change over a Static renderer redraws at the next origin tick (at
  most 500 ms) through the keepalive; there is no rollback for it. A keepalive
  job in flight keeps the due the mute moved (`Session::defer_from`).
- A mute change that waits a whole frame budget for the gate replies Blocked,
  "Keyboard lighting is busy with another request. The playback mute indicator
  was not changed." (`MUTE_BUSY`); the frame's reply says the frame was not
  written. Managed has no Busy reply.
- `Faulted` from a stream frame is published at the next origin tick; one
  from an input request is published before its reply.
- A recovery publishes no message and writes no history text, where managed
  records its recovery in both.
- A session frame and the mute flag change under the operation gate, after the
  wait, so a Busy reply leaves neither visible to the stream. A mute change over
  a Static renderer sets the flag at once, with no gate, as no frame is drawn.
- A pulse past the 102-slot canvas replies Failed, "Reactive lighting input
  could not be applied."; a hole is accepted and drops at the drain.

## Ownership and restore (slice L4e)

`service-lighting-restore-v1` composes the host input and the profile
triggers and adds managed's lighting ownership: the yield to a competing
controller (G11), the 15 s restore pass (G12), the lighting latch, and the
console session's automatic writes while it is locked. The runtime is
`installed/lighting_restore.rs`; managed's predicates and texts are
`openblade_domain::lighting_policy::Yield` and its `RESTORE_*` constants.
Both package readers refuse the feature by name. It adds no command: every
write is an existing 03/0B frame or lighting job.

### Automatic writes and the yield (G11)

Every automatic lighting writer takes one capture,
`Runtime::capture_automatic`: the Static keepalive and the stream's clean
reading on the origin tick, the suppression write and the display tick, the
reapply when the override policy is enabled, the Faulted recovery and the
restore pass. It reads the saved override policy under the operation gate,
which every policy change also holds.

- With the policy on, the capture (`Capture::Lighting { beside_controller }`,
  or `Capture::BesideFrame` for a clean reading) admits a present competing
  controller (Q2). The AC line status and every other check stay fresh on
  each write, and the inventory is still sampled, so the job knows it wrote
  beside one (`Fresh::beside_competitor`).
- With the policy off, a competitor refuses the capture, and the typed
  refusal says whether a controller was named or detection only warned
  (`controller_named`). Managed's predicates (16312-16331) then decide:

| Predicate | Managed | Native |
|---|---|---|
| Yield | `!AO && (latched \|\| warning \|\| controller)` | the same |
| Relinquish | `Yield && (latched \|\| controller && !explicit)` | the same, or any named controller |
| Pause | `Yield && !Discard` | the same, without a named controller |

A relinquish ends the renderer without a write, forgets the restore
candidate, the explicit ownership and the pause, publishes None and managed's
yield message when it released anything. A pause keeps them, withdraws an
animated renderer's clean reading so no frame is written until a tick admits
one again, and publishes the pause message once per episode; a capture that
admits a write, or the end of the renderer, closes the episode (managed 18761,
22751). Explicit ownership follows managed: an applied lit
`setLightingOverride` or brightness step owns the renderer; Off, a relinquish
and a retire at a boundary or Stop clear it. A lighting request that a
competitor refuses still refuses before its store (D2). What it remembered
then yields as managed's relinquish before each request decides it
(16235-16262), from the same saved policy: with the policy on nothing yields
(the renderer keeps writing beside the competitor), an unreadable policy
counts as off, and nothing yields while a laptop-control record is pending or
Fan Stop blocks hardware.

### The locked console session

The automatic lighting capture admits the console session while it is
locked, as managed writes it: the suppression and its display tick, the
override reapply, the Static keepalive, the Faulted recovery and the restore.
Another session, or none, is refused (`Gates::session` over
`console_admits`, the one session check every capture runs; `Gates` also
decides which capture admits a competitor). The thermal capture keeps its lock refusal. This retires
L4b's record-and-owe fallback for a locked console and L4d's Static keepalive
pause while locked; without the feature both stay as described above.

### The restore pass (G12)

Every 30th 500 ms origin tick (managed's 15 s), after the owned renderer's
step, the tick runs `restore_lighting` under the gate it holds; a pass that
falls due while a request holds the gate runs at the next tick that gets it.
In managed's order (14428-14727):

1. A write pause or the low-power gate returns; so does no console user.
2. A delegated keyboard drops the pending candidate.
3. The candidate: the pending restore for the console pair, or, with the
   policy on and the latch set, the correction `LastKnownLighting ?? desired`.
   Nothing else is restored.
4. Any held suppression returns without a write and keeps the candidate.
5. The capture yields (above) or, refused, keeps the candidate
   (`RESTORE_DEFERRED`). While a [write in doubt](#a-lighting-write-in-doubt)
   holds automatic lighting back, the pass keeps the candidate, asks for no
   power class and publishes nothing, as managed returns there
   (14526-14529). If nothing has read the keyboard since that write, the pass
   reads it. A device that does not answer that read is asked again after
   15 s, then 30 s and so on, apart from the waits in step 6.
6. An unclassified power class keeps the candidate. After a pass whose
   adapter query got no reply, the next ones ask for nothing for 15 s, then
   30 s, doubling up to 5 minutes, since each unanswered request spends a
   transaction ID until the Service restarts (`step_spacing`). An answered
   thermal read, if the last one had gone unanswered too, and a session, power
   or suspend notice each let the next pass ask again. Managed asks every
   15 s, since its IDs start again with each session.
7. The candidate is consumed before the write. An owned renderer, explicit
   or not, is kept unless this is a correction (14561-14571, 22942).
8. The candidate is applied, forced with the policy on.

A write refused before anything was submitted owes the candidate again
(Deferred). One that failed or may have been submitted publishes `Faulted`
with managed's failure text (`RESTORE_FAILED`) and is not retried; an
uncertain one latched the doubt, which the next request resolves read-only.
Success publishes `RESTORE_APPLIED`.

The Q8 recovery (`Session::recovery`) and the pending restore
(`Session::pending`) are separate members, as managed's
`faultedLightingRecovery` and `pendingLightingRestore` are (F4), so arming a
recovery keeps a pending restore. Slice L4f arms the startup, suspend and
low-power-request candidates. An applied request consumes a pending restore
(managed `UpdateOwnedLightingSnapshot`). An applied unmute runs an
owed recovery at once (managed `ReconcileUnmutedLightingRendererAsync`),
waiting for the gate only the frame budget.

### The lighting latch

`externalChanges` carries `3` (Lighting) while the latch is set:

- set when a lighting job read the keyboard Off before a write that wanted it
  lit, beside a competing controller or a detection warning, or read back
  another logo than the one it wrote;
- cleared by an applied `setLightingOverride` or brightness step, an applied
  Faulted recovery (22819), enabling the override policy, and a restart;
  disabling the policy keeps it.

An Off with no competitor is unattributed (a lid, standby or a stopped
renderer explain it) and never latches. Neither does an Off OpenBlade wrote
itself, such as its display-off suppression, once its final reading confirmed
it: until a lit job or a lit reading, it is OpenBlade's confirmed baseline, as
managed compares against its own. An Off whose setter the firmware ignored
claims nothing. With the policy off the latch yields: the next keepalive
relinquishes the renderer. With it on, each pass
corrects the change and repeats while the latch stays set, as managed's does.

Q4: managed's restore reads no lighting. `ObserveAsync` reads it on status
requests (ControlRequestHandler.cs 498) and on the periodic loop only when a
thermal convergence or a pending observation is due, so the native latch
moves only when a lighting job reads, and no periodic lighting read is added
(the read the Service owes under a new read admission reads no lighting).

### Differences from managed

- With the policy off, a named controller relinquishes an explicit renderer
  too; managed keeps it and its port keeps writing. Native writes nothing
  beside a controller with the policy off, so a kept renderer could only
  freeze. The yield rows of `lighting-policy-vectors.json` record managed's
  behavior, and the replay asserts both deviations.
- A detection warning pauses an explicit renderer and publishes the pause
  message at its keepalive; managed publishes it only from a restore with a
  candidate.
- The restore runs before the keyboard Driver-mode step on the origin tick;
  managed's periodic loop runs it after.
- An Off candidate is applied without `forceWrite`, so the job's own read
  decides the no-op that managed decides from its cached confirmed state.
- Yield, pause and restore messages publish as the lighting policy message
  and write no history text.
- Only an automatic write can read beside a competitor, since a request is
  refused first, so the latch's Off evidence comes only from those writes.
- Managed clears the explicit ownership on delegation to Windows Dynamic
  Lighting; the exact model refuses delegation, so native never does.

## Lifecycle lighting (slice L4f)

Slice L4f (G13) arms the restore pass's pending candidate at the lifecycle
boundaries and, composed with `service-keyboard-driver-mode-v1`, turns the
keyboard Off before a suspend. It needs no new feature: the candidates and
the resume restore come with `service-lighting-restore-v1`, and the Off runs
in the Driver-mode owner's low-power preparation, which only that
composition compiles. The runtime is `installed/lighting_lifecycle.rs`; the
texts are `openblade_domain::lighting_policy::{STANDBY_DEFERRED, standby}`.
It adds no command: the Off is one lighting job, `LightingJob::standby`,
over the reviewed 03/83 query and 03/03 setter.

### Candidates

A candidate names its console pair, or none for whoever holds the console,
and whether a lifecycle boundary armed it. Each resolves the user's saved
desired lighting at the power class the restore classifies (Q5); a candidate
carries no settings of its own.

- **Startup.** `Runtime::native` arms one for whoever holds the console and
  makes the pass due at the first origin tick (managed's startup
  `pendingLightingRestore`).
- **Suspend.** A boundary that ends a renderer keeps it as the owner's
  lifecycle candidate, unless one is already owed (managed 13619-13625,
  14341-14353). Every owned renderer is lit, and managed's
  `IsExplicitLightingOwnership` tests the renderer kind, not the explicit
  flag, so a renderer the restore pass drew is kept as the user's own is.
  Nothing else redraws it after the resume. A candidate already owed is a
  request stored in low power before the boundary's tick ended the
  renderer; it stays, as managed keeps it.
- **A request in low power** is stored as before. Its desired lighting
  becomes the caller's lifecycle candidate, and a Stored reply says
  managed's "Lighting intent was stored and will be applied after standby."
  (`DeferLightingIntentForLowPower`). A refused store keeps its refusal and
  owes nothing.

The pass runs at once when the low-power generation moves: the first origin
tick after a resume, or a display-on that recovers a missed one, runs it
after the power step (`Ownership::tick`). The restore pass's rules apply
unchanged: with the policy off nothing is written beside a competing
controller and the yield forgets the candidate; a held suppression, the
latch or a write pause keeps it; a candidate refused for missing evidence,
such as an unclassified power class, waits for the next 15 s pass. The
candidate is consumed before its write, so a write that may have been
submitted is not replayed. Pulses, session frames and mute changes in low
power keep slice L4d's standby replies.

### The keyboard Off before a suspend

`prepare_for_low_power` runs once per suspend generation. Its lighting step
runs first, ahead of the Fan Stop handback, the display-brightness release,
the keyboard Normal-mode release and the HyperBoost exit, as managed's
`PrepareForLowPowerCoreAsync` turns lighting Off first (13464-13470).
`turn_off_lighting_for_standby`, in managed's order:

1. It waits for the operation gate within its share (`EXHAUSTED`).
2. A generation no longer current, or no longer suspending, is stale
   (`STALE`).
3. The renderer ends without a write and is kept as above.
4. A delegated keyboard or a write in doubt at this power source skips it
   (`UNAUTHORIZED`). The
   delegation is read from the console user's saved preferences; nobody at
   the console delegates nothing, and unreadable preferences skip the Off.
5. The Service cleanup admission for the generation
   (`CleanupScope::LowPower`): origin and package trust, the lifecycle
   fence, a known Windows power kind, competing-controller absence (a named
   controller or a detection warning refuses it) and the exact original
   custody. The lane also refuses it while the Fan Stop guardian holds the
   hardware (`BLOCKED`).
6. The job reads the brightness. A zero reading is the confirmed Off with no
   setter, as managed's zero baseline is. Otherwise it sets zero and reads it
   back once. A confirmed Off is OpenBlade's own confirmed Off: a later Off
   reading is no external change, and a latched change is acknowledged
   (`CONFIRMED`). A setter whose acknowledgement or readback is not
   confirmed may have been submitted: the reply is Failed and the claim
   latches the doubt, which the next request resolves read-only. One that
   submitted nothing is Blocked. A share that ends before the lane registers
   the job, or before it runs, submitted nothing either: the reply is
   managed's `EXHAUSTED` and nothing is latched. Nothing is replayed.

The reply is published as the lighting policy message at the next origin
tick. Only fatal admission evidence is an error, which stops the Service as
the keyboard release's does.

The step's share is what the window holds beyond the keyboard's share, at
most managed's 2 s (`lighting_share`): 600 ms of a fresh 1.5 s window, none
once only the keyboard's 900 ms is left. The build checks that the window is
the notice's maximum age, that `lighting_share` of the whole window is
`drain_plan::STANDBY_LIGHTING`, and that the lighting and keyboard shares fit
the window. Every step takes its share of what is left of the window when it
starts, so the Fan Stop handback then has what the Off left beyond the
keyboard's share; a handback with no time left still latches its owner's
Auto, as a slow owner's does. Stop runs no lighting Off.

### Differences from managed

- A candidate resolves the saved desired lighting, not managed's
  `lastOwnedLightingSettings`, so a restore never reapplies a transient
  renderer (Q5).
- After an unexpected exit managed restores `LastKnownLighting`. A native
  process that ended while it owned the laptop leaves its owner run open, so
  the next process never writes and restores nothing
  ([restart continuity](windows-native-package-epochs.md#restart-continuity)).
  The startup candidate restores the desired lighting only after a clean end.
- On an unclassified power class managed restores a lifecycle candidate;
  native keeps every candidate for the next pass, since `apply_target`
  resolves the desired lighting at a classified class only.
- There is no separate arrival trigger: the custody is exact-device, so an
  arrival is a new Service instance with its startup candidate.
- Managed tracks `lastLightingOffSuspendGeneration`; native's preparation
  already runs once per generation.
- The renderer, its fault and an owed recovery end at the boundary whatever
  the Off's admission decides, and the renderer is kept as the candidate.
  Managed's Off changes them only once its port ran, so a refused Off leaves
  the renderer to its own boundary invalidation.
- The Off runs whether or not a renderer is owned. Managed runs it through
  its retained lighting port and, without one, replies Stored "No retained
  keyboard lighting port was available for standby Off."
- Fan Stop guardian delegation refuses the cleanup admission, so the Off is
  Blocked; managed fails with its "could not be prepared" text.
- The two "not confirmed" replies use native text: managed's port reports
  the setter's or readback's own failure.

The `standby` rows of `lighting-policy-vectors.json` record managed's Off
(`TurnOffLightingForLowPowerAsync`) after an explicit Static renderer, again
for the same generation, beside a named controller and beside a detection
warning, and a Static request in low power. The replays
(`managed_standby_off_rows_replay_with_the_documented_deviations`,
`the_managed_standby_request_row_replays`) match every status and text and
assert the renderer deviation above.

## RZ09-0528 host-rendered effects (slice K8a)

`lighting_effects/rz09_0528.rs` and the files beside it port the keyboard
effects managed renders for the RZ09-0528 (`1532:02C6`) as pure functions.
Settings, the random seed, key pulses, session frames and the elapsed time go
in; the 6x17 canvas and its six 55-byte payload rows come out. The reference is
`Rz090528SynapseEffects.cs`, `Rz090528MatrixLighting.cs`,
`Rz090528RegionalFrameProjection.cs` and `CreateEffect` in
`Rz090528BrightnessLightingFactory.cs`.

No Service or Agent build contains this code. Only a test build with
`service-lighting-effects-v2` compiles the module, so there is no new feature,
marker, manifest entry or CI lane, and no dead-code allowance.
`only_tests_build_the_rz09_0528_renderers` fails when the module leaves its
test gate or another source names it, and
`the_host_rendered_effects_build_no_command` covers its files. The slice that
adds this model's frame writer lifts the gate.

### Requests

`settings::request` refuses what managed refuses: settings that fail
`is_well_formed`, an effect the model's contract row does not list, a Sequence
for another keyboard, and Breathing or Reactive without parameters. Those last
two are well formed, but `CreateEffect` has no case for them on this model; the
RZ09-0581 accepts them. Off is a request without a renderer.

### What is shared with the RZ09-0581

The two models share what managed defines identically for both: interpolation
between captured frames, color scaling, the random color pair, the Starlight
timing, the pulse ages, the Ripple bands and the Sequence timeline. The layout,
projection and oracle readers are shared too, and take each model's values as
one argument. The RZ09-0581 vectors are unchanged and still pass.

These belong to the RZ09-0528 and are never read from the other model:

| Item | RZ09-0528 |
| --- | --- |
| Rounding | Half to even. The RZ09-0581 rounds half away from zero. |
| Palette | 24 colors in the model's own order |
| Spectrum | 34,034 ms, in six sectors |
| Breathing | 7 s: a 2 s fade in, 1.5 s full, a 2 s fade out, 1.5 s black |
| Reactive | 0.5, 1.5 or 2 s fade |
| Tidal | 100 captured frames in 5 s |
| Wave and Wheel | 25 captured frames in 1 s |
| Fire | 171 captured frames in 8.55 s, faded in over the first 3.5 s |
| Frame interval | 33.3333 ms for every animated effect; there is no 60 Hz choice |
| Layout | `Blade16AmdKeyboardLightingLayout.json`, its six tables and its holes |
| Right Alt | Canvas slot 91. Slot 94 has no key and takes no pulse. |
| Frame | Six rows of `FF row 00 10` and 17 RGB colors, instead of one report |

The layout and the three oracle fixtures are embedded byte for byte. Each must
match its approved SHA-256 and every reviewed member, or its effects are
unsupported.

### Vectors

`WindowsNativeRz090528LightingVectorTests` records
`tests/data/rz09-0528-lighting-effect-vectors.json` from the managed classes.
Set `OPENBLADE_REGENERATE_NATIVE_RZ09_0528_LIGHTING_VECTORS` to 1 to rewrite it.
The native tests replay:

- 67 requests, of which managed refuses 39;
- 1,127 single frames with their delays, over every effect, color mode,
  direction and duration: both sides of each period end and phase change, late
  frames, uptimes up to the largest `TimeSpan`, two seeds, a pulse offered to
  every slot, and session frames that light a hole. Each digest covers the
  canvas and its rows in all six physical layouts;
- 58 runs of 250 or 750 consecutive frames, one digest each;
- managed's own fingerprint of all 256 layout bytes.

In a release build the most expensive frame is Ripple with every key pulsed at
once, at about 29 microseconds with its projection and rows. Every other effect
takes about 2 microseconds or less. A frame allocates nothing.

### Differences from managed

- The seed is drawn only for random Breathing and random Tidal. Managed draws
  one for every Breathing and Tidal effect.
- An effect that holds its frame has no next delay. Managed returns an infinite
  wait for Static, Ambient Awareness and Audio Meter, and null for a Sequence of
  one frame or one that ended.
- A refused pulse, session frame or negative time returns `false` or `None`
  where managed throws. A pulse for slot 94 is refused, which managed's port
  ignores before it reaches the effect.

### Still to do

The writer slice needs the row and latch commands, their transaction IDs, the
frame deadlines, activation, brightness steps, restoration and the served mask,
each from this model's managed port. Nothing here has run on a laptop.

## Guards

`lighting_guard_tests.rs` fails when non-test source names a lighting setter,
the matrix frame encoder or the handshake outside its codec, the recipe and
the semantic admission, builds a lighting job outside `lighting_mutation.rs`,
changes the class, query or setter IDs the codecs build, or enables
`lighting-setters` from another feature. It also fails when a lighting policy
file names a report, setter, job, frame, renderer handle or write permit, and
when managed's `forceWrite` is set outside the job owner or read outside the
lighting recipe (`lighting.rs`). The host-rendered effects' files name no report,
command ID, setter, job, frame encoder or write permit, and so do the host
lighting input's runtime and stream connection, the ownership and restore
runtime and the lifecycle runtime (`lighting_lifecycle.rs`), whose one
keyboard job, `LightingJob::standby`, is built in `lighting_mutation.rs`. Only the lighting ownership chooses the captures that admit
a locked console or a present controller.

## Validation still needed

Attended validation on exact RZ09-0581, through the native FFI and HID
transport, which no laptop has run:

- Off from a lit keyboard with each logo mode, readback confirmation, a
  deliberate restore after a mismatch, and restoration of the saved baseline
  afterwards.
- Static from a lit and from a dark keyboard: the matrix collection selected,
  the layout byte read, the handshake, the first frame's colors on each
  layout in use, the keyboard kept dark until the frame when waking, the
  keepalive cadence over several minutes, and Off afterwards.
- Stop and a low-power boundary while the renderer owns the keyboard.
- Lock and unlock the console while the renderer owns the keyboard: record
  what the keyboard shows while the frames pause, and that they resume
  after the unlock.
- Each streamed effect at 30 and 60 Hz: the stream thread's lease beside the
  jobs', the per-frame descriptor check, Stop and a suspend while a frame is
  in flight, the real frame cadence and any
  visible pause while requests hold the gate, a refresh change mid-effect,
  and a competing controller started and stopped while an effect runs
  (the up-to-1 s inventory delay).
- Keyboard brightness steps up and down from lit and from Off, with the
  brightness keys' rate of repetition.
- Reactive, Ripple, Ambient Awareness, Audio Meter and a Sequence of one frame,
  several frames, looped and not: what the keyboard shows before any input
  arrives, and that the held effects stay lit without a keepalive.
- Key pulses, session frames and the mute overlay from the Session Agent: a
  pulse on Reactive and Ripple, an Ambient Awareness and an Audio Meter
  stream, the mute indicator on animated and Static renderers, a locked
  console, and a refused frame's recovery.
- Ownership and restore: Razer Synapse started and stopped beside a Static
  and an animated renderer with the override policy off and on, a detection
  warning, a locked console's keepalive and suppression, a restore pass after
  an external change with the policy on, and an unmute after a refused frame.
- Lifecycle lighting, beside the Driver-mode owner: a suspend from a lit
  keyboard (the Off's readback and its time within the window, ahead of the
  Normal-mode release), from an Off keyboard, with Synapse running, and with
  the Fan Stop guardian holding the hardware; the resume and a display-on
  restore of a Static and an animated renderer; a request made while
  suspending; and the startup restore after a Service restart. Sleep and
  resume validation needs a present user's fresh approval.

Record the keyboard device mode (Normal or Driver) of each run. Managed
writes these commands in Driver mode; a Service without
`service-keyboard-driver-mode-v1` is expected to write them in Normal mode,
which no physical run has observed for the setters. When the keyboard feature
is composed, run the checks in both modes.

## Windows Dynamic Lighting advisory

`service-dynamic-lighting-v1` keeps what the Session Agent reports with
`reportWindowsDynamicLightingAdvisory` and publishes it as
`windowsDynamicLightingAdvisory` (Unknown 0, Off 1, May control 2), as managed's
`ServiceControlRuntime.WindowsDynamicLighting.cs` does. It is off by default,
its marker is the feature's name, and both package readers refuse both. The
Agent half is
[Native Agent Windows Dynamic Lighting observation](windows-native-agent-dynamic-lighting.md).
Without the feature the member is absent, which decodes as Unknown.

The feature needs `service-lighting-policy-v1`, which serves the request,
`service-live-readings-v1`, whose `firmware.modelNumber` the report must match,
and `service-profile-triggers-v1`, which knows the console user and its
activation.

- A report is recorded (Stored, "The Windows Dynamic Lighting observation was
  recorded. No lighting change was applied.") when its caller is the console
  session's signed-in user and it names the verified, listed laptop. Otherwise
  it is Blocked with managed's reason and nothing changes. A recorded report
  publishes a status only when the advisory changes, and leaves the status
  message alone.
- The observation is held in memory, bound to the reporting user, session and
  model. Every view publishes it while all three hold. An unverified laptop, a
  console user Windows does not name, or another session makes it Unknown, and
  it returns when they do. Another user's activation drops it for good; the same
  user's keeps it.
- Nothing else reads it. No lighting request, frame, renderer, suppression,
  ownership or restore depends on it, and the lighting ownership policy stays
  the only thing that restores lighting.
  Two tests compare the same lighting under each advisory: the requests
  (`readiness_tests/lighting_advisory.rs`), and the origin tick's keepalive,
  suppression, yield, restore and correction with the animated stream
  (`readiness_tests/lighting_restore.rs`).

Managed's replies, publications and advisories over reports, user switches,
lost sessions and a lost laptop are recorded by
`ServiceControlRuntimeTests.NativeDynamicLightingVectors` in
`dynamic-lighting-service-vectors.json` and replayed there.

Differences from managed:

- Native admits only RZ09-0581, which has no listed LampArray, so no report is
  recorded on a laptop native serves today. The replay names a listed laptop in
  the rig's firmware versions.
- Managed compares the user its Service last activated and asks whether the
  reporting connection still controls the session. Native reads the console
  session's signed-in user when a report arrives and at each publication while
  an observation of the verified laptop is held.
- A caller outside the control session is closed without a reply, as for every
  native mutation. Managed's `ServiceRequestAccessPolicy` refuses it before the
  runtime with a failure response, "Session automation reports require the
  active local interactive Windows session." Managed answers Blocked only when
  the session is lost after that check.

Nothing here is physically validated.

## Follow-ups

- The Agent side of lighting suppression is built behind
  `agent-lighting-policy-v1` and refused by both package readers; see
  [Native Agent lighting policy](windows-native-agent-lighting-policy.md).
- The Agent side of the playback mute, ambient and audio meter inputs is built
  behind `agent-lighting-input-v1` and refused by both package readers; see
  [Native Agent lighting input](windows-native-agent-lighting-input.md).
- The Agent side of key-triggered lighting (the key pulses of Reactive and
  Ripple) is built behind `agent-lighting-reactive-v1` and refused by both
  package readers; see
  [Native Agent key-triggered lighting](windows-native-agent-lighting-reactive.md).
- The Agent side of the microphone mute indicator is built behind
  `agent-microphone-mute-v1` and refused by both package readers; see
  [Native Agent microphone mute indicator](windows-native-agent-microphone-mute.md).
- Lighting in power-source transitions and profile reconciliation, and the
  periodic lighting read.
- The native fixture-manifest corpus for lighting must land before lighting
  joins a packaged tuple or makes the Tray path reachable.
- The uniform, ambient, pulse and mute slices that can admit a request must:
  - add a delegation check to the input ladders when a delegating setter lands
    (they read `delegated` from the published view, which no setter can set
    yet);
  - take "controls unavailable" from fresh per-request admission, not from
    the published `writesBlocked`, `deviceVerified` or
    `activePowerSource == 3`, which L4a's refusal-only uniform ladder reads;
  - read the delegation from the saved preferences, not from the published
    mode, which views without the owner's projection mask;
  - not reuse `LightingView::uniform` for the ambient, pulse or mute
    ladders;
  - record the verified `uniform/color` row again once a model with uniform
    frames is admitted.
