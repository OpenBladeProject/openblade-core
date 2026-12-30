# Native cooling pad

The Razer Laptop Cooling Pad (RC21-0230, USB `1532:0F43`) is an accessory with
its own HID interface. The managed Service controls it in
`CoolingPadControlRuntime`. The native Service candidate has the same backend
when it is built with `service-cooling-pad-v1`: the five pad operations, the
control loop, the automatic curves, the saved state and
`status.coolingPad`.

The feature is off by default. Its build records the marker
`service-cooling-pad-v1`, and both package readers
(`native_package::capabilities` and `NativeArtifact.Inspect`) refuse an image
that carries the feature or the marker until a packaging stage admits it. No
stage selects it. Pad support stays source-backed experimental, as it is in the
managed Service: nothing here was checked on a pad, and the status says
`experimental: true`.

The managed reference is main at `455b4823` (PR #1090), which applies the saved
pad settings at every start and per power or application profile.

## Modules

| Part | Where |
| --- | --- |
| Settings, validation, curves, filtering and the control decisions | `rust/crates/openblade-domain/src/cooling_pad.rs` and `cooling_pad/` (feature `cooling-pad`). `cooling_pad::Settings` is managed `CoolingPadSettings`, and saved profiles use the same type. |
| Report codec | `rust/crates/openblade-protocol/src/cooling_pad.rs` (feature `cooling-pad`) |
| Names of the processes that may also write to the pad | `openblade-platform-windows`, `controller_presence::cooling_pad` (feature `cooling-pad-controllers`) |
| Exchange, device, state files, runtime, worker thread, Windows transport | `tools/openblade-windows-host/src/cooling_pad.rs` and `cooling_pad/` |
| Requests and the status member | `src/service_status/cooling_pad.rs` |
| Service composition: admission, loop, requests, Stop and suspend | `src/windows/scm/installed/cooling_pad.rs` and `cooling_pad_host.rs` |

`CoolingPadNativeVectorsTests` records the managed codec, curves, filter,
settings checks and state files into
`tools/openblade-windows-host/tests/data/cooling-pad-vectors.json`. The domain,
protocol and host tests replay that one file.

## Ownership

One thread (`cooling_pad::worker`) owns the pad's handle, runtime and state
files. It runs one operation at a time from a bounded queue, which is managed's
serial gate. The laptop's control HID stays with its own owner: the pad thread
never opens it, and the laptop's locks are never held for the pad.

Discovery reads the paths of the present HID interfaces and opens only those
that carry `VID_1532&PID_0F43`. A pad is admitted only with the exact product,
version `0200`, interface 0, usage `000C/0001` and 91-byte feature report.
Two such collections are ambiguous, and an interface that cannot be read makes
the result unknown. Neither is a disconnect.

Every write asks again, on the pad's thread and directly before it is
submitted, whether:

- the Service still holds its verified origin and is not stopping;
- Windows is awake;
- the console user is the user who controls the pad;
- Windows power is of the kind the published status reports, and has not
  changed since the operation was admitted;
- no other controller of the pad runs, and OpenBlade holds the machine-wide pad
  lease (`CoolingPadControllerLease`).

One reading of the console user answers for 25 ms, so the checks of one tick and
the write they admit share it. Every other answer is read at that moment.

A write that may have reached the pad without confirmation pauses all pad
writes until an explicit read succeeds. It is never sent again. A panic in an
operation counts as such a write: control ends, nothing more is sent, the
status asks for a read, and the thread serves the next request.

## Requests

`setCoolingPadSettings`, `readCoolingPadStatus`, `releaseCoolingPadControl`,
`setCoolingPadDemandLease` and `removeCoolingPadDemandLease` are served to the
active interactive console session only. Any other caller gets managed's
refusal. A build without the feature refuses the operations as before.

A request has the 6 s of a laptop control request. If the pad's thread has not
begun it by then, it never runs and the reply says that pad control is busy. If
it has begun, it goes on, since stopping it could leave the pad uncertain: the
reply says that it may still take effect and asks for a read. A read without an
answer fails, and the published status is not handed out as its result. At most
half of the Service's connections wait for the pad at once, so a pad that does
not answer leaves the others to the laptop.

A demand lease belongs to its client process. The Service keeps a handle to
that process, so a lease ends when the process does, and a later process with
the same ID does not inherit it.

## The loop

The loop runs every 50 ms while Windows is awake, as
`ServiceCoolingPadLoop` does. It

1. ends control once for each suspend it has not seen, also one that a resume
   already followed;
2. looks for a new console user. Another user gets the pad only after control
   ended and the restoration of the pad's own configuration was handed to its
   thread, which runs it before anything of that user. While the thread's queue
   has no room for it, no request of that user runs and the next tick asks
   again;
3. runs managed `MaintainAsync`, then `FollowProfileAsync` with the profile of
   the user's status. The loop waits for them for at most 2 s, so a pad that
   does not answer holds up neither the published status nor the next suspend;
4. publishes the pad's status when the published one differs from it, whoever
   published that one. Another publication can carry a state that began and
   ended between two ticks, and this replaces it.

The user's status carries what the pad follows: the pad settings each power
source's effective profile names, the "If settings change outside OpenBlade"
choice, whose upgrade notice must have been seen, and the lighting ownership
choice. They are read from the user's store with the thermal policy, and never
leave the Service.

The status that carries them also decides the power source, as managed
`PowerSourcePolicy.ProfileSource` does. A charger Windows cannot name, or a
source the Service only retained, takes the plugged-in settings while Windows
confirms external power, the laptop is verified, writes are not blocked and the
session has control. Otherwise the pad follows no profile. A status that only
waits for a fresh laptop read, which native reports as `writesBlocked`, does not
count as blocked here: managed does not block it, and the pad never sees another. This chooses saved
pad settings only. The laptop's performance, fan and HyperBoost requests still
select no profile on an unnamed charger.

An entry that managed `CoolingPadSettings.IsProfileEntry` refuses counts as no
entry, in a power profile and in an application's settings alike. That is one
that is not well formed, is out of range, manages nothing or lets applications
ask for cooling. For an application the power profile's entry applies instead,
and without either the pad uses the settings of its own page. The laptop's
requests are served, and the diagnostic history, where the build has one,
records the first such entry.

The status leaves these entries out, and with them an application that sets
nothing else. The app would otherwise refuse the whole status and show nothing
of the laptop. It therefore shows the profile without pad settings. Every save
of a profile or preference is still refused, with managed's message that the
configuration is preserved and thermal settings are read-only, so no save writes
the profiles back without the entry. OpenBlade does not repair the files. The
entry goes away when `profiles.json`, `battery-preferences.json` and
`battery-configuration.commit.json` are replaced together by an earlier valid set
while the Service is stopped; the third binds the other two by hash, so an
edited `profiles.json` alone is refused as well.

Temperatures come from the laptop's CPU and GPU workers, only for the sources
the curve uses. The pad's thread waits for a reading for at most 2 s, and asks a
busy worker again no sooner than after 1 s, which is how often the laptop's own
fan curve asks. Without a reading the pad keeps its last confirmed speed.

The keyboard mirror shows the frames OpenBlade wrote to the keyboard whole. It
sends nothing to the keyboard and ends with the keyboard's renderer.

## Suspend and Stop

Both end control first, so no later step of the loop can write, and then restore
the configuration the pad had before OpenBlade changed it. The restoration runs
on the pad's thread beside the laptop's own cleanup, with managed's 2 s budget
and within the time the suspend or Stop has left. It is admitted for that exact
suspend, or for a Stop that still owns its cleanup, and needs the console user
and the power kind as every write does.

The 2 s also pay for the operation in progress, which is not canceled: the
restoration runs after it on the same thread. The handback before another
user's activation is waited for as long, and then still runs when the thread
gets to it: Windows is awake, and nothing else would restore the pad.

At Stop the restoration has a place of its own beside the queue. Operations that
still wait there are answered as stopped and do not run. Stop waits for the
thread last, after the laptop's cleanup, its reader and the status observer, and
no longer than the restoration's budget. A thread still held in one native call
fails no Stop, because it can write nothing after that call: control has ended,
the restoration asks its admission directly before every set, and that admission
refuses once Stop has revoked the origin. Its end closes the pad's handle, or the
end of the process does.

If the restoration is refused, fails or runs out of time, the ownership record
stays. How much was written decides what comes next:

- A budget that ends before the restoration starts leaves the pad as it was, and
  nothing is written.
- A budget that ends between a set and its get ends the exchange there, as in
  the managed Service. The session is not used again, the pad's state is
  uncertain, and writes pause.
- A budget that ends between two sets of the restoration is uncertain too, since
  only a part of the configuration is back. A restoration of the fan alone has
  two sets.

After an uncertain restoration the next start sends the pad nothing until the
user reads it. The status says "Read the cooling pad before restoring retained
settings."

## HyperBoost

With `service-hyperboost-v1` in the same build, owned HyperBoost may start with
the pad connected and ends once when the pad leaves
([thermal mutations](windows-native-thermal-mutation.md)). It observes the pad
itself and sends it nothing.

The exit after the pad left is the Service's own, as at a display-off
(`CleanupScope::PadLeft`). It runs in a locked session too. It writes Balanced,
and the tick then applies the saved settings. While the session is locked the
laptop stays in Balanced until the unlock. A suspend or Stop that arrives between
its two setters waits for it.

## Deviations from the managed Service

| Managed | Native |
| --- | --- |
| Schedules with the wall clock and measures with a monotonic one | One monotonic clock, so a clock change moves no retry |
| State files accept member names in any case and numbers written as strings | Only the form managed writes. Another form is refused and stays on disk |
| A refused state directory or file ends a profile switch as a failure | It is an I/O fault, so the switch is tried again. Neither writes to the pad |
| Every canceled or timed-out write is uncertain | A write canceled before its set, on a healthy session, is not: the pad never had it |
| Without an exact collection the pad is absent, unless an input-only sibling was seen | Any path with the pad's IDs and no exact collection makes the observation fail. Only such paths are opened |
| The Service holds the machine-wide pad lease from its first open until it ends | The lease is held while a session, or a request Windows has not finished, exists. Another OpenBlade process may take the pad between sessions, never during one |
| Activates the pad's user on a request | Activates the console user from the loop, and on a pad request. The profile and the outside-change choice apply once the user's store has been read for the status, which the startup reconciliation or the first request does |
| Hands the pad back after the laptop's cleanup | Hands it back beside that cleanup |
| Stop cancels the operation in progress | Stop closes the admission of its next write and runs the restoration after it. Operations that still wait are answered as stopped |
| Disposal starts the pad's drain, waits for nothing and traces a failure | Stop waits for the pad's thread for what is left of the restoration's budget. A thread that does not end fails nothing and is not traced: the Service keeps no log past its end |
| Refuses a whole profile document for one invalid pad entry | Only the entry is refused, and the status leaves it out. Every writer still validates the whole document |
| Cancels the restoration before another user's activation after 2 s, and does not try it again | Ends only the wait for it. One its queue refused is tried again at the next tick |
| Accepts a state directory whose rights entry applies only to its children | Refuses it: such an entry gives no right to the directory itself |
| Records pad queries in the firmware log | No firmware log. The pad's message names a failed command |
| A failed interface is skipped in some scans | An unreadable interface makes the scan unknown |
| An unbounded wait for the serial gate and the reply | A bounded wait, and a bounded number of requests that wait |
| Asks a busy temperature reader again as soon as it is free | Asks again after 1 s, so the laptop's fan curve keeps its place |
| A lease names a process ID and start time, checked by lookup | The Service holds the process handle |
| Ticks in low power and refuses each write | No tick in low power |

Without a laptop the native reader admits, the requests work and the saved
profile is not followed, because no user store is read there.
