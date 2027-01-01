# Native Agent sign-in lease

One Session Agent runs per sign-in, whether it is the managed one, a native one
or a native one of another version. The installed native Agent takes one lease
over every name the managed Agent owns as a singleton before it starts any
role, and keeps it until its process ends. `session_native/sign_in_lease.rs`
holds the lease, and `Endpoint::claim` in `pipe.rs` holds one pipe name.

## Names

`<sign-in>` is the first 16 bytes, in uppercase hex, of the SHA-256 of
`<user SID>|<session>`. `<image>` is the same of the uppercase full path of the
Agent's image.

| Name | Managed Agent | Native Agent |
| --- | --- | --- |
| Pipe `OpenBlade.Session.Display.v1.<sign-in>` | Singleton, taken first | In the lease |
| Pipe `OpenBlade.Session.Gpu.v2.<sign-in>` | Singleton, taken second | In the lease |
| Pipe `OpenBlade.Session.Audio.v2.<sign-in>` | Singleton, taken third | In the lease |
| Pipe `OpenBlade.Session.Display.v1.<sign-in>.Battery.v1` | Singleton, taken last | In the lease |
| Event `Local\OpenBlade.SessionAgent.Shutdown.<image>` | Created, or opened when it exists | In the lease, only if it is new |
| Mutexes `Local\OpenBlade.SnapTap.<backend>.<session>.<user>` and `Local\OpenBlade.SnapTapPair.<session>.<user>` | Taken by the SnapTap helper | Taken by the SnapTap roles |
| Mutex `Local\OpenBlade.KeyboardDriver.HookMutation` | Held while driver hooks change | Held while driver hooks change |
| Trace log mutexes, SnapTap and THX helper pipes and events | Named after a file or the parent process, so they exclude nobody | Not taken |

Before this lease a native Agent took the stop event and only the pipes of the
roles in its build. A build without a pipe role could run beside a managed
Agent.

The Tray takes none of these names. It opens the stop event to signal it, as
Setup does, and to see whether an Agent is running when it looks again.
Then it closes the event at once. Both read the same names as before.

`SessionAgentLeaseNativeVectorTests` records the pipe and event names from the
managed classes in `tests/data/session-lease-vectors.json`, and the Rust tests
replay them. Regenerate the file with
`OPENBLADE_REGENERATE_NATIVE_SESSION_LEASE_VECTORS` set to its directory.

## Start

1. The Agent proves its Origin (image, package, process and session).
2. It checks its token and binds its working directory.
3. It takes the lease: Display, GPU, audio and battery pipe, then the stop
   event.
4. It registers for Windows Application Restart and sets the process's COM
   security.
5. It starts the runtime and the roles.

Nothing before step 3 acts for the user. The image also runs as the THX and
SnapTap helpers, which branch off before step 1 and belong to an Agent that
holds the lease.

The order of step 3 is managed's. Two Agents of either kind that start together
therefore race for Display alone: one gets it, and the other holds nothing.

A role gets its endpoint from the lease and creates only the listeners that
serve it. The lease's own instance is disconnected, so no client can reach it.
The pipe of a role that the build does not have reads as busy, and its client
gives up after its own connect timeout.

## Refusal

The lease is whole or refused. A refusal releases what was taken, starts no
role, registers no restart and exits 0, as managed does. It leaves one line in
the Agent's log that names the held part and the Windows error:
`PipeAlreadyOwned(Gpu, 5)` or `StopEndpointAlreadyOwned(183)`.

- Display held: refused at once. An Agent is running, or has not finished
  ending.
- Another part held once this Agent has Display: tried again for up to 2
  seconds in all, then refused. No Agent is running in this case. What holds the
  name is an Agent whose handles are still being closed, or something else.
- An existing stop event is never adopted. It may be signaled already, and
  whoever created it can signal or reset it.
- Any other error, such as a name Windows cannot create, is a failure with exit
  code 1 and its own diagnostic. It is not a crash, so Windows does not restart
  the Agent.

Each pipe has the managed descriptor: owned by the user, with a protected DACL
that names only the user. Its lease instance is a first instance, so it fails
when any instance exists, whoever made it. Windows reports a stranger's name as
it reports an Agent's (error 5, or 231 when the name has no instance left), so
both are refused the same way. The Agent does not connect to the holder to find
out more, because that would take a listener from a running Agent.

