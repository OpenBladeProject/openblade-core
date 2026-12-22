# Native exact-model contracts

`openblade-domain::model` holds one contract row for each of the 25 admitted
laptops: what each model's reviewed commands are, which values they take and
what the replies mean. The native Service still writes hardware on exact
RZ09-0581 (`1532:02E0`) only. The one consumer of the rows is the search for the
[control collection](#finding-the-control-collection), which nothing calls yet.
Later stages add one consumer at a time.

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

## Finding the control collection

RZ09-0581 and RZ09-0528 name one reviewed usage pair (page 1, usage 2). The
other 23 rows are `ControlCollection::FunctionalProbe`: managed
`ExperimentalBladeFactory` asks each collection of the exact device a read-only
question and takes the only one that answers. The native port is
`discovery/hid_lease/performance/functional.rs` in the Windows host, compiled
with `firmware-performance-compile-check`. No worker, Service status, capability
or writer calls it yet, so these models still report several collections as
ambiguous. Finding a collection serves nothing: `NATIVE_SERVED` does not change.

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
130 ms that native requires before it sends a getter. A shorter limit ends as
`TimedOut` after it spent those IDs, and trying again with it cannot help. The
3 s limit of the existing firmware jobs is too short for one silent candidate.

### Rules for the Service that uses it

Nothing calls `discover` yet. The stage that does follows these rules:

- The Service keeps the collection it found. Discovery for each job would spend
  the IDs of the silent candidates each time.
- When it must open the collection again, and a fresh complete scan shows the
  same candidate set, it asks the remembered collection only. It keeps the
  earlier verdicts of the others, which costs no ID. Only a changed set runs a
  full discovery.
- It gives discovery a limit that allows for every candidate that may stay silent.
- It runs `discover` to completion on the owned firmware thread, under the
  process-wide `OCCUPIED` guard, and never inside a `select!` or a timeout that
  can drop it. A dropped discovery, or a dropped `Found`, leaves its handles open
  for the life of the process, and nothing reports it. It calls `Found::retire`
  before it releases the guard, and keeps the guard when that fails.
- The pool keeps one ID for each class and command until that command is answered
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
- One of those checks stands between a getter and its reply. When the 3 s limit
  ends after Windows accepted the getter and before the reply was requested, the
  candidate was not heard. The discovery then refuses as `TimedOut`, and no reply
  is requested late. A requested reply that does not come is still silence.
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

Scripted sources test every case. No device was opened for this work, and it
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

Without the variable the test compares and fails on any difference. The Rust
test `model_contracts` rebuilds the complete record from the tables, so a new
recorded fact fails until the tables hold it. It also compares the RZ09-0581 row
with the constants the native Service already uses.

The tables leave out five recorded facts that only RZ09-0581 and RZ09-0528
have: the playback-mute indicator, special-key access, lamp-array access,
lighting refresh rates and the observed preset per power source. The test pins
their values.

## Differences that matter to a writer

- **Acknowledgement is per command.** On RZ09-0483, RZ09-0530 and RZ09-0484 the
  thermal setters accept a status-only reply, but 07/12 (charge limit) needs its
  exact echo. RZ09-0482 needs the echo everywhere except 07/0F.
- **"No charge limit" has three encodings.** RZ09-0581 and RZ09-0528 write and
  read `0x50` only. RZ09-0483, RZ09-0482, RZ09-0530 and RZ09-0484 write `0x50`
  and read any byte without bit 7 as no limit. The other models clear bit 7 and
  keep the stored limit.
- **Temporary full charge** is refused while any other bit of the shared 07/0F
  byte is set. RZ09-0530, RZ09-0484 and RZ09-0529 start it on external power
  only.
- **Selector 6** means Balanced on battery and Battery Balanced on external power
  on RZ09-0483 and RZ09-0482.
- **RZ09-0528** reads the High CPU with Medium GPU pair and does not write it.
- **HyperBoost SKU check** refuses a listed character only. A SKU that is missing
  or too short passes, as in Synapse.
