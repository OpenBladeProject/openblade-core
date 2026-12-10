# Native Agent lighting policy

The managed Session Agent turns keyboard lighting off while the user is idle
or the session display is off (`ServiceLightingIdlePolicyLoop`). The native
Agent candidate runs the same role when it is built with
`agent-lighting-policy-v1`. The feature is off by default. Its build records
the marker `session-lighting-policy-v1`, and both package readers
(`native_package::capabilities` and `NativeArtifact.Inspect`)
refuse an image that carries the feature or the marker by name until a
packaging stage admits it. No stage selects it yet.

The same feature carries the lighting stream channel (`StreamChannel`), the
client side of the per-request-class pipes the reactive, ambient and
audio-meter lighting loops will use. Nothing sends through it yet; the
suppression role sends one request per connection, as managed does.

Managed paths are under `src/OpenBlade.SessionAgent/` and
`src/OpenBlade.Tray.Core/`; native paths are under
`tools/openblade-windows-host/src/session_native/`.

## Managed inventory

### The loop

`ServiceLightingIdlePolicyLoop` watches the Service status. For each status it
reads the active supply's `LightingPowerPolicy` (an idle timeout in minutes,
or none, and whether to turn lighting off with the display) and evaluates it.

- Reasons: `UserIdle` and `DisplayOff` (`LightingSuppressionReason`, wire
  values 1 and 0). A request is `setLightingSuppression` with a reason and a
  flag, sent on its own connection through `ServiceClient`.
- Polling: `PollInterval` 1 s and `UnavailableIdleRetryInterval` 5 s
  (`ServiceLightingIdlePolicyLoop.cs:56-57`).
- Idle time: `WindowsUserIdleTimeSource` reads `GetLastInputInfo` against the
  32-bit tick count. The boundary counts: idle is `elapsed >= minutes`
  (`:220`). A policy with no timeout never reads the clock.
- Next evaluation (`NextEvaluationDelay`, `:301-323`): none without a timeout,
  5 s when the idle time is unknown, 1 s while suppressed (the activity
  response), otherwise the time to the boundary and never under 1 s.
- Edges: a request is sent only when the wanted value differs from the last
  accepted one for that reason. A reply of Stored or Applied is accepted; any
  other status, and any exception, retries after 5 s. An exception ends that
  evaluation, so the display reason waits for the retry.
- A status for a retained power source (observation reason 3) applies no
  profile's policy; the policy is Disabled. A Disabled policy still sends one
  "not suppressed" for the idle reason after each connection, which clears a
  suppression a previous Agent left in the Service.
- The display state comes from `WindowsSessionDisplayStateSource`: a
  `GUID_SESSION_DISPLAY_STATUS` power-setting notification mapped with
  0 off, 1 on, 2 dimmed (on), and anything else ignored.
- A status that arrives while the loop was not connected, and a reconnect,
  reset the sent edges and wake the loop. A changed policy wakes it without
  resetting them (`WatchStatusAsync`, `:107-139`).

## Native mapping

| Managed | Native |
| --- | --- |
| `ServiceLightingIdlePolicyLoop` | `lighting/suppression.rs`: `poll`, a supervised feature |
| Policy members, `shouldSuppress`, `NextEvaluationDelay` | `suppression/policy.rs` (pure) |
| Status watch and the active supply's policy | `suppression/status.rs` over `service_status/lighting_idle.rs` |
| The loop's sent edges and policy-change channel | `suppression/feed.rs` |
| `WindowsUserIdleTimeSource`, `WindowsSessionDisplayStateSource` | `suppression/windows.rs` |
| `ServiceClient.SetLightingSuppressionAsync` | `suppression/wire.rs` over `ReportChannel::exchange_on` |
| Per-class stream connection | `service_client/stream.rs` (`StreamChannel`) |
| Request failures and notices | `Event::LightingSuppression` in the Agent diagnostics |

The role uses the typed `setLightingSuppression` request the native Service
already serves (slice L4b). No IPC operation or field is new.

### The stream channel

`StreamChannel` is one pipe per request class, opened on first use through the
installed-service authority and kept between requests:

- One request is in flight; the pipe is held for the whole exchange.
- The Service generation is acquired once and checked before each write and
  after each reply. A generation that changed is refused, and the pipe dropped.