A process of the same user can hold a name and keep every Agent from starting,
as it can for managed. It can stop the Agent directly too.

## Stop

1. Setup or the Tray signals the stop event, the Service or Origin is lost, or a
   role fails.
2. After a signal, the Agent unregisters its restart.
3. Every role is told to stop, and each one drains.
4. The runtime ends, and Origin and status custody are released.
5. The Agent writes its diagnostic, and fails fast after a fault or a panic.
6. The process ends, and Windows releases the stop event and the pipes.

A start that meets an Agent which is still ending is refused. Setup is not
affected, because it waits for the old process to end.

The Tray looks again 1 minute, then 5 and then 15 minutes after its own start of
the Agent (`SessionAgentRestart`), for either backend. Each look verifies the
installation afresh, which also tells it which Agent is the installed one. If
that Agent's stop event is gone, it does not run, and the Tray starts it once. So
an Agent that ended with a refusal, for example because the Service was still
changing, comes back without a new sign-in. Everything the Agent refuses, it
refuses again at each start.

- An Agent that runs, or is still ending, has its stop event, so the Tray leaves
  it alone. Two starts at the same moment are settled by the lease.
- The Tray stops looking when it exits. While **Shut down OpenBlade** waits for
  Windows' permission or for the Service to stop, a look that comes due waits
  too. If the shutdown is canceled or cannot be confirmed, the Tray keeps running
  and goes on looking; if it succeeds, the Tray exits. Setup, the deployment
  broker and the uninstaller end the Tray before they stop the Agent. An Agent
  stopped on purpose is therefore not started again.
- An elevated Tray does not look, because the Agent would inherit its elevation.
- After the third look, the next start is the next Tray start or sign-in. An
  Agent ended from Task Manager within those 21 minutes comes back.

The lease is never released earlier. After a panic the roles are not drained,
and a hook or write thread can still be running while Windows Error Reporting
collects the crash.

## Cases

| Case | Result |
| --- | --- |
| Managed Agent running, native one starts | Refused at Display. |
| Native Agent running, managed one starts | Managed exits 0: every one of its four names is held. |
| Either one crashes | Windows closes its names with the process. A start before Display is free is refused at once. After that, a native Agent waits up to 2 seconds for the other names, and a managed one does not wait. |
| Upgrade, or a change between managed and native | The images have different stop events but the same pipes, so the new Agent starts only once the old process has ended. |
| Fast user switch, or a second session of the same user | Other names, so each sign-in has its own Agent, as in managed. |
| A native build from before this lease | It is seen if it has a pipe role. A build without one holds only its own stop event. No such build was released. |

Files under `%LOCALAPPDATA%\OpenBlade`, such as the preferences and the SnapTap
journals, belong to the user and not to one session, in managed too. The lease
does not cover them.

A helper process can outlive a crashed Agent for a moment. The SnapTap mutexes
and journals still guard its hooks, and the THX helper ends when its pipe to the
Agent closes. This is the same in managed.

## Differences from managed

- The lease is in every native Agent build and has no Cargo feature. It only
  refuses, and a build without it could run beside another Agent.
- Managed takes the stop event after it registers its restart, and opens an
  existing one. Native takes it as part of the lease and refuses an existing
  one.
- Managed treats every failure to create a pipe as another Agent. Native reports
  errors other than 5 and 231 as failures.
- Managed exits when a pipe after Display is held, without waiting.
- Managed releases each pipe as its server is disposed. Native keeps all four
  until the process ends.

## Pending attended checks

- Whether Windows Application Restart can start the new Agent before the crashed
  process has released Display. Windows Error Reporting keeps that process, and
  so the lease, while it collects the crash. The restarted Agent would then be
  refused, and none would run. If this happens, Display can share the 2 second
  wait. A duplicate start would then be refused 2 seconds later.
- A real sign-in, fast user switch and upgrade on an installed product.

## Managed gap

Managed releases the Display pipe before it waits for display automation
transitions that are still finishing: in `Program.RunAsync` the display server
is declared after the `DisplayAutomationCoordinator` and so is disposed first.
In that moment another Agent can start while the old one completes a display
write it had already begun. The other three names are free by then, and
`DisplayAutomationCoordinator.DisposeAsync` still has to return before the
process ends. Closing the gap takes a managed change: dispose the coordinator
before the pipe server. The managed Agent is unchanged here.
