# Native exact-model contracts

`openblade-domain::model` holds one contract row for each of the 25 admitted
laptops: what each model's reviewed commands are, which values they take and
what the replies mean. The native Service still writes hardware on exact
RZ09-0581 (`1532:02E0`) only. Two modules read the rows, and no Service code calls
either yet: the search for the [control collection](#finding-the-control-collection)
and the [RZ09-0528 capabilities](#rz09-0528-capabilities-and-profile-rules). Later
stages add one consumer at a time.

## Layout

| File in `rust/crates/openblade-domain/src/model/` | Area |
| --- | --- |
| `../model.rs` | The 25 rows, their identity and support basis, and `find`. |
| `wire.rs` | Transaction range, the profile byte of each getter, and which setters must echo. |
| `thermal.rs` | Presets and selector bytes, Custom levels, and the 0D/82 decode. |
| `fans.rs` | Fan range per preset, the live 0D/83 bound, and manual fans per power source. |
| `power.rs` | Charge limit, temporary full charge and local dimming. |
| `lighting.rs` | Keyboard transport, effects, frame geometry, logo storage and extra zones. |
| `features.rs` | HyperBoost, processor and graphics tuning, THX and the laptop controls. |
| `rz09_0528.rs` | What managed publishes for RZ09-0528, built from its row. Needs `profile-set`. |
| `served.rs` | The models and areas the native Service has writers for. |

- `find` needs the exact model number and the exact USB product ID. There is no
  default row and no nearest match.
- One name selects a model's entry in every file, so a row cannot mix models.
- `ObservedOnly` and `NotEstablished` are their own variants. Neither is a
  smaller form of a write.
- The default Fn layer and the Fan Stop contracts stay in
  `default_fn_layer::catalog` and `fan_stop::contract`. A row looks them up.

## A row never enables a write

`served::NATIVE_SERVED` is a separate list, with RZ09-0581 as its only entry. A
test pins its complete content. An entry is necessary for a native write and
never sufficient: the Cargo feature that compiles a writer, both package readers
and the writer's own per-write admission still apply. The existing RZ09-0581
writers keep their own admission and do not read the list. A stage that serves
another model adds that model and area in the same change as its reviewed writer.

## Which model a laptop is

`RazerBladeModelCatalog` holds 40 profiles since main 863952f3, and neither
the model number nor the Windows product name names one of them any more.
RZ09-0238 is sold as two USB products (`0233` and `0240`), "Blade" is the
Windows name of five profiles and "Blade Stealth" of one. The Rust tables are
therefore keyed by the USB product:

- `default_fn_layer::find` takes the longest catalog number a product number
  contains, as managed `RazerBladeModelCatalog.Find` does, and yields nothing
  for a number two profiles share. `find_by_usb_product_id` names either one.
- `discovery::resolve` accepts a product name when exactly one of the profiles
  that carry it has its USB product present. It decides from the HID scan of
  the same admission. An incomplete scan or two present products refuse the
  host, where managed looks only at the products it found.
- The [evidence inventory](windows-backend-replay.md) (schema 4) keys its rows
  by USB product and lists the shared names in `sharedRegistryProductNames`.

## Finding the control collection

RZ09-0581 and RZ09-0528 name one reviewed usage pair (page 1, usage 2). The
other 38 rows are `ControlCollection::FunctionalProbe`: managed
`ExperimentalBladeFactory` asks each collection of the exact device a read-only
question and takes the only one that answers. The native port is
`discovery/hid_lease/performance/functional.rs` in the Windows host, compiled
with `firmware-performance-compile-check`. The installed read source calls it,
as [Finding it in the Service](#finding-it-in-the-service) describes. No Service
status, capability or writer uses the result yet, so these models still report
several collections as ambiguous. Finding a collection serves nothing:
`NATIVE_SERVED` does not change.

`discover` runs in this order:

1. The registry host resolves to one exact product, and that product's row asks
   for a functional probe. Any other host is refused before a HID scan.
2. One complete scan lists the interfaces whose PnP ID names the exact USB
   product, in the order Windows lists them. Their usage excludes none.
3. All of them are opened, read/write or with zero access when that is denied.
   One that cannot be opened is skipped. One whose own attributes name another
   product, or whose feature report is not 91 bytes, is closed unasked.
4. Each is asked in turn: `0D/82` for channel 1, then for channel 2, with the
   row's profile byte. Each exchange has the managed 30 ms settle and 3 s limit.
   Both replies must be valid, carry four bytes and name their channel. They must
   also repeat the profile byte, except on RZ09-0483, RZ09-0482 and RZ09-0484.
   The mode and fan bytes are not judged, so a mode this release does not know
   still identifies the collection.
5. A candidate that does not answer is closed before the next one is asked. A
   second answer refuses the discovery after every candidate was asked. When no
   candidate is chosen, one more check of the admission, the host and the
   candidates comes first, so a change is not reported as silence.
6. The chosen collection passes one more check of the admission, the host, the
   candidates and its descriptor. It stays open on the Reader that asked it.

Only those two getters can leave. The probe's port refuses every other report,
and the codec, `openblade_protocol::thermal_selector`, builds no setter.

### Transaction IDs of a silent candidate

Closing a handle does not empty the device's reply mailbox, so the native pool
never issues an ID again while its reply could still arrive. A separate pool for
probes would hide such an ID from the session that is opened later. Probes
therefore draw from the same pool, under these rules:

- Every candidate has its own pair of IDs from the model's own range
  (`last_transaction`). A late reply bears an ID that no other request carries,
  so neither the next candidate nor the opened session accepts it.
- A candidate that does not answer the first getter is not sent the second. It
  costs one ID. The unsent one is free again once the candidate is closed.
- A completed rejection (`05`) is an answer to its ID, which then returns to the
  round as after any other read.
- Probes draw only while less than half of the range is quarantined and two IDs
  are free. An ID that a session was answered, or still holds, returns to the
  round and does not count.

A discovery therefore costs one ID for each candidate that does not answer. A
model that counts to `1F` has 15 such IDs in one process, and the four that
count to `FE` have 127. A discovery needs one in hand for each candidate it
asks: beside one silent collection that is asked first, 14 discoveries succeed
on a `1F` model. After that every discovery is refused as `Exhausted` until the
Service restarts. Probes never take the other half of the range from the session.

Each silent candidate also takes the whole 3 s. With `n` of them, the smallest
caller limit that can finish is `n` x 3 s + 160 ms, plus the time of `2n + 7`
host and HID scans and of the transfers. The 160 ms are one settle and the
130 ms that native requires before it sends a getter. The 3 s limit of the other
firmware jobs is too short for one silent candidate.

A discovery that runs out of its caller's time says why. `TimedOut` means that
the limit was shorter than 3 s for every candidate plus 160 ms, so another try
with it cannot help. `Overrun` means that the limit was long enough and this
host's own scans used it up, so another try can help.

### Finding it in the Service

The installed reader (`native_read_worker`) opens the reviewed RZ09-0581
collection first, exactly as before. Only when that open is refused does its job
turn to `functional/kept.rs`, which reads the host's name and stops there for a
model with a reviewed usage pair. On the other 38 models the job finds the
control collection, closes it again and returns no reading. The mutation workers
never look for a collection.

- **One discovery.** The process keeps which collection answered, not its
  handle. While a fresh complete scan shows the same candidates, a job opens and
  asks only that one, and the verdicts on the others stay. Another candidate set
  runs a new discovery. So does a kept path that opens a collection with other
  metadata, in the job after the one that saw it. That one is not asked.
- **Its IDs.** The kept collection's getters are a session's. They come from the
  model's own range, and the limit on probes does not refuse them.
- **A failed attempt** may have cost IDs, so the same candidates are asked again
  only after a pause of 15 s, which doubles with each failure in a row up to
  5 minutes. A kept collection that stays silent waits the same way, and the
  others are not asked in its place.
- **Time.** Asking the kept collection is an ordinary job with the 3 s limit. A
  discovery gets 3 s for each candidate, 160 ms, and 375 ms for each of its
  `2n + 7` scans. Its caller still leaves after 3 s and releases the read lane.
  The discovery runs on without it on the firmware thread, and other reads are
  refused until it ends, as beside any running job.
- **Stop and suspend.** Everything that stops the reader (Stop, the low-power
  preparation, a mutation) ends a discovery at its next 5 ms poll or after the
  scan it is in, like an ordinary job. Nothing more is sent. In a build without
  the low-power preparation nothing waits for the reader at a suspend: the
  discovery sees the lost admission when the current exchange ends, at most 3 s
  later, and sends nothing more.
- **Custody.** Every candidate is closed before the process-wide `OCCUPIED`
  guard is released. When a retirement cannot be confirmed the guard stays held.
  `discover` must run to completion: a dropped discovery, or a dropped `Found`,
  leaves its handles open for the life of the process, and nothing reports it.

The pool keeps one ID for each class and command until that command is answered
again. On a `1F` model, a session that uses many different commands can
therefore run out of IDs sooner when probes were silent.

### Deviations from managed

- Managed opens every HID interface on the machine and filters by the opened
  attributes. Native opens only the interfaces whose PnP ID names the exact
  product, and refuses when the scan is incomplete, as for its other selections.
- Before and after every reply, native checks the admission, the host, the
  complete candidate set and the asked descriptor again. Any change refuses the
  discovery. Managed checks one descriptor once before its probe, skips that
  candidate when it changed, and treats a vanished one as not answering.
- One of those checks stands between a getter and its reply. Its time is added to
  the 3 s limit of the exchange, within the caller's limit, so the candidate has
  as long to answer as in managed.
- Transaction IDs come from the process pool. Managed starts again at 1 for each
  session and cannot run out.
- Native waits without a limit until a closed candidate's operation and removal
  callback are drained. When it cannot confirm that, discovery fails, and its
  caller must keep the process-wide firmware guard.
- Managed reports a held command gate as `Exhausted/SharedGateAdmission`. Native
  takes its process-wide guard before discovery starts, so a busy guard opens
  nothing.
- The optional metadata getters that managed sends once after its choice are not
  sent: `00/86` on RZ09-0530 and RZ09-0484, `0D/8F` on RZ09-0510 and RZ09-0509,
  and `0F/82` on RZ09-0529. They publish capabilities, not the choice. The second
  discovery that managed runs after a failed one belongs to that step too.

Scripted sources test every case, and `functional_tests/managed_replay.rs`
replays the managed discovery
[command traces](windows-backend-replay.md#model-command-traces) for all 38
models. No device was opened for this work, and it
claims no physical validation on any model.

## Source of the values

`WindowsNativeModelContractVectorTests` builds each managed port over an
in-memory session, asks it and records the answers in
`tools/openblade-windows-host/tests/data/native-model-contracts.json`, one fact
per line. It opens no device. To record a managed change:

```powershell
$env:OPENBLADE_REGENERATE_NATIVE_MODEL_CONTRACTS = "1"
dotnet test tests/OpenBlade.Protocol.Tests --filter "FullyQualifiedName~WindowsNativeModelContractVectorTests"
```

Without the variable the test compares and fails on any difference. Refused
requests are recorded too, as `Refused`, and `InEffect` marks one that needs no
write. The Rust test `model_contracts` rebuilds the complete record from the
tables, so a new recorded fact fails until the tables hold it. It also compares
the RZ09-0581 row with the constants the native Service already uses. The Fan
Stop facts need the `fan-stop` feature and are compared only with it.

The tables leave out five recorded facts that only RZ09-0581 and RZ09-0528
have: the playback-mute indicator, special-key access, lamp-array access,
lighting refresh rates and the observed preset per power source. The test pins
their values. `rz09_0528.rs` holds those of RZ09-0528.

## Differences that matter to a writer

- **Acknowledgement is per command.** On RZ09-0483, RZ09-0530 and RZ09-0484 the
  thermal setters accept a status-only reply, but 07/12 (charge limit) needs its
  exact echo. RZ09-0482 needs the echo everywhere except 07/0F.
- **"No charge limit" has three encodings.** RZ09-0581 and RZ09-0528 write and
  read `0x50` only. RZ09-0483, RZ09-0482, RZ09-0530 and RZ09-0484 write `0x50`
  and read any byte without bit 7 as no limit. The other models clear bit 7 and
  keep the stored limit.
- **Temporary full charge** starts and cancels over an enabled charge limit only,
  and starts on external power only.
- **A charge limit** is not written while temporary full charge is active. When
  07/8F cannot be read, RZ09-0581 and RZ09-0528 refuse the limit. RZ09-0530,
  RZ09-0484 and RZ09-0529 still take it, unless the charge was active when last
  seen. The other models have no temporary full charge and do not ask.
- **Selector 6** means Balanced on battery and Battery Balanced on external power
  on RZ09-0483 and RZ09-0482. A fan write on battery repeats it there
  (`Thermal::fan_selector`).
- **Unclassified external power** (`PowerSource::UnclassifiedExternal`) means that
  Windows reports external power and the adapter's completed reply names no known
  class. Every model takes its ordinary presets, Custom levels, maximum fans and
  fans there. The two battery presets, selectors 3 and 6, are refused. It must
  not be mapped to `PluggedIn`, which admits them.
- **Lighting variants choose the command.** `Lighting::setter` takes an
  `EffectRequest`, which carries the breathing colors and the wave direction.
  RZ09-0483, RZ09-0482, RZ09-0530 and RZ09-0484 set random breathing and the
  rightward wave with 0F/02, and the host renders one-color and two-color
  breathing and the leftward wave. RZ09-0328 sets random breathing with 0F/02 and
  one-color breathing with 03/0A, and refuses two colors. No other setting changes
  the command: the recorder asks for every direction, duration, region, color
  source and loop setting of each effect at three brightness levels and requires
  one answer.
- **RZ09-0528** reads the High CPU with Medium GPU pair and does not write it.
- **HyperBoost SKU check** refuses a listed character only. A SKU that is missing
  or too short passes, as in Synapse.

## RZ09-0528 capabilities and profile rules

`Capabilities::rz09_0528()` gives profile validation what managed admits for
exact RZ09-0528, as `Capabilities::rz09_0581()` does for RZ09-0581.
`model::rz09_0528::capability_record()` is managed's complete
`DeviceCapabilities` record for it, as the v94 status codec writes it. Both start
from the contract row, and the record takes the members they share from
`Capabilities::rz09_0528()`.

They describe the model and enable nothing. The Service still builds its
validator and its published record for RZ09-0581, and `served::NATIVE_SERVED` is
unchanged.

RZ09-0528 differs from RZ09-0581 in these ways:

- Fixed fans and curves end at 5000 RPM. A saved Maximum still carries 5400,
  managed's marker for Maximum on every model. Validation accepts the marker and
  the stored bytes keep it. A plain Fixed 5400 is refused when it is selected. One
  that was already saved survives an unrelated edit.
- Custom refuses High CPU with Medium GPU.
- An imported animation must target the RZ09-0528 key layout.
- Host frames run at 30 Hz only, and there is no playback mute indicator.
- The CPU power limit is observed, the CPU voltage offset is writable, and Windows
  Dynamic Lighting is observed.
- The THX stack is `rznb11`, and there is no microphone mute control.
- Fan Stop has source evidence and no trial evidence.
- The record lists the preset the firmware selects by itself on a power source
  (`observedPowerSourceBehaviors`): Battery Saver on battery, and Balanced with the
  inadequate-power warning on USB-C. RZ09-0581 lists none.

### Before a stage publishes the record

The record holds what the managed factories say about the model. A stage must
first remove the features it has no writer for, such as the CPU voltage offset.
Two members then depend on the running Service, and the native status already
applies both rules to the RZ09-0581 record:

- `supportsFanStop` is false in the record. When the model has Fan Stop evidence,
  as RZ09-0528 does, managed publishes it as true while the Fan Stop backend is
  available (`ServiceControlRuntime.ProjectFanStopStatus`).
- `gpuOverclock` is the model's policy and serves every GPU of the model. When the
  installed GPU's driver refuses clock offsets, managed publishes it as observed.

### The recorded vector

`tools/openblade-windows-host/tests/data/profile-capabilities-rz09-0528.json`
records the capabilities and the record from the production factories and
`WindowsVerifiedBladeDeviceProvider.ReadCapabilitiesAsync`.
It holds the profile members, the record, this model's own cases, and each case of
`profile-set-vectors-v29.json` that RZ09-0528 answers differently. To record a
managed change, set `OPENBLADE_REGENERATE_NATIVE_PROFILE_VECTORS` to that
directory and run the `NativeRz090528ProfileVectors` test. This is recorded
behavior. It claims no physical result for the native backend.

## The shared 07/0F byte

07/8F reads one Power Mode Control byte and 07/0F replaces all of it, for CPU
boost (`01`), maximum fans (`02`), temporary full charge (`04`) and local dimming
(`08`). `openblade_protocol::battery::power_flags` is its one decoder, and a byte
it rejects is an unread state. The rows take a byte it decoded.

`ModelContract::plan_maximum_fans`, `Power::plan_temporary_full_charge` and
`Power::plan_charge_limit` answer with `InEffect`, the byte to write, or
`Refused`. Both 07/0F plans share one rule: any other set bit refuses the write,
whatever it means. No table returns a raw 07/0F or 07/12 byte without them.

`openblade-domain` cannot depend on `openblade-protocol`. A test that sees both
compares them on all 256 bytes.

The managed Service and its port differ on one case: with the full-charge bit set
and no enabled limit, the port would cancel and the Service sends nothing. The
rows follow the Service. The native RZ09-0581 Service does not use this table and
still cancels there.

The managed port of RZ09-0581 and RZ09-0528 leaves four battery refusals to the
Service: a request already in effect, a limit during temporary full charge or
without a 07/8F reading, and temporary full charge on battery or without a limit.
The tables refuse them for every model, and the recorded rows of these two leave
those cases out.

## Maximum fans, manual fans and presets

On RZ09-0483, RZ09-0482, RZ09-0484, RZ09-0508, RZ09-0510 and RZ09-0509 the
maximum-fans bit overrides fan targets and stays set after Custom ends, so three
writers depend on each other:

- **Maximum fans** turn on over Automatic fans only. The plan takes the confirmed
  0D/82 reading, so a writer cannot leave the fan state out.
- **Manual targets** are refused in every preset while the bit is set or the byte
  is unread. `ModelContract::admits_manual_fans` takes the byte. A return to
  Automatic does not ask.
- **A change to another preset** clears a set bit first and is refused as a whole
  when any other bit is set with it. `Request::BeforePreset` plans that write.

RZ09-0483 and RZ09-0482 have one fan range for every preset and can keep manual
targets through a change. The other four need Automatic fans.

The plan decides the bit only. Three things stay with its writer:

- On every other model a preset change writes no 07/0F byte, so its writer does
  not call the plan, which answers `Refused` there.
- `InEffect` for the preset that is already set does not admit manual fans that
  the preset has no range for. Managed refuses that request.
- The plan does not see the fan targets. Before RZ09-0483 or RZ09-0482 keeps
  manual fans, its writer checks the stored 0D/81 targets against the range, as
  managed does.

## Not in the tables yet

Each slice below adds the fact and its recorded cases together with its writer.

| Fact | Slice |
| --- | --- |
| Local dimming Clear on RZ09-0510 and RZ09-0509: the 0D/8F mini-LED panel reading that admits it (bit `02`, and no bit above `04`), the byte it writes and its status-only reply. | Local dimming Clear (H1) |
| Setter profile byte. Every 0D setter sends profile `01`, also on the three models whose getters send `00`: RZ09-0483, RZ09-0482 and RZ09-0484. | Session parameters (F2) |
| Extra lighting writes. RZ09-0510, RZ09-0509 and RZ09-0529 need a random breathing write before a repeated Off and before new colors for the same breathing mode. RZ09-0509 also needs it before a new Static color. | Keyboard MCU lighting (E2), and RZ09-0529 zones (E4) |
| Preset changes under manual fans. Every source-reviewed model except RZ09-0483 and RZ09-0482 refuses them, and refuses to enter Custom, until the fans are Automatic. `Thermal::selector` does not ask. | Presets and Custom (B) |
| Custom from a battery preset on external power. RZ09-0530 and RZ09-0529 refuse it from Battery Saver. RZ09-0530, RZ09-0529, RZ09-0508, RZ09-0509, RZ09-0427, RZ09-0421 and RZ09-0423 refuse it from Battery Balanced. RZ09-0483, RZ09-0482 and RZ09-0510 take it from there. | Presets and Custom (B) |
| Fan writes and Custom changes while HyperBoost runs. Every model refuses the fan writes, and every source-reviewed model the Custom changes. On external power RZ09-0581 and RZ09-0528 leave HyperBoost for the requested Custom levels or preset. The fan rules take a preset, so a writer must refuse HyperBoost first. | Presets and Custom (B), fans (C) |
| Power sources that admit HyperBoost. On a source-reviewed model, unclassified external power admits neither entry nor exit. RZ09-0581 and RZ09-0528 can still leave HyperBoost there. | HyperBoost (G) |
| HyperBoost entry over other settings on RZ09-0483, RZ09-0482 and RZ09-0510. It takes manual fans and returns them to Automatic. It clears a set maximum-fans bit first and is refused when any other bit is set with it. | HyperBoost (G) |