- The check is a full proof (`verify_live_process`: origin, package, SCM
  registration, process metadata) only when a generation is acquired, on a
  new pipe, on the first exchange after any failure, and when `PROOF_INTERVAL`
  (1 s) has passed since the last full proof. Between full proofs each exchange
  makes cheap checks before the write and after the reply: the generation's
  original process has not exited (a zero-timeout wait on the held handle), its
  sticky outcome is unset, the Agent's origin lifetime is live, and the pipe
  peer is still `(pid, 0)`. A cheap check never classifies a failure. Any
  doubt runs the full proof, which alone says Retired or Denied, so a refusal
  is the one a full proof makes. A 60 Hz role thus makes about one full proof a
  second, not hundreds of SCM queries and package re-verifications. Managed
  makes no per-frame identity proof. The interval applies on both sides of an
  exchange: a reply that arrives after it is proved in full, and a refusal
  there is final, so the answered request is not resent. The cheap checks see
  a Service process that exited (the status watcher ends the roles too) and
  a lost origin, which every `verify_origin` latches and the roles check on
  each send. What remains between full proofs is the SCM registration
  reconfigured, or its image path changed, while the same process keeps
  serving, for at most one interval.
- The channel drops its held pipe when admission fails, and when admission
  returns a generation for another Service process, as after a restart: the
  exchange then opens a new pipe and proves it in full, instead of refusing
  the old pipe against the new process.
- A retryable transport failure before the request is answered (`ErrorKind`
  that managed treats as an `IOException`: a broken or closed pipe, a timeout,
  a missing pipe) retries once, at once, on a new pipe. A capacity refusal
  (`CapacityUnavailable`) retries once after `INITIAL_RECONNECT_DELAY`, 250 ms,
  as managed waits. A second failure or refusal is final.
- These are final at once, as managed's retry covers only the exchange
  (`ServiceClient.cs` 396-428): a failed connect (managed connects outside its
  `try`), a Service or pipe peer that fails verification after the reply was
  read (a resend would repeat an answered request), a refused identity, an
  invalid frame, an unsupported transport, a refusal that is not a capacity
  refusal, and a success without a result. The last two are `InvalidData`, as
  managed's `InvalidDataException`.
- The pipe is dropped after any error, a refusal and cancellation, so a new
  request never reads a stale reply, as managed's catch-all resets the
  connection.

## Deviations

- The display notification source did not exist in the native Agent. A small
  powrprof adapter (`suppression/windows.rs`) registers for
  `GUID_SESSION_DISPLAY_STATUS` through the loader shared with the session
  power relay and follows its lifetime rules: a callback context allocated per
  registration and never freed, an empty slot after a successful
  unregistration, and a library that stays loaded once a registration succeeds.
  A failed registration is reported and retried every 5 s, as the role must
  not lose the idle reason because the display notification is missing.
- Managed's policy-change channel holds a single pending change, and each
  evaluation reads the newest policy. A changed policy wakes the native loop
  at once and keeps what was sent, so a policy change that does not change a
  wanted value sends nothing. Only a reconnect discards the sent edges, as in
  managed, which does not reset on a policy change either.
- An acceptance that arrives after a reconnect is dropped: the feed numbers
  each connection, and a reply from the connection that is gone cannot mark an
  edge sent for the new one.
- A repeated failure is one diagnostic notice until a request succeeds or the
  failure changes; managed traces each one.
- Each connect and each reply is bounded (the shared report budgets) and the
  Agent's installed origin is verified before each evaluation; a failure ends
  the role.
- The wire status check is shared with the power relay as
  `reporter_pipe::Response::mutation_status`, which decodes a success with a
  status of at most 3, or a refusal with a message, and refuses anything else.
- A Service refusal (`success` false) of a suppression request is an error, as
  managed's `ValidateResponse` throws for it: the evaluation ends and retries
  after 5 s. A typed Blocked or Failed status is not, and the display reason
  is still sent.
- The suppression role sends over `ReportChannel`, one request per connection,
  as managed's mutation exchange does; `StreamChannel` is delivered for the
  loops that hold a connection.
- Managed's loop is driven in tests against Windows sources and a live watch
  client, so no recorder produces vectors. The tests cite managed's lines and
  `ServiceLightingIdlePolicyLoopTests` cases, and the request payload equals
  the shape in managed's codec.

## Left for later

- A shared powrprof registration helper for this role and the session power
  relay; the two registrations stay separate for now.
- A `cfg` alias in `build.rs` for the Agent features that compile the shared
  transport.
- `classify_display` moves beside the display adapter if another role reads
  the display state.

## Not validated

Nothing here has registered a real display notification, read a real idle
time, or reached a real Service. End-to-end validation needs a native Service
and an attended session with a display-off and an idle period.
