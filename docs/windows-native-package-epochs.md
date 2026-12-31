# Windows native package and installation commitments

This layer authenticates a native package and publishes its installation epoch.
It does not prove which executable a process loaded, issue native ownership,
certify worker drain, activate the native backend, or replace the C# product.
It changes neither Contracts nor IPC. Windows is the only target in scope.

## Trust and artifact identity

LocalDev is the only domain a build can use today; [the Release
domain](#the-release-domain) is defined but holds no key. LocalDev is the existing
deployment signature domain,
OpenBlade-Local-Dev-Deployment-Manifest-v1 followed by NUL. The product producer
acquires the existing fixed protected broker enrollment and accepted transaction.
It accepts no caller public key as installed trust. Missing enrollment, unknown
keys, disabled policy, invalid signatures and other channels deny. Stable signer
provisioning and a separately reviewed product policy remain owner dependencies.
No signing credentials, certificate-store changes or enrollment are created here.
Current machine enrollment was not inspected or provisioned in this offline stage.
The arbitrary-key algorithm fixture constructor is absent from default builds.

The package is the same write-excluding held Burn stream used for full signed
size/digest verification, role ownership reconciliation, bounded cabinet
extraction and native inventory decoding. Both role executables are extracted
from those bytes. A fixed .obid PE section emitted by build.rs contains a build
nonce plus role, target, exact source revision, sorted features, compiler version
and profile, plus v2 capabilities. The section holds at most 4096 bytes; build.rs
and both readers share that bound, and the sorted feature list is most of it.
The publisher records its full file digest and rejects a conflicting
mapping for an artifact ID across retained epochs, including abandoned complete
preparations. Rebuilding with a reused nonce and different bytes is denied.

A bound build supplies OPENBLADE_NATIVE_BUILD_NONCE (fresh lowercase 32-byte hex),
OPENBLADE_NATIVE_SOURCE (exact 40-character revision) and OPENBLADE_NATIVE_VERSION
([the version it states](windows-native-role-build.md#the-version-the-images-state)).
The marker is retained in each executable and does not hold that version. Ordinary
builds need none of the variables and emit an explicitly unbound marker that the
package producer rejects. Build metadata is identification,
not trust; only the authenticated package and protected publisher establish its
accepted mapping. The publishing caller is responsible for honest exact-source
build inputs, like the existing release process.

The app-local recipe contains exactly the Service and Session Agent
executables; [three-role packages](#three-role-packages) describes the version
that adds the Fan Stop guardian. Both must be native x64 PE images without CLR or delay-import
contracts. C# and Rust inspect the compiled section and canonical import names.
The fresh app directory has exactly those two files. Both link the C runtime
statically, so their only external imports are reviewed inbox Windows system DLLs,
an external platform boundary; this recipe grants no dynamic-load origin or optional
Razer/NVIDIA/THX module authority. It installs no CIG policy. Additional app-local
assets or optional module consumers require the next integrated loader/origin
recipe and their existing admission, rather than inheriting another backend.

### The Release domain

C# and Rust know a second domain for signed releases, Release. Its list of
built-in public keys is empty in both languages, so every Release package is
refused. `ReleaseNativePackageTrust` is the C# code that will open them once a key is
listed. No Service, Setup or tool uses it yet.

| | LocalDev | Release |
|---|---|---|
| Manifest channel, first field of `package.bin` and `verification.bin` | LocalDev | Release |
| Text hashed before the manifest | OpenBlade-Local-Dev-Deployment-Manifest-v1, NUL | OpenBlade-Release-Deployment-Manifest-v1, NUL |
| Installation ID | The one of the enrolled computer | One fixed product ID |
| Version | 65535.x.y.z | X.Y.Z, or X.Y.Z-nightly.N with N from 1 |
| Trusted key | The one in the protected verification record | One from the built-in list |

The signature algorithm, the manifest fields and the limits are the same. A
release always uses manifest schema 1. The version words in `roles.bin` are X, Y,
Z and N, with 0 in place of N for a stable release. X is at most 65533, because
65534 and 65535 mark LocalDev builds.

A Release `verification.bin` has no free field. A reader accepts it only when it
is byte for byte the record of a key in its own list, so a file on the computer
can never add a key.

The domains never mix. The channel and the hashed text separate the signatures,
also when both domains know the same key. LocalDev refuses the product
installation ID and Release takes no other, so the existing installation check
between epochs keeps their histories apart. A LocalDev computer with the product
installation ID cannot be enrolled. C# refuses a record of the other domain with a
message that names both. Rust reads either domain, so it does the same when the
manifest is of another domain than its record.

The key list can hold a spare next to the signing key. Keys may only be added:
the records of a removed key could never be read again. A key that must sign nothing
more, for example because it leaked, is marked for records only in the C# list. It
still opens the kept history and the installed package, and no package that is new to
the computer. The Rust list has no mark, because Rust opens only packages that Setup
already admitted. The mark changes no stored record. A malformed or repeated key
makes the whole list untrusted and leaves LocalDev alone. Tests use throwaway keys
that product builds cannot reach: the C# test factory is compiled only with
OPENBLADE_NATIVE_PACKAGE_TESTS, and the Rust production reader passes only its
constant list. `native-release-trust-v1.json` holds the inputs, verdicts and reasons
that both languages replay. `NativeReleaseTrustVectorGenerator` in
OpenBlade.Deployment.Tests makes the whole file with new throwaway keys, whose private
halves are never stored; its comment says how to run it.

Which keys count depends on where C# finds the package:

| Package | Release keys that count |
|---|---|
| New to the computer, native or managed | Every key that is not for records only |
| The cached managed version that the Service enrolls when it starts | The same |
| The managed version that already ran, which a native one follows | Every key |
| Kept with a `verification.bin` or a run history | The one key that the record names |

Without such a record the key is the one whose signature the package carries, looked up
in the list. The `verification.bin` of that key is then kept with the package. LocalDev
takes the one enrolled key in every case.

The installer registers the version words: X.Y.Z for a stable release and X.Y.Z.N for a
nightly one. A package whose installer registers another version than its manifest signs
is refused.

Managed history is read by its shape in either domain, and one history never holds
both. The trust domain that opens it then authenticates the packages behind it, so a
LocalDev build still refuses the history of a release. For LocalDev the record of a
managed version must also equal that of the native version that followed it. For
releases the two may name different keys, because each must be in the built-in list: a
native version can follow a managed one that the spare signed.

### The order of packages

The `sequence` in the manifest is the only order. For a release it is the time of
signing in UTC seconds, one order for Stable and Nightly. The step that signs a release
must refuse a value that is not above the newest published one, and one well above the
current time, because a computer that ran it refuses every later release. A LocalDev
build takes the larger of the last value plus one and the current time in .NET ticks.
Version words are not compared.

A native package never starts below the highest `sequence` that ran in the store,
because the journals there can be newer than it can read. An equal `sequence` is a
repair and must have the same signed manifest. Setup checks this before it changes
anything, and the preparation of the epoch checks it again before it reserves one.
Setup of a managed version is not part of this order.

What ran comes from the store itself. An epoch may have run when it has a submission,
a Committed record or an entry in `attempts` besides its lock, or when it was selected
and has no `attempts` folder. For each one Setup follows the digests from the selection
and `origin.bin` to `package.bin` and `release.json` and checks the signature in its
own trust domain. An epoch that was prepared and never started does not count.

When any of this is missing, changed, unreadable or of the other domain, Setup refuses
every native package, also a newer one, and changes nothing.

## Records and publication

Canonical version 1 records are bounded ASCII lines with exact headers, field
counts and a final LF. NativeArtifactRecord binds identity/provenance/imports to
size and SHA-256. NativePackage binds LocalDev installation, original installer,
manifest/signature/key, original role resource, both artifacts and closure recipe.
It carries each artifact record as base64 of at most 10924 characters, and the
whole package stays within the 16384-byte record bound with both identities at
4096 bytes. NativeEpoch binds phase, random epoch, predecessor selection digest, increasing
ordinal, installation, package commitment, fresh request, both artifact IDs,
readiness and live-owner nonce. Cross-language known-answer data is checked in at
tools/openblade-windows-host/tests/data/native-package-v1.json. Its public test
scalar is deliberately known and is never enrolled.

The fixed protected namespace is ProgramData\OpenBlade.NativeEpochs, which only
the installer provisions. Each
preparation reserves and keeps a fresh generation name, then creates its own app
directory. Rollback always receives a new epoch/path, even for identical package
bytes. Package evidence is immutable and separate from mutable current.bin.

Each generation retains release.json, release.sig, package.exe (the original
signed package), roles.bin (the extracted inventory), package.bin, origin.bin,
immutable phase records and both images. A process-independent reader re-verifies
the enrollment signature domain, original full package, inventory/build/role
records and retained image digests. The Rust reader trusts protected projection
custody by the authorized privileged installer; it does not re-expand Burn. This
matches the stated utility TCB: malicious Administrator/SYSTEM code or trust-state
replacement is outside the claim. The persisted signed original is independently
verifiable after Setup exits; an HMAC or live digest assertion is insufficient.

An exclusive writer file serializes publishers, without claiming native ownership.
Small records use flush, held-object atomic rename and readback. Package mapping
records are atomic too, so a torn preparation cannot poison the artifact ledger.
Large files are prepared before any phase/selection authority. Retained handles
exclude writes/deletion and retain non-reparse NTFS namespaces. Readers recheck
security, closure names, current selection and the append-only publication frontier.
Evidence loss is sticky. Native ownership retains the package before constructing
its worker; failed drain quarantines both package guards and the existing owner
fence. The guard is not dropped at admission.

| Durable point | Meaning after owner loss or reboot |
| --- | --- |
| Reservation/preparation only | No new selection; incomplete temporary files grant nothing. |
| Provisional phase before frontier | No startup has been authorized by publication. |
| New frontier before current replacement | Old/current mismatch denies; explicit recovery required. |
| Provisional current | Only the live Setup transaction may use provisional readiness; disk reconstruction denies normal authority. |
| Committed phase before frontier/current | Still provisional or interrupted, so normal reader denies. |
| Matching committed phase/frontier/current | Package commitment can be reconstructed without Setup. Loaded-origin/ownership gates still deny until supplied. |
| Unresolved | Explicit recovery only; no automatic launch, replay or fallback. |
| Retired | Package selection revoked; this is not a native drain certificate. |

Explicit recovery compares the expected frontier and immutable origin. It may
finish publication of the exact already-issued unresolved bytes after its own
crash; it performs no native work. Selecting an older otherwise valid current
record conflicts with the append-only frontier and denies. Reader history is
bounded; history maintenance and privileged backup restoration must preserve the
protocol. Injected failure tests establish software decisions, not physical
power-loss durability or filesystem/kernel compatibility.

## Restart continuity

A generation's Service starts many times: at every boot and after every Stop.
Each start is a new process. A process that follows a clean end may write to
the laptop again; a process that follows anything else stays recovery-only,
which reads and answers and never opens an owner run.

The process decides once, as its read run begins (`Run::begin` in
`read_run.rs`, which `ReadLease::acquire` calls), while it holds the three
exclusive handles (`ManagedHandoff\exclusion.lock`, `owner\writer.lock` and
its generation's `attempts\custody.lock`) and before it records its own read
run. `continuity::clean_end` (`owner_continuity.rs`) returns the proof that
`Store::activate_first` needs, so nothing opens an owner run without the
decision. The end before a process is clean when all of these hold:

- The last owner run is over: there is none, it ended Retired, or it was only
  reserved. A lease that had activated retires by publishing Retiring and
  Retired, so a Retired run let go of the laptop itself. Active is published
  before the first write, so a run that was only reserved never started.
- A whole run, four records, still fits the bound on record files after old
  runs are sealed (Sealed runs below).
- The thermal journal has no `.pending` stage, authenticates whole, ends in
  a settled row and holds no fan change that is still owned. A roll that was
  cut off leaves the journal as it was, but the run that rolled is still open,
  and that decides
  ([unfinished rolls](windows-rust-thermal-history.md#publication-and-metadata-recovery)).

A launch without its drain record (`require_launch_budget`) is not an unclean
end. A process that opened no owner run sent no setter to the laptop's
control device, because Active is published first, and one whose run is
Retired had let go of the laptop, so the next process writes after either. An
undrained launch decides nothing. While its own run is open, `clean_end`
reports `Unclean::UndrainedLaunch` in place of `Unclean::UnretiredOwner`,
which refuses the same history. Losing the owner records of a run that wrote
a journal row does not make its process look like one that opened none: the
row names its owner, and a journal with a row of an unknown owner does not
authenticate. When all owner records and all journal rows of a run are lost,
nothing here notices it, although its launch may still have no drain. A
journal in doubt is reported before an open run, because it says more.

A read that fails counts as an unclean end. A file that another program has
open is read again for up to three seconds first (`sealed_files::START_TIME`),
because the process looks only once. A process that still cannot read it stays
recovery-only until the Service starts again, and the next start reads the
same history afresh. The
rule is the same for the first process of a generation and for every later
one. The decision writes
nothing, and only a clean end is followed by sealing. A recovery-only process
adds its own launch, drain and read-run records. It changes no file of the
journal: beside an unfinished roll it reads the old journal
(`journal_observed`), so Setup finds the same files before and after it. Every
status of such a process reports `writesBlocked` and adds to
`message` that the controls are off, why, and what to do (`Unclean::message`).
A process that cannot read an owner record gets no reader
(`MailboxSource::NoReader`). Its status reports `writesBlocked` too and says
that OpenBlade could not start reading the laptop. Opening the managed handoff
and the owner history changes nothing, so a holder of one of those files is
waited for in the same way (`Handoff::open`).

From then on the process keeps the record that ends the owner history open
(`owner_custody.rs`). It proves that record before every authorization, and a
proof that fails denies the process for as long as it lives. Other programs
can read the file meanwhile. None can write, rename or delete it, and a program
that locks its bytes does not stop the proof (`Unlocked`).

The Tray does not read these texts, which stay for logs. It reads
`ServiceStatusSnapshot.ControlsOffReason` (protocol 95) and shows its own
translated text for each value: what is off, why, and what to do
(`ControlsOffPresentation` in `OpenBlade.Tray.Core`). Every page that offers a
laptop control and the quick controls show it, and Check current state is
hidden while it shows, because it cannot help. A reason always comes with
`writesBlocked` and never decides whether a write is allowed.

| Value | Name | Native source |
| --- | --- | --- |
| 0 | `None` | Nothing lasting keeps the controls off. A managed Service that took over the laptop always sends this. |
| 1 | `SessionInterrupted` | `Unclean::UndrainedLaunch`, `Unclean::UnretiredOwner` |
| 2 | `SessionRecordUnreadable` | `Unclean::OwnerSeal`, `Unclean::ThermalStage`, `Unclean::ThermalHistory` |
| 3 | `SessionRecordFull` | `Unclean::OwnerBudget` |
| 4 | `ChangeUnconfirmed` | `Unclean::ThermalUnsettled`, or a journal row this process left unsettled (`Storage::row_left_open`) |
| 5 | `FansNotReturned` | `Unclean::FanOwned` |
| 6 | `LaptopReadUnavailable` | The process has no reader (`MailboxSource::NoReader`), or it gave its reader up after a read job ended in an error |
| 7 | `SavedSettingsUnreadable` | The saved settings could not be stored, could not be read after a recorded change, or another program changed them (`Storage::configuration_held`) |
| 8 | `InstallationUnverified` | The installed package no longer verified while the process held it (`INSTALLATION_LOST`) |
| 9 | `ChangeNotRecorded` | The journal record that goes with a change could not be stored, and nothing known was left behind (`Storage::journal_held`). The owner run's record, which the first change opens, may not have been stored (`ActivationFailure::Uncertain`) |
| 10 | `ChangesNotSupported` | The Service can read this laptop but has no writer for it (`Lasting::no_writer`): the 38 models of [Reading the other models](windows-native-model-contracts.md#reading-the-other-models) |
| 11 | `TakeoverRefused` | Never sent by the native Service. The managed Service sends it when native records do not let it take over the laptop ([A managed Service that may not take over](#a-managed-service-that-may-not-take-over)) |
| 12 | `TakeoverRecordsUnavailable` | Never sent by the native Service either. The managed Service sends it when Windows did not let it read those records, or their folders have other permissions than they need |

`Lasting::reason` (`owner_continuity.rs`) is the one mapping. When several
causes hold, it names 8 before 6, then what the last process left, then a row
this process left unsettled, then 7 before 9, and 10 last.

Value 10 is the one reason where nothing went wrong. The Tray keeps Check
current state for it, because the check still reads the laptop.
`ReadSource::derive_writes_blocked` sets `no_writer` when the last reading is of
a model without a served write area (`served::serves_any`). Such a status reports
`writesBlocked` as well (`Snapshot::with_reviewed_model`), because the Tray shows
no reason without that.

Only a cause that stays until the process ends gives a reason. These block
writes without one:

- A read that failed or is too old, low power, a locked or remote session and
  another controller. Each ends by itself or with the next read.
- Saved settings that could not be opened. The same refusal comes from a
  session change or a file that is open for a moment, and the next request
  opens them again.
- A Stop that is running. It ends the custody too, but not because the
  installation changed.
- Fan Stop that needs recovery (`Startup::fenced`). It lasts until the process
  ends too, but none of the values is true for it: the fans may already be back
  under automatic control, and a restart can clear it. `fanStopStatus` names it
  with the state `RecoveryRequired` and its own text, which the Tray shows on
  the fan page.

A change that stopped after its first journal row leaves that row unsettled: a
write whose result the laptop did not confirm, or a later row that could not be
stored. The Service never repeats it and refuses every later change. Check
current state does not end that either, so the Tray does not offer it. The
status gives value 4 once that change has ended, and so does the next start,
which finds the same row. When the intent row was left as a half-written stage,
the next start gives value 2 instead.

Value 9 means that nothing known was left behind. The first row of a change
could not be stored, or the record that opens the owner run for it, and no
command was sent. The Tray asks for a restart, and the controls come back when
the failure left no stage, no row and no open run. If it did leave one, the
next start names it with value 1, 2 or 4.

An interrupted fan change is an unsettled row too. The Service that sent it
reads the fans again and may close that row, usually within about 15 seconds
([Interrupted fan changes](windows-rust-native-fans.md#interrupted-fan-changes)).
Value 4 would then appear and go away again, so `Storage::row_left_open` leaves
out a fan row until a reading has looked at the fans and left the row open. Until
then the status has `writesBlocked` and `unconfirmedWrites` without a reason. A
later reading that closes the row also ends the reason. Value 4 comes at once
where no such reading can follow: another user's request replaced the saved
settings and the journal, the user signed in again, or the laptop's control
connection was opened again.

Value 7 belongs to the signed-in user's settings, and another caller does not
get it. The Service keeps one user's settings open, together with the journal.
When another user's request replaces them, the files are read afresh, as at the
next start. Value 7 ends with that, and so does value 9 for a record of a change
that was not stored: the refusal of writes ends too. Value 4 stays, because the
unsettled row is in the journal, which all users share. The Service process
usually ends as soon as its own files or its registration no longer verify, so
the Tray then shows that the Service is not running. Value 8 is what is left:
the Service still answers, but the handoff record it was admitted by can no
longer be read or no longer matches.

The texts, except the one for value 8, send the owner to Export diagnostics in
About. The Tray offers that command for as long as the Service answers, also
when all controls are off. `configuration.json` in the archive names the reason
as `status.controlsOffReason`.

Before cutover:

- A package has to serve the diagnostics export. The native Service has it as
  `service-diagnostics-export-v1`, and both package readers refuse that
  feature. Until one is admitted, the command reports that the export failed,
  and the texts for every value but 8 name a step that does not work.
  Admitting it needs its own review.

The journal is part of the rule because its rows belong to the run that
wrote them. Setup's exit classification
(`WindowsNativeThermalHistory.Classify`) hands back an unsettled row or an
owned fan change only for the last owner, and only while that owner's run is
not Retired. A run opened over another owner's unsettled row would put the
row out of its reach. A Stop over an unsettled row, an owned fan change or an
interrupted rollover therefore does not retire its run (How a process ends
below), and Setup hands that run back. A generation whose last run is Retired
must meet the same journal conditions (`Rows` with `requireSettled`). A later
generation does not always start clean: after Setup hands back a generation
whose owner had exited, the history still ends in that owner's open run, so
processes of every later native generation stay recovery-only too.

The Driver-mode record and the one-shot pending record are not part of the
rule. They name the run that wrote them, which need not be the open one. Each
pauses its own writer in every process, and the process that owns the writer
resolves them with its existing read-only step. Setup hands back what they still hold, after a clean Stop too
([standing state](windows-rust-thermal-history.md#native-to-managed-handback)).

### How a process ends

Retired means that a run is over and left no command in doubt. A Stop therefore
retires its run only when the rows after the journal's last roll end in a
settled row and own no fan change (`Store::retire_active`,
`owner_retirement.rs`). A temporary full charge that is still on is settled, so
the run retires over it and Setup hands nothing back for it. A roll closes
nothing else, so those rows decide for the whole journal, and authenticating
all of it does not fit the time a Stop has. When a roll failed in this process,
its Stop first finishes that roll in the same time
([unfinished rolls](windows-rust-thermal-history.md#publication-and-metadata-recovery)).
A journal stage, a roll that stays unfinished and a tail that cannot be read
count as doubt. Every other step of the Stop runs as usual, but the process
publishes neither Retired nor its read-run retirement nor its drain, and what
it leaves is what a crash leaves. Such a Stop is reported to Windows as a
failure, so Windows starts the Service again after five seconds, recovery-only.
Setup normally holds the custody by then. If the new process was faster, Setup
refuses with `ActiveOrUnknownCustody` and can be run again.

A process holds its generation's attempt custody until it ends. Setup acquires
that same custody before it retires the generation, so it knows that every
process of the generation has ended. It then takes each launch without a drain
as exited and writes `attempts\exited-<pid>-<created>.bin` for it, after every
refusal check has passed and directly before the retirement. A Service that
only observes has no firmware write to account for, so its launch gets no such
record and counts as `abandoned-metadata` in the retirement proof. A process
ID, a time or a service state is never a proof, and a reader without the
custody refuses such a launch.

| What a process left | A later start | Setup |
| --- | --- | --- |
| A drain. Its run ended Retired, was only reserved, or never existed. | May write | Retires the generation. |
| No drain. Its run ended Retired, was only reserved, or never existed: a start that failed or was cut, a reader that was ended, or a cut between retiring and draining. | May write | Records the exit and retires. |
| No drain and a run that is still Active or Retiring: a crash, a Stop that found doubt, or a Stop that did not finish. | Recovery-only | Records the exit, hands the open row, the owned fan change, the live temporary charge and the journal stage of that run, empty or not, to managed (`handback.json`), and retires. |
| Several launches without a drain, in any mix of the above | Recovery-only if the last run is still open | As above, with one exit for each. |
| Any of the above, and a stage beside the records: a cut inside one, or before its first byte | As without the stage | As without the stage. |
| A run that is Retired over an unsettled row or an owned fan change; a drain beside a run that is Active or Retiring; a record that is torn or missing under its own name. The Service leaves none of these. | Recovery-only, or no start | Refuses and changes nothing. |
| No drain, a run that is still Active or Retiring, and a roll of the journal that was cut off anywhere | Recovery-only. It reads the old journal and leaves the roll as it is. | Records the exit and retires. The old journal still holds every row, so nothing is handed back for the roll, and its files stay as they are. |
| Files of a roll that the journal does not explain: out of order, not what follows from the journal, beside a journal stage, over an open row or an owned fan change, or beside a run that is Retired | Recovery-only | Refuses and changes nothing. |

Whatever the row, a one-shot control that was never confirmed, the keyboard's
Driver mode and a HyperBoost that is still on are handed back with it, and a
record of the first two that cannot be read refuses.

Each row assumes a settled journal. A journal in doubt keeps every later start
recovery-only, and it is the reason the status gives, before an open run. Both
sides judge a process that did not drain alike: with its run Retired, only
reserved or never opened it had no firmware write open, so the next process may
write, and so may the next generation after Setup retired this one.

Setup publishes the handback, a proof snapshot, the exits and the retirement in
that order. A run that is interrupted after any of them goes on from there and
finds the earlier records identical. A refusal comes before the first of
them, so Setup then puts the installed version back as it was (see
[After a refusal](#after-a-refusal)).

### Records

An owner record chain is one history for the installation,
`owner\owner-<sequence>.bin`, with its older closed runs in sealed files. A
Reserved record follows Retired, or a run that was only reserved, in the same
installation. Another generation names another epoch. A later process of the
same generation keeps the epoch and the artifact and names another process and
another nonce. A process opens one run of a generation anywhere in the
history, and a nonce names one Active owner. `require_transition` and `Runs`
(`native_owner_record.rs`) and `NativeOwnerCustody.cs` apply the same rule,
and both read the 43 histories in
`tools/openblade-windows-host/tests/data/native-owner-chain-v1.json`: clean
restarts, gaps, forks, reused processes and nonces, foreign installations,
torn records and runs that follow an unretired one. Retirement, handback,
uninstall, rollback and managed custody all reach the history through
`NativeOwnerCustody.AcquireRetiredOwner`.

Owner, launch, drain and read-run records are published in one way
(`sealed_files::Folder::publish_record`): written to a stage in the same
directory, flushed, read back, renamed without replacing anything, confirmed
under the new name by the same handle, and flushed again. A name therefore
never holds part of a record. The stages are `owner-record.pending` and
`attempt.pending`; no reader takes either as evidence, whatever it holds, and
the next publication replaces it.

A publication that fails before its rename took effect left the history as it
was. When Active, Retiring or Retired fails later than that, the record may be
in place (`Unpublished::in_doubt`), and the process publishes no other owner
record. The same holds for Reserved, which opened nothing: the Stop has nothing
to do for it. After one of the others the Stop reads the history again. If that
ends in exactly the record in question, the Stop goes on from there: an Active
record of this process is retired, although the process never wrote after an
activation that failed. If it does not, the record could still appear, so the
run stays open and the process does not drain.

The first change opens the owner run: Reserved, Active, and then the open
handle on the Active record. The read thread does not wait in these steps for
another program that has a stage or the record open: each step tries both
stages once, and the request sleeps between the tries, for one second at most
(`ReadSource::activate`, `ACTIVATION_WAIT`). Every try needs the admission
afresh, so a Stop or a suspend ends the wait. One try waits a second for a
holder of an oplock, and has three seconds for both records. A step that certainly published
nothing is taken again, and one that is done is not (`Store::activate_bound`).
If the holder outlasts that, the change is refused, nothing was sent to the
laptop, and the next change goes on from the same step. The same holds, without
the wait, for a step that failed for another reason and certainly published
nothing, such as a full disk. A run that a process leaves Reserved was never
opened. Only a record in doubt ends this for the
process (`ActivationFailure::Uncertain`, value 9 above): no later try
publishes anything.

Any other publication waits for whoever holds its stage as a fold does
(`held_file`, Sealed runs below), one second for each holder. While its stage
is held, the record goes through the stage of the sealed files beside it
instead, `owner-runs.pending` or `launches.pending`, which no reader takes as
evidence either and which nothing else uses at that moment. While both are held
it tries them in turn. A record has three seconds for all of that
(`sealed_files::RECORD_TIME`). A record is never written in place: a cut there
would leave part of it under its own name, which both readers refuse for good.

The records of a Stop share one end instead (`Origin::records_end`): Retiring,
Retired, the read-run retirement and the drain, and the look at the journal
before them, which is tried again while another program has the journal or the
`thermal-history` directory open. They come after the
keyboard release and the fan handback and get what those left of the source
drain's 2.9 seconds, or of its 2 seconds without the keyboard, and 0.1 seconds
more (`drain_plan::STOP_RECORDS`). In a build with the cooling pad, the drain's
record also comes after the wait for the pad, which ends 2 seconds after the
drain began and so leaves that record a second unless the steps before it took
longer (`drain_plan::PAD_HANDBACK`). Without a holder they take a few
hundredths of a second. A stage that is held costs a second for each record
that meets the holder, so somebody who keeps the owner stage costs a Stop two
seconds. A Stop whose time ends first fails without its drain. If its run is
Retired, the next process may write all the same; otherwise it is an unclean
end, which Setup resolves. Users can hold neither stage where the folder is
private, as `owner` and the `attempts` folder of every new generation are.

The journal stage `thermal-mutation.journal.pending` is the exception. It says
that a row was being published, so it counts as doubt and is handed back. Its
content is never read, so one without bytes is handed back like any other.

The active journal, the keyboard Driver-mode record and the pending record of
the laptop controls are replaced through such a stage. That rename also waits
one second at most for a holder (`held_file::rename_over`). If the holder
outlasts it, the old file keeps its bytes, the write fails and the stage stays
behind as doubt. The write is not tried again.

The first process of a generation records its read run as
`read-acquired-<epoch>.bin` and `read-retired-<epoch>.bin` in
`ProgramData\OpenBlade\ManagedHandoff`. Each later process requires that first
record with its exact mapping and epoch, and records
`read-run-acquired-<epoch>-<pid>-<created>.bin` and its `read-run-retired-`
pair (`read_run.rs`). These files bind a process's read admission. No reader
takes write authority from them, and the managed handoff check looks for read
markers only in the legacy root.

### Bounds

| Bound | Value | At the bound |
| --- | --- | --- |
| Sealed owner runs of the installation, over all generations | 2048 files of 64 runs, so 131,072 writing runs | Nothing more is sealed and new runs stay in record files. |
| Owner record files | 4096, four for each writing run | The process that would open the next run stays recovery-only and publishes nothing. The history still loads and retires. |
| Sealed launches of one generation | 2048 files of 64 launches | Nothing more is sealed and new launches stay in record files. |
| Launch record files of one generation | 4096 launches | The process refuses to start before it records a launch. Admitted drains still publish. Setup replaces the generation only when every launch has its drain or exit record. |
| Read-run files | For each generation, the first pair and the pairs since its last clean start | None. |
| Thermal journal | 1 MiB active tail and sealed 1 MiB segments, with no bound on their number | Each start and each journal row reads and authenticates every sealed segment again. Restarts let the segments accumulate, and a request or the fan handback at Stop can then run out of its time. |

131,072 writing runs are 35 starts every day for ten years. While every end is
clean, the owner directory holds at most 65 runs as record files, and a
generation the records of at most 64 launches beside the running one.

The thermal journal is the one history here that still grows with use, by two
or more rows for each thermal change. A start authenticates every segment more
than once, so its cost grows with the changes ever made, not with the starts.
Bounding that needs a checkpoint of what the rows prove and is separate work.

### Sealed runs

Without sealing, each writing process would add four owner records, and each
launch a launch and a drain record, for ever. A start opens and checks every
one of them, so 1024 starts would exhaust the owner bound, and a start would
take more than a second longer on the way there.

A process that found a clean end therefore seals old closed runs before it
can open its own. Three forms were compared:

- **A larger bound** keeps the files and the start time growing. Ten years of
  heavy use are more than 70,000 owner records and as many attempt records.
- **Pruning, or a checkpoint that keeps only a digest**, loses who owned the
  laptop. Every thermal row names its owner's nonce, both readers require that
  owner in the history, and a later process must still be refused an identity
  that an earlier one used.
- **A sealed file that keeps every run's identity** loses nothing, because the
  records of a closed run follow from that identity, how it ended, their sequence
  and the record before them. This is the form used here. It is the thermal
  journal's own rule (seal a closed prefix behind a digest chain, delete the
  original only after the sealed file is confirmed) in one step fewer: the
  sealed files need no separate checkpoint, since the first record file binds
  the last sealed digest.

`owner\owner-runs-<number>.bin` holds up to 64 runs
(`OpenBlade.NativeOwnerRuns.v1`, `native_owner_record/sealed.rs`,
`NativeSealedOwnerRuns.cs`): its number, the first and last sequence, the digest
before the first and of the last record, the installation, the count, and then
one line for each run with its ending, process and nonce below a line naming the
generation. The ending is `Retired`, for a run of four records, or `Reserved`,
for a run that was only reserved and is one record. A reader derives the records
of each run and admits them exactly as it admits record files, so order,
installation, reused processes and reused nonces are judged alike on both sides
of a seal. The owner commitment, every record digest and every retirement proof
have the same bytes before and after.

`attempts\launches-<number>.bin` holds 64 drained launches
(`OpenBlade.NativeDrainedLaunches.v1`, `native_package/sealed_launches.rs`,
`NativeSealedLaunches.cs`): the epoch, its number, the count, a digest over
the launch and drain records, and the process of each launch in the ordinal
order of their record names. Everything else in those two records is the
generation's own identity, which the reader already holds.

Both formats are versioned, and no release has shipped native history, so
neither needs a migration.

The rules, for both languages:

- Sealed files are numbered from 1 without a gap. Each owner file continues
  the one before it, and the first record file continues the last.
- A record file that a sealed file covers must equal the derived record. It is
  what an interrupted deletion leaves, and any subset may be left.
- `owner-runs.pending` and `launches.pending` are never evidence and are
  ignored whatever they hold. A stage exists only while the record files it
  was built from do.
- The first record after a sealed file is a Reserved one, since a sealed file
  ends in a whole run.
- A sealed owner file is followed by at least one whole run in record files.
  The writer keeps the last run there, because a process continues that exact
  file.
- The endings a run line names are `Retired` and `Reserved`, and the only
  launch line is `Drained`. Any other word is refused.

`ReadLease::acquire` seals in this order, under the three exclusive handles:

1. Judge the end before this process. Anything but a clean end seals nothing,
   so nothing that is unresolved is ever folded.
2. Delete the record files an interrupted seal left. Then, while more than 256
   records (64 runs of four) are in record files, seal the first 64 runs:
   publish the file through `owner-runs.pending` as a record is published, and
   only then delete their records, in order, each after comparing it with the
   derived one. A start seals at most four files, which catches up after failed
   seals.
3. After each of those, whether it worked or failed, read the whole owner
   history again from the files and require the same last record. The process
   stays recovery-only (`Unclean::OwnerSeal`) when that fails. A file that
   another program has open is tried again for one second. A history that was
   read and refused, or that ends elsewhere, is not. A seal that only failed
   to finish does not refuse the process, unless no run fits.
4. Record this process's read run.
5. Seal launches the same way while 64 drained ones are in record files. This
   process's own launch is never one of them, and neither is a launch without
   a drain record: it keeps its record file for as long as its generation
   exists.
6. Delete the read-run pairs of this generation's earlier processes that
   retired. A pair is deleted only when both files are complete and exact, the
   acquired file first; an acquired file without its retired one is kept. A
   pair that is kept does not keep the later ones.

Steps 5 and 6 are upkeep: a failure there changes nothing for this process.
What failed in steps 2 to 6 is a warning only in the diagnostics export
(`OpenBlade.NativeHistory`), which no package serves yet.

Neither flush of step 2 may go. The first makes the sealed file complete
before it can be found, and the second makes its name last before a record is
deleted. No test without a power cut notices a missing one.

A rename or a delete waits for whoever holds an oplock on the file. Users can
hold one in `attempts` only where an earlier build made that folder listable,
but administrators' programs can hold one anywhere. Each therefore runs on a
thread of its own and is cancelled after one second (`held_file`), as Setup's
publication is. A cancelled rename or delete ends the fold it belongs to, and
the next clean start repeats it. A holder can also let go just in time, on
every file it holds. So a start spends at most three seconds on each kind of
record (`sealed_files::FOLD_TIME`): owner runs, launches and read runs. After
that it opens, renames and deletes nothing more of that kind, waits for no
holder, and the next clean start goes on from there. Each of the three can
overrun its time by one open, which waits half a second at most for a holder.
A deleted name goes at once, even while another program still has the file
open.

A call that does not end within five seconds of its cancellation is left on
its thread with the handle, and its outcome is unknown: the fold ends and
deletes nothing on the strength of it. That thread can still finish its one
change until the process ends. A late rename puts a complete sealed file
beside all the records it covers, and a late delete removes a record that was
already compared with a sealed file in place, or an old stage. Both readers
accept every one of these, and the thread cannot reach another file, because
it holds this one. An owner file that such a thread still holds cannot be read
again, so that process stays recovery-only. The next one is clean.

A crash or a failure in any step leaves a history that both readers accept
with the same meaning. A torn or complete stage is ignored and replaced by the
next clean start. After the rename the sealed file is the evidence, and
remaining record files must agree with it; the next clean start deletes them.
Setup only reads. It never seals, completes or cleans.

Reading the histories in an optimized build on the development laptop, with
each file opened and its protection checked:

| History | Record files alone | Sealed |
| --- | --- | --- |
| 1024 owner runs | 460 to 610 ms | 40 to 75 ms |
| 4095 launches of one generation | 1050 to 1470 ms | 55 to 145 ms |
| 18,250 owner runs, five starts a day for ten years | refused | 210 to 290 ms |
| 18,250 launches of one generation | refused | 190 to 320 ms |

A start that seals one owner file (one start in 64) took 0.1 to 0.6 s longer
on a busy machine, and one that caught up with four files took 2 to 4 s
longer. Publishing Retiring and Retired at Stop reads one record
and took 4 to 6 ms over 1000 and 18,250 runs alike, with one outlier of 45 ms.
Setup reads the same files. For 1000 runs and 1000 launches its two proofs
took 2.1 s over record files and 0.3 s over sealed ones, and 1.1 s for 18,250
of each, in a debug build.

The thermal journal costs 15 ms for each MiB (about 1600 changes) every time it
is authenticated.

### Exclusion

Records never decide which process is alive. The three handles are opened
with no sharing and stay held until the process ends, and the service control
manager runs one process of the Service.

- Two processes that start together: one opens `attempts\custody.lock` and
  the other fails there and exits. The same holds for the owner writer.
- A Stop that times out while its successor starts: the old process still
  holds the handles, so the successor cannot acquire. When the old process is
  then ended with its run still open, every later process is recovery-only.
- A process ended between retiring and draining leaves an undrained launch
  over a Retired run. The next process writes if the journal is settled.
- A reused process ID: a run names the process ID with its creation time,
  and the launch record is create-new. The same pair again fails to record
  its launch, and the owner history refuses a second run of that pair.
- A clock change: nothing orders records by time. A creation time that
  repeats with the same process ID is the case above.
- Suspend and hibernation keep the process and its handles. Fast startup
  hibernates session 0, so the same process resumes. A full shutdown is a
  Stop, and a Stop that does not finish in its window is an unclean end.

### Admitting a proven crash later

This stage admits no crash. The chain already carries what a later stage
needs: every run names its process and binds the exact record it follows,
and read runs are per process. That stage would relax these checks and
change no format:

- `Unclean::UndrainedLaunch`, for a launch that has Setup's exit record, and
  the launcher's refusal of the `exited-` name (`require_launch_budget`).
- `Unclean::UnretiredOwner`, and the predecessor that `require_transition` and
  `NativeOwnerCustody.cs` require, for that process's run.
- `Unclean::ThermalUnsettled` and `Unclean::FanOwned`, once a later process
  can classify the rows it inherits.

Such a run or launch can be sealed too: its line would start with another word
than the ones above, which today's readers refuse. Until then such a launch
keeps its record files, and a history that ends in such a run seals nothing.

### Differences from managed

- The managed Service has no owner history. It restarts freely and reconciles
  from readback. Native writes again only after a clean end.
- `NativeOwnerCustody.cs` now accepts a later run of the same generation and
  refuses a second run of one process in a generation. The pinned predecessor
  reader accepts neither, so an older Setup refuses a restarted history whole.
- The Rust loader's bound is 4096 records, as managed's always was. It was
  4095. The Rust grammar also reads the process ID as 32 bits, as managed
  does.
- Managed has nothing like sealed runs. `NativeOwnerCustody.cs` and
  `WindowsNativeAttemptHistory.cs` read them; the pinned predecessor readers
  refuse them, a record stage and a run after one that was only reserved, as
  they refuse a restarted history.
- A read-only composition keeps one read run for each generation; its second
  process is refused as before.

`owner_continuity_tests.rs` runs successive processes through the real
loader, activation, journal and retirement over real files, each start order
of two processes, every unclean ending and the bound. The tests in
`read_run.rs` begin read runs over real files with the decision: a first and
a later process, an undrained launch, a foreign mapping and a create-new
clash. `owner_seal_tests.rs` and `sealed_launches_tests.rs` end a seal at each
of its steps, hold its files open elsewhere, run 200 starts and check the
bounds. `owner_retirement_tests.rs` stops over every state of the journal,
holds the stage of an owner record and cuts each step of each record.
`rust.yml` runs them in the `ownership::durable`, `sealed_launches` and
`mailbox_read::read_run` lanes. `NativeThermalHistoryTests.cs` reads the
shared histories and retires a restarted generation through retirement, the
generation proof and managed resolution. `NativeHandbackTests.UncleanEnds.cs`
retires or refuses real generations with every end of the table above,
interrupts Setup after each record it publishes, and shares its histories
(`native-unclean-ends-v1.json`) with the Rust readers, which check what a
later start finds after each. `NativeSealedHistoryTests.cs` writes the shared
sealed histories (`native-owner-runs-v1.json`) with its own encoder and
requires the same references, commitments and proofs with and without the
sealed files. No test reaches `ReadLease::acquire`, `ReadLease::unclean_end`,
`Origin::undrained_launches` or `Store::activate_first`: they need the
installed origin and its protected roots. What `ReadLease::retire` and
`ReadLease::confirm_drained` do with their custody is tested through
`retire_original` and `confirm_original`, over a real owner store. The
private-root tests use an
injected store and a custody double. The status tests take the reason from a
custody double (`writes_blocked_says_why_in_a_recovery_only_process`, in the
`writes_blocked` lanes).

## Three-role packages

A package version fixes which role images a package has. Both languages can read
and write a version that adds the Fan Stop guardian. Production admits the
two-role version only.

| | Two roles | Three roles |
| --- | --- | --- |
| roles.bin | `OpenBlade.WindowsNativeRoles` v1, two digests, 132 bytes | v2, three digests, 164 bytes |
| package.bin | `OpenBlade.NativePackage.v2`, 12 fields | `OpenBlade.NativePackage.v3`, 13 fields: the guardian's artifact record is appended |
| Recipe name | `two-executables-static-crt-system-imports-v2` | `three-executables-static-crt-system-imports-v3` |
| Epoch records | `OpenBlade.NativeEpoch.v1`, 11 fields | `OpenBlade.NativeEpoch.v2`, 12 fields: the guardian's artifact ID is appended |
| app folder | The Service and Session Agent | Those two and `OpenBlade.FanStop.Guardian.exe` |

The header of package.bin selects the version. One table in each language turns
it into the image list, the recipe name, the epoch version and the inventory
layout: `NativePackageRecipe` in C# and `native_package/recipe.rs` in Rust.
native-package-v3.json holds the two tables and their records to each other.
Records of the two-role version keep their exact bytes.

The guardian's whole artifact record is stored, like the other two. With the
records of the release images package.bin would grow from 3156 to 4003 bytes.
Both package readers still refuse that guardian image for its imports, as
described below. With the Service and Agent identities at their 4096-byte bound
the record still fits its 16384-byte bound.

A reader takes the guardian's image only when all of this holds:

- package.bin, the epoch records and roles.bin have the matching versions.
- The three artifact IDs share one build nonce, and the three digests differ.
- The image has the features and the capability of a build with
  `service-fan-stop-guardian-host-v1` and no others. The Service and Session
  Agent roles still refuse the guardian's features by name.
- The image imports only reviewed system DLLs, like the other two.
- The app folder of a selected epoch has exactly the version's files.

The image is held, checked and retained like the other two, also when Setup
finishes and retires an epoch that never started. The Service gives the held
image to its guardian client, which starts that file and no other; see
[The guardian image](windows-native-thermal-mutation.md#the-guardian-image).

One closed constant in each language keeps the version out of production:
`NativePackageRecipe.GuardianAdmitted` and `GUARDIAN_ADMITTED`. While they are
closed, the bundle reader refuses the guardian's file and a v2 inventory, the
publisher refuses the package before it reserves an epoch, and every reader
refuses the package and epoch records by their header.

The constants are not the only thing that refuses the release guardian. Its GPU
sampler imports `pdh.dll` and `dxgi.dll`, and neither reader's list of reviewed
system DLLs has them (`NativeArtifact.IsSystemImport` and `SYSTEM_IMPORTS`). A
test in each language holds that refusal with the guardian admitted.

The stage that admits Fan Stop therefore has to:

- Review both DLLs into both import lists first.
- Open both constants together.
- Admit the Service's guardian client.

## The Tray and the installed Session Agent

The C# Tray stays in %ProgramFiles%\OpenBlade and manages the Session Agent of
the active backend. WindowsNativeSelectedAgent (OpenBlade.NativeCustody) answers
which one that is, and ActiveSessionAgent (OpenBlade.Tray) asks it for the Tray.
The local-development deployment client links that file, so it expects the Agent
the Tray starts (see [the deployment broker](unattended-deployment-broker.md)).
The local-development broker uses the same class for its health and payload
checks, and FirmwareSmoke for the versions it reports. Both also call
VerifyImages, which checks and holds every image of the package, because they
answer for the Service too.
In the Tray it runs with the signed-in user's token. It reads only what the
public root lets Users read, takes no writer or custody lock, and writes nothing.

| Store and service configuration | Session Agent |
| --- | --- |
| No ProgramData\OpenBlade.NativeEpochs | The one beside the Tray. Nothing else is read. |
| An entry with that name that Setup did not create or the Tray cannot read, and the service is outside it | The one beside the Tray. The entry is not opened further. |
| No selection, Retired or Unresolved, and the service is outside the store | The one beside the Tray. When an install stops before native startup, Setup retires its epoch and restores the managed service. It is Unresolved when Setup could not finish that. |
| Committed, and the service runs the epoch's Service image | The epoch's Agent. |
| Provisional, a frontier ahead of the selection, or a service that names another backend | None: the installation is changing or was interrupted. |
| Any record, folder or image that is missing, malformed, untrusted or a reparse point | None. |

For a committed epoch it requires the exact public root recipe, the protected
owner and DACL of every entry, matching selection, frontier, phase and origin
records, no Retired record, the package and role records by digest, an app
folder with exactly the two images, and the Agent image's size and SHA-256. The
epoch folder and that image stay open until the process exists, and the
selection and frontier are read again immediately before the launch.

Decisions that differ from the managed Tray or need a reason:

- The reader does not authenticate the signed package. That needs the enrolled
  key and the exclusive writer lock, which a standard user must not have. It
  trusts the installer's protected custody, as the Rust reader does, and the
  native Agent authenticates its package when it starts.
- A refusal starts no Agent and is never treated as a managed installation. The
  reason goes to the Tray's trace. The sign-in task is separate and still starts
  the Agent it names.
- Any user can create an entry with the store's name in ProgramData. Only its
  owner tells it apart: Setup creates the store owned by Administrators, and a
  standard user cannot assign that owner. ObserveStore applies this one rule for
  the Tray, the managed Service's admission and Setup. An entry whose owner the
  Tray cannot read is treated the same here, because Setup lets Users read its
  store and only administrators configure the service. See
  [store presence](windows-native-origin-status.md#store-presence).
- Launch keeps the managed process settings: no shell, no verb and no arguments,
  so the Agent has the Tray's user and integrity. Only the path and working
  directory differ.
- Complete shutdown signals the Agent beside the Tray first, without any check,
  and then the selected epoch's Agent. Either can be running after a backend
  change, and the [sign-in lease](windows-native-agent-sign-in-lease.md) keeps
  them from running together. When the selection is refused, an epoch's Agent is not signalled; the
  Tray traces the reason and still exits.
- About shows the package version from roles.bin for both components, because
  the native images carry no version resource. The text is the one the managed
  files of that build state: `X.Y.Z+<rev>` for Stable, `X.Y.Z-nightly.N+<rev>` for
  a Nightly, whose number is the fourth part in roles.bin, and `65535.x.y.z+<rev>`
  for local development. It shows Unavailable when the selection is refused.
- THX setup keeps its managed host in %ProgramFiles% for either backend (see
  [THX audio](windows-native-agent-thx-audio.md)), but does not start while the
  selection is refused.

The Tray resolves the Agent once at each start and stop. If it started while
Setup was changing the installation, start the Tray again after Setup finishes.

## Setup and next boundary

SetupNativePackageTransaction wraps the existing concrete payload transaction.
It publishes the actual authenticated native package and provisional selection
before activation/startup. SetupCommandRunner uses its bound candidate health
path before final commit. Readiness must match the selected immutable Service
path/digest and the original retained launch; the existing typed status exchange
brackets actual pipe-peer and live-launch checks. Commit rechecks that launch and
binds readiness to this provisional commitment. Missing incoming origin/launch
binding denies. After attempted native activation, errors preserve unresolved
state and bypass the managed runner's automatic restoration/fallback sequence.
The default managed path keeps its previous behavior.

SetupGuardianQuiescenceGuard refuses a pending Fan Stop reservation, and a
guardian process that runs from the install folder, a transaction sibling of it,
or anywhere under %ProgramData%\OpenBlade.NativeEpochs, where an epoch keeps its
images. A guardian whose path cannot be read is refused too; one that has ended
is not. The guard only observes. The guardian's owner ends it.

When it asks depends on the installed Service:

- Not running: nothing in the run can end the guardian or clear the reservation,
  so Setup refuses before its first change.
- Running, with a reservation of another Service process: Setup compares the
  process number and start time in the reservation with the running Service. If
  they differ, or Setup cannot read them, it refuses before its first change.
- Running otherwise: the guardian returns the fans to Automatic and ends when
  Setup stops that Service. Setup gives it ten seconds after the stop and then
  refuses. The installed files and the epoch are unchanged by then, so Setup
  puts the installed version back (see [After a refusal](#after-a-refusal)).

A restart of the computer ends a guardian that stays, but keeps a pending
reservation. Only the Service process that wrote the reservation archives it.
After that process has ended, the refusal does not clear by itself: the
reservation has to be resolved by hand first.

Setup asks again before it moves the payload folders, configures the Service for
the version it installs, or removes files or data. Before it starts the previous
Service again it asks a narrower question, which the next section describes.

### Unfinished work at the switch from managed

Some work only the managed Service can finish. The native Service never does it,
and a switch in the middle would leave it undone for good. When a native package
that takes over the mailbox replaces a managed Service, Setup therefore looks
for three things in `ProgramData\OpenBlade`, in this order:

| Work | Where | Refused before the first change | Refused after the managed Service has stopped and its exit is confirmed |
| --- | --- | --- | --- |
| Restore the settings from before HyperBoost | `hyperboost-ownership.json` | EnablePending and RestorePending. OwnedConfirmed passes: HyperBoost is on, and the stop turns it off | Everything but a Relinquished record that the native Service accepts too |
| Confirm a laptop control by reading it back | `laptop-control-pending.json` | An entry that is not confirmed. The microphone light has no reading and never counts | The same: the stop can cancel a control that was just written |
| Move the settings of a release that knew one user only | `profiles.json`, `battery-preferences.json`, `battery-configuration.commit.json` or `manual-overrides.json` in the folder itself | The account in `authorized-user.sid` has neither the marker `.legacy-migration-complete` nor settings of its own in `users\<SID>` | Not asked: only a start moves them |

A missing file passes. A record that is invalid or cannot be read is refused both
times, and so is a data folder that others may change. An upgrade from one native
version to the next asks nothing, because no managed Service ran in between.

A deleted owner account has nothing to move, because nobody can start OpenBlade
in it again. Setup takes an account for deleted only when its SID belongs to this
computer, Windows no longer maps it to a name, and `ProfileList` has no entry for
it (`SetupOwnerAccount`). Windows gives the same answer for a domain account while
the domain cannot be reached, so such an owner is still refused. So is one whose
profile was left behind, and one that cannot be looked up.

What finishes HyperBoost depends on its record. RestorePending needs **Retry
saved setting**, which works only on external power. The other states end once
the managed Service reads HyperBoost off: close Synapse and other software that
controls fans or performance, because it blocks the exit, then turn HyperBoost
off. A Service that finds EnablePending after a crash changes nothing while
HyperBoost is on. After a restart of the computer it can turn HyperBoost off.

The first refusal changes nothing. After the second one nothing is activated and
no epoch exists: Setup puts the installed version back and starts it again, so
the managed Service can finish. Setup never writes these files. A laptop stays on
the managed version while a record is invalid, while the managed Service refuses
its restore, or while a laptop control cannot be read back.

The Service and Setup compile the same readers (`HyperBoostOwnershipJournal.cs`,
`LaptopControlPending.cs`, `SingleUserSettings.cs`). After the stop the
HyperBoost check is stricter (`IsRelinquishedForNative`): it accepts nothing the
native reader refuses, such as a Turbo base or a member written twice at any
depth. The managed Service removes a finished record when it starts, so the next
run of the installer passes.

### After a refusal

An install or uninstall can stop after it removed the sign-in tasks and
shortcuts and stopped the Service. What follows depends on how far it came with
the installed version, which SetupServiceTransition records:

| Transition | Meaning | After a failure |
| --- | --- | --- |
| Unchanged, ManagedPrepared | The installed Service can run again, stopped or not. | Setup restores the tasks and shortcuts, and starts the Service if it ran before. |
| NativeRetirementPossible | The retirement of the native epoch may have begun, or an earlier run left the epoch open. | Nothing is restored. Records and files stay, and the next run of Setup recovers from them. |
| NativeRetired | The epoch is closed, or an earlier run ended while it closed it. Its Service cannot start again. | As above. |
| RemovalPossible | An uninstall asked Windows to delete the Service. | As above. |

A native epoch counts as unchanged until just before the first record of its
retirement. WindowsNativeInstalledSelection checks everything before that write
and sets RetirementMayHaveBegun at it, so a refusal by any of those checks leaves
the version that can run. A write that failed is treated as made. A run that
ended inside the retirement leaves the epoch selected. The next run sees that
from the exit marker or `Retired.bin`, over which the launcher refuses the epoch
(CanNoLongerStart).

Setup restores the tasks and shortcuts first and the Service last. A start can
take long or fail, and Windows starts the Service at the next restart anyway,
but only Setup puts the rest back. The Service also has its own time limit, 150
seconds, after the 60 seconds for everything else. Before it starts a native
Service, Setup checks that the epoch is still selected and that Windows still
names its image, releases the epoch's files, and waits for the old process to
end. It then requires the same readiness as after an install, from that image,
within 30 seconds. The service configuration of a native version is not written.

Windows starts a crashed Service again by itself. When Setup finds the Service
starting or running, it does not start it, and requires the same readiness.

Setup starts no Service, managed or native, while a guardian may own the fans:
when the reservation is open and a guardian process runs, or cannot be
identified. The Service would find the reservation and block its own hardware
access, but the guardian would still hold the fans. Setup then restores
everything else and says that OpenBlade was not started. The other two cases
allow the start:

- No reservation, but a guardian process: the Service archives the reservation
  only after it saw the guardian return the fans and end its ownership.
- A reservation, but no guardian process: nothing is left to meet. The Service
  blocks its hardware access until the reservation is resolved, as it does when
  Windows starts it.

A restart of the computer ends the guardian and starts the Service.

### An ordinary Setup over a native version

Only a Setup built with native support can stop a native Service and retire its
epoch. Any other Setup asks one question before it changes the installed
version: when the store exists, does the installed Service run an image inside
it? RunsFromStore gives the answer from the path alone. Setup puts native images
nowhere else, and the Tray applies the same rule. When the answer is no, an
install asks a second question: will its own managed Service start? See
[the check before a managed install](#the-check-before-a-managed-install).

| Installed Service | Ordinary Setup |
| --- | --- |
| None, or no store on the computer | As before, except for the next three rows. The service configuration is not read. |
| Outside the store | As before. Every published release registers `"%ProgramFiles%\OpenBlade\OpenBlade.Service.exe"`, LocalSystem, automatic start. A service that was reconfigured by hand is still replaced. |
| None or outside the store, and `current.bin` still selects an epoch that is not Retired | Install stops and names the native version's installer, because the managed Service could not start. Uninstall works as before. |
| None or outside the store, and the managed Service could not accept the records | Install stops and asks the user to install the newest version. Uninstall works as before. |
| None or outside the store, and the store was deleted but a program still holds it open | Install stops and asks for a restart, because the managed Service could not start before the store is gone. Uninstall works as before. |
| Inside the store, running or stopped | Install and uninstall stop, say that this installer cannot replace or remove the installed version, and name the installer that can. |
| Its configuration cannot be read, and a store exists | Setup stops before it changes the installed version, says that it could not read the service's settings, and asks for a restart. The Windows error follows the message. |

Uninstall refuses too. Removing the Service and the program files succeeds, but
the epoch stays Committed and every managed Service is then refused, so the
reported success would leave no version that can be installed except a native
one. The native version's own installer or its entry in Windows Installed apps
removes it and retires the epoch. The uninstall refusal names only that
installer, because its reader may have come from Installed apps.

The install refusal also names the way back: remove the installed version in
Windows Installed apps, then run this installer. That works when this
installer's managed Service trusts the signature of the native version. A
release build trusts none yet, so its Service does not take over the laptop after
a local-development native version, removed or not.

RunsFromStore looks for the store anywhere in the command line, not only in the
image path. The Tray starts no Agent for a command that names the store in an
argument either, and Setup must not disagree with it.

The refusal comes after the check that ignores a superseded bundle's uninstall.
Burn runs that uninstall after a native bundle replaced a managed one, and it
must still succeed.

#### The check before a managed install

The managed Service reads the native records before it takes control, and only
says so when it cannot accept them
([A managed Service that may not take over](#a-managed-service-that-may-not-take-over)).
Before this check, Setup replaced the
installed version, waited for a Service that refused, and put everything back.
Now Setup asks first, after it has read the installed state and before its first
change. It covers a first install, an update and a repair, from the command line
and in the graphical installer.

Setup does not interpret the records itself.
`ManagedMailboxStartup.RequireAdmissible` is the question. It runs
`ManagedMailboxStartup.Open`, the Service's own start, in the same order and with
the same code for the store, for the handoffs in `ManagedHandoff` and for those
in the older mailbox folder. Only the opens are ones that change nothing. Where
the Service would publish a record, Setup only checks that no different one is
there, so a handoff that the Service will finish by itself is accepted. The
question writes nothing and creates no missing lock. Tests compare both answers,
and the folders before and after, for every kind of record and for damaged
locks. One runs an installed Setup's own opens on a private folder in place of
`ProgramData`.

- The check uses the trust of the managed Service that this Setup installs. A
  released one trusts no key, so it refuses the history of a local-development
  native version, also after that version was removed.
- A lock that another process holds is not an unreadable record. Setup waits
  for it exactly as long as the Service does, about six seconds in six tries,
  and then says that a program is using the records.
- It takes the writer locks that the Service takes, in the store and in
  `ManagedHandoff`. A writer lock in `ManagedHandoff` or its parent folder that
  cannot be taken, but that nobody holds, makes that folder unavailable. The
  Service then starts without it, and Setup accepts that. Neither takes the
  writer lock of the older mailbox folder.
- It does not take the two exclusion locks of the managed Service. The version
  that Setup is about to replace still runs and holds them. Setup checks that
  each is a plain file with the owner and access that the Service requires,
  through an open that no holder refuses and that keeps nobody out.
- It still differs from the Service in three ways. It does not notice an
  exclusion lock that a program other than the managed Service holds; that
  Service then waits and fails to start. It judges only what is there now, and
  the Service can fail later when it writes, for example on a full disk. It does
  not start an enrolled run of a LocalDev Service, which that Service starts
  without when it fails.
- Without a store, or with an entry of that name that Setup did not create, no
  record is opened and Setup takes the same steps as before. The older store
  location is looked at only when the store exists.
- An entry whose owner nobody can read is left to the Service.
- Setup's own two notes about damaged records that it set aside are read before
  any history, by the Service and by this question in one place. With both, the
  Service starts and holds every change, so a repair or an update goes on. With
  anything less the move is not finished: Setup refuses and says to run it again.
- Setup asks as an administrator and the Service reads as LocalSystem. An entry
  that only LocalSystem may open stops Setup and not the Service; OpenBlade
  creates none.
- A Setup that installs a native version, or that opened the store to retire
  one, does not ask. It reads the records for its own work.
- An uninstall starts no Service and does not ask. It leaves the records alone.
- A LocalDev Setup without native support has no LocalDev keys, but its Service
  has them. When only the signature is refused, that Setup goes on, and the
  health check decides as before.
- The reason is in the setup log. The message to the user does not contain it,
  and names that log only when this run writes one. A run of the graphical
  installer does. The command-line Setup on its own does not.

Setups that were released before this check do not have it. Their install points
the Service at the managed version and fails; their uninstall removes the
Service. A native Setup recovers from both.

#### What counts as damaged

A reader that refuses the store says only that it cannot accept it.
`WindowsNativeStoreExamination` then reads every record once more, changes
nothing, and notes what it saw in each. One place, `NativeStoreAnswer.Judge`,
turns those notes into an answer. Only the step that
[sets records aside](#records-set-aside) acts on it. The Service and every
message about the refusal are the same as without it.

A record is damaged only when no version can read it. There are three proofs:

- It has no complete first line `OpenBlade.<Name>.v<N>`. Every later record must
  keep that form. JSON files and the rows of the thermal journal have no such
  line; for them, text that is not JSON is the proof.
- Its name and version are known, but it is cut off, has fewer lines than the
  version, or a field has a shape that the version does not allow.
- Its bytes differ from the digest in a whole record, or a whole record names a
  file that is gone. The package and its images are judged only this way.

Everything else has another answer, and it wins over damage beside it, in this
order:

| Answer | When |
| --- | --- |
| `AnotherVersion` | A whole first line, word, JSON member or file name that this version does not know, more lines than it knows, or a count above its limit. |
| `UnknownRelease` | A key or signature that this version does not trust. A released managed version trusts none, so it says this for every version that it finds. |
| `Held` | Another program has a lock or a file open. |
| `Unreadable` | Windows refused the read, or the disk failed. |
| `DamagedNote` | One of the three proofs, in a note that Setup left after it moved damaged records. There is nothing left to move. |
| `Damaged` | One of the three proofs, and none of the above. |
| `NotProven` | Nothing above. It is no promise that the store is whole. |

An error that is none of these is not turned into an answer; it stays an error.
What a crash can leave of a version that was never selected is no damage, because
Setup clears it. The same holds for files of the thermal history that no whole record
names, because a crash can cut the start of a new segment. They are still read,
as are the files beside a damaged `package.bin`, for a sign of another version or
a file in use. In every other place, a record that a digest contradicts counts as
another version's only by its first line. `set-aside.bin` alone is a move that Setup has not finished; that
is no damage either. The answer also says whether a run may still be open and whether
a Fan Stop reservation exists, for that step.

Some damage cannot be proven, and the answer is then `NotProven`: a journal that
ends exactly after a row, the last record of a chain that is gone or has another
valid value, and two copies that differ without a digest between them. The
`ManagedHandoff` folder is not examined, because the managed Service starts
without it.

### Lifecycle rehearsal

`NativeLifecycleRehearsalTests` in OpenBlade.Setup.Tests runs a package's whole
life through the real Setup: install over managed, repair, upgrade, failure at
each step, handback, uninstall, and an ordinary or released Setup run over it.
The folders are temporary, and `RehearsedComputer` scripts the service control
manager, processes, sign-in tasks and registry. A test platform without scripts
works on private paths, finds nothing installed, and throws when a test asks the
real service control manager, registry, PawnIO or native store for more. After
each step the rehearsal asks both Services whether
they may take control and requires the expected answer. A skipped test there is
a known gap and names the code that causes it.

`SetupRestorationRehearsalTests` refuses each command at every step before the
retirement and after its first record, fails the restoration as well, and ends
Setup at every write of a run that restores. RehearsedWindows blocks the
hardware access of a Service that starts beside a reservation, and fails every
rehearsal in which Setup starts one while a guardian may own the fans.

`NativeGuardianRehearsalTests` does the same for packages with the Fan Stop
guardian, which it admits for each test: every change between two roles, three
roles and the managed version, an upgrade that ends at each of its writes, every
refusal above, and what an uninstall keeps. One test holds production to refusing
such a package. An uninstall keeps every epoch with its images. The guardian's
history is in the saved data and goes only when that is removed.

The tests need `-p:OpenBladeNativePackageTests=true`, which the solution build
does not set. `build/Test-NativeSetupLifecycle.ps1` builds and runs them and the
matching Service tests, and fails when too few run. CI runs it after the solution
tests, and after the Setup or Service tests when a change selects those.

`shared-user-data-vectors.json` covers the files that both backends write for a
user: profiles, preferences, manual overrides and the thermal convergence
ledger. A managed and a Rust test read it, so what one Service saves reaches the
other unchanged and comes back byte for byte.

### Failure before native startup

A managed-to-native install that fails, or is canceled, before Setup submits the
native start gives the user the working managed version back. Setup does this in
order:

1. SetupNativePackageTransaction.RollbackAsync marks the epoch Unresolved.
2. It rolls the payload back. IsActivated stays true until the payload itself
   reports that the previous files are in place (IsRolledBack). A leftover
   folder that cannot be deleted after that is reported, but does not make the
   outcome unknown.
3. It releases the epoch's writer and calls WindowsNativeUnstartedEpoch, which
   takes the writer again and decides from the files alone.
4. SetupCommandRunner restores the managed Service and its registrations.

Step 3 closes the epoch by where Begin stopped:

| What is on disk | Rule |
| --- | --- |
| Nothing reserved | Nothing to close. |
| A frontier that names this epoch | RetireNeverStarted, below. |
| preparation.bin, which records the managed mailbox transfer | Left as it is, after custody confirms that this transfer cancels it. The managed Service then resolves it at its start as canceled-before-native-use. |
| Any other preparation | Begin's own entries are finished: an entry that exists must hold exactly the bytes this package and request produce, and a missing one is written. It is published as Provisional and then retired. If that fails, the folder is moved out of the store as described under [an abandoned preparation](#an-abandoned-preparation). |

RetireNeverStarted is the retirement Setup already uses for recovery, with the
same Retired record, so an older build reads the store as before. Under the
writer and the attempt custody lock it first requires no submission.bin, no
Committed record, nothing in attempts but custody.lock, and no owner record that
names the epoch. The in-memory possibleNativeActivation flag only skips the
attempt; it never replaces this check.

Setup keeps the epoch fenced, restores neither the Service nor its
registrations, and reports that repair is needed when the payload outcome is
unknown, there is any sign of a start, a kept entry is not one of Begin's own,
or a record cannot be published after the frontier. Custody accepts nothing new.

Each interruption leaves a state that the next run of the native installer
handles. Up to the frontier it is an abandoned preparation. From the frontier
on, that run closes the epoch when nothing started from it:

- A package without a mailbox handoff finishes the publication, retires the
  epoch in PrepareServiceForInstallAsync and continues the install.
- A mailbox package takes over only from a running managed Service, which the
  open epoch keeps from starting. When Windows does not run the Service, that
  run retires the epoch with RetireNeverStarted, before the handoff capture, and
  stops. It does not start the managed Service. Install the previous version,
  then run the native installer again. An epoch with any sign of a start keeps
  the handoff capture's refusal and is not changed.

Folders that the interrupted run left in Program Files do not stop that run. It
decides about them first, as described under
[folders in Program Files](#folders-in-program-files).

The interrupted run may already have configured the Service for the native image.
An ordinary Setup refuses such a Service, so the run that closes the epoch also
puts the managed path back, without a start
(`WindowsSetupPlatform.ReturnServiceFromClosedEpochAsync`). It closes the records
first, because closing them is the proof that nothing started. When it stops
between the two steps, the previous installer refuses, and the next run of the
native installer passes the same check on the Retired epoch and repeats the
second step. It changes only a path that names exactly the image of the epoch it
closed. The managed image may be missing: the previous installer brings that file
back, but does not replace a Service that names a native image. A run that ends
with "Repair is needed" also puts the path back when every check that nothing
started had passed and only a record could not be written.

After Retired, the managed Service is admitted. An ordinary Setup cannot retire
an epoch, so the previous installer repairs the installation only after that.

#### A managed Service that may not take over

At its start the managed Service reads the native records before it opens
anything. When they do not let it take over the laptop, it used to stop, and only
its log said why. It now keeps running, for that one purpose (`BlockedService`):

| Request | Answer |
| --- | --- |
| Status, subscription, state check, cooling pad status | A status with `writesBlocked`, no verified laptop, no confirmed state and `controlsOffReason` 11, or 12 when it could not read the records. The Tray shows the reason and the next step. |
| Diagnostics export | An archive with the reason and the log line that names the evidence. |
| Complete shutdown | The Service stops, under the same access rules as before. |
| End the suppression of the lighting | Stored: nothing is suppressed. The Session Agent sends this after it connects and repeats a refused one. |
| Everything else | Blocked, with the reason. |

It cannot reach the laptop, because nothing that could is constructed. Its host
fails before Windows' service host resolves the worker, so the control HID handle,
the readers, the Fan Stop guardian's client, the driver backends and the saved
settings are never created. `BlockedServiceTests` starts the product's own
registrations that way, lists what was constructed, and lists every object that
the pipe holds. Its profiles are the defaults, so the Tray does not export
them.

Reason 11 tells the user to install the newest version, because another version
may have written the records. Reason 12 says to restart the computer and names no
version. A missing record or folder is reason 11, because reading it did not
fail. Any other failure of Windows (`UnauthorizedAccessException`, `Win32Exception` or
an `IOException` with a Win32 code, anywhere in the chain) says nothing about the
records (`NativeCustodyAdmission.IsAccessFailure`).

The cases are the ones that stopped it before:

| At the start | Managed Service |
| --- | --- |
| No native records, or a store that is not OpenBlade's | Takes over, as before. |
| Records that it can confirm as finished | Takes over, as before. |
| Another process holds a record or a lock | Waits up to about six seconds, then fails, and Windows starts it again. It does not explain: the holder may be a Service that is just stopping. |
| Records that it cannot read, cannot verify, or that are still owed | Keeps running and explains. |
| Any other failure | Fails, and Windows starts it again. |

Windows shows such a Service as Running, so Setup does not go by that state:

- `SetupServiceHealthProbe` refuses a status with that reason. An install or an
  update that ends there is rolled back, as it was when the Service stopped. It is
  not asked a second time.
- A blocked Service holds an event with the name
  `Global\OpenBlade.Service.Blocked.<process ID>` for as long as it runs, and
  creates it before it opens its pipe (`BlockedServiceSign`). Setup takes the
  process ID of the running Service from Windows and looks for that event. It asks
  the Service nothing, because a Setup of another version often speaks another
  protocol. The name and its meaning must never change.
- Any user can create an event of that name, so only one that LocalSystem owns
  counts. Administrators may read its owner and nothing else. If someone else has
  the name already, the Service logs that and explains without the sign. Setup
  then treats it as any other Service. Beside a native epoch an install or a
  removal can then fail, and an update that is rolled back can say that it could
  not put everything back. This gives nobody control of the laptop, which the
  blocked Service never had. Setup works again when that program has ended, and
  its log has a line that names the event and who owns it.
- A rollback accepts a blocked Service only where it was blocked before, also when
  it answers in another protocol or not at all.
- A Service that still waits for a lock shows no sign yet. Setup treats it as any
  other Service.
- Beside an open epoch Setup stops the blocked Service first and goes on as it
  does without a running Service: it closes an epoch that never started, or an
  uninstall retires it.
- Setup does not ask a blocked Service for a mailbox handoff and does not stop it
  for one.

The installed Service answers for its own version, and
[the check before a managed install](#the-check-before-a-managed-install) for the
incoming one. They can differ:

| Installed Service | Check before the install | What the user sees |
| --- | --- | --- |
| Blocked | Refuses | The refusal. Nothing is stopped or changed, and the installed Service goes on saying why it is blocked. |
| Blocked | Accepts | The update goes through, because the new version can confirm the records. |
| Takes control | Refuses | The refusal. The installed version goes on controlling the laptop. |
| Any | Cannot tell, or the records change afterwards | Setup installs and checks the new Service. If that one is blocked, the previous version comes back and Setup says that OpenBlade cannot control this laptop. |

#### An abandoned preparation

A crash or a power loss before the frontier leaves an epoch folder that nothing
selected. The managed Service does not take over the laptop beside it. Setup with native
support therefore begins every install and uninstall by moving such folders out
of the store, to `%ProgramData%\OpenBlade\NativeAbandoned`
(`WindowsNativeAbandonedPreparation`). The store is then the verified bootstrap
again, which every managed version accepts. The moved files are kept for a
diagnosis until the saved data is removed.

Setup decides under the store's writer and from the files alone. The store must
have no `current.bin`, no `selection-*.bin`, the exact `root.bin` and an owner
folder that holds only its lock. In the epoch folder it allows only the names
that Begin writes before the frontier for a package of any version, empty reservations, and an `attempts`
folder with nothing but a `custody.lock` that nobody holds. The content of the
other files does not matter, because a power loss can cut it off. One entry
that does not fit keeps every folder where it is, and the message names that
entry. A folder with `preparation.bin` or `managed-handoff.bin` stays for the
managed Service, which resolves it from the transfer it records.

The folder moves first and its reservation second, each in one rename. A run
that stops between them leaves a reservation without a folder, which the next
run moves as well.

An install that stopped while it created the store itself leaves only
`root.bin` and `writer.lock`, or less. The next run finishes the creation.

#### Records set aside

Damaged records can stop every version. Setup can then move them to a kept
folder, after a restart and with the user's yes. The user starts it with **Move
damaged records** on the failure page of the graphical installer, which runs
`OpenBlade.Setup.exe set-records-aside`. That command asks in windows. It takes only
`--progress-pipe` and `--log`, so a command line cannot answer for the user.
Without a window it changes nothing and ends with exit code 4.

**No released Setup offers this yet.** It needs the keys of released packages,
and the product has none, so it says that this installer cannot do it. A released
managed version trusts no key either and answers `UnknownRelease` for every
native version it finds. That is right: it cannot prove damage there.

##### When Setup offers it

Every one of these must hold, and Setup asks them again after the restart:

- The answer about the store is `Damaged`. Every other answer refuses.
- There is no Fan Stop reservation and no guardian.
- No version that Windows has registered, or that a readable `release.json` in
  the store names, is newer than this Setup or has a version that it cannot read.

##### The steps

| | Step | If Setup stops after it |
|---|---|---|
| | The user says yes to the warning | Nothing has changed |
| 1a | `set-aside-request.bin` in `%ProgramData%\OpenBlade`: ID, start of Windows, the Service's start type, the damaged file | The next run goes on from here. Other runs of Setup: see [an open request](#an-open-request) |
| 1b | A registry key that Windows keeps only in memory, with the ID | Same |
| 1c | The Service is set to Disabled, and that is read back | Same. OpenBlade stays off until then |
| 1d | The Service is asked to stop. The restart ends one that does not | Same |
| | The user restarts Windows, chooses **Move damaged records** again and says yes to the move | Same |
| 2a | The Tray and the Session Agent end. No program of OpenBlade runs, the locks of the store are free, and the same file is still damaged | Same |
| 2b | A new folder `%ProgramData%\OpenBlade.NativeSetAside-<id>`, private from its creation | An empty folder may stay. It means nothing |
| 2c | `set-aside.bin` in the store, under its locks | No version starts. The next run of any kind finishes the move without a question |
| 2d | Every other entry of the store moves, then `ManagedHandoff` and its files, and `writer.lock` last. Each is one rename on the same volume | Same. Each entry is in exactly one of the two places |
| 2e | `set-aside-done.bin` | The managed Service may start, with the hold below |
| 2f | A Service whose program was in the store is removed. Its configuration goes to `removed-service.txt` in the kept folder | The next run repeats this |
| 2g | The key and the request are deleted | Done. OpenBlade stays off until an installer runs |

**A restart** is proven by two signs together: the key is gone, and Windows
gives another time for its start (`WindowsBootIdentity`). **Shut down** with
Fast Startup keeps the key. A changed clock changes only the time. Without both
signs Setup asks for the restart again.

**The Tray and the Session Agent** start again at sign-in, also while the
Service is off. Setup asks each to end through the shutdown event of its own path,
and only when that path is in the installation folder or in the store, where a
native version keeps its Session Agent. A program of that name anywhere else is
left alone and stops the move, as does a Service or a guardian that runs. Setup never ends a
process by force. After the move, the sign-in task of a native version names a
program that is gone: Windows then starts nothing and shows nothing. The next
install registers the task again with its own program.

**One Setup at a time.** Every run holds `OpenBlade.setup.lock` in Program Files
from before its first check to its end, also while a window waits for an answer.
Another run stops with "Another OpenBlade Setup is running". Windows removes the
file with the process. Setups that were released before it do not know it.

**The request is taken back** when the user cancels, when a check fails for good,
and when the Service is no longer Disabled after the restart. Setup then gives the Service its start type back and reads it. If Windows refuses that, the
message says to set **OpenBlade Service** to Automatic in Windows Services. Setup
does not start OpenBlade itself, so it is back after the next restart. When
something only is in the way, such as a program that still runs, a window asks:
**OK** keeps the request, and OpenBlade stays off until the next try. **Cancel** takes
the request back.

An entry that cannot be moved stops the move there, and the message names it.
Setup never copies, overwrites or deletes a record. An uninstall finishes a move
that has begun before it removes anything, and refuses while it cannot. When an
older Setup removed `%ProgramData%\OpenBlade` in the middle of a move, Setup makes that
folder again and moves what is left. **Remove saved data** leaves
the kept folder and says where it is, in the console and in the setup log.

After the move, do not install an older OpenBlade version. Versions from this one on
refuse an unfinished move and start with the hold after a finished one. An older
one can start without looking at the notes.

##### What every run does

`SetupRecordsAsideMatrixTests` holds this table for each command and each entry
where a move can stop:

| State | Install, repair, update | Uninstall | `set-records-aside` |
|---|---|---|---|
| Damaged, no request | Refuses, offers the move | Removes OpenBlade, leaves the store | Asks, then waits for the restart |
| Request | Refuses, says why OpenBlade is off | The same, and takes the request back | Asks for the restart again, or asks for the move after it |
| Begun | Finishes the move, then goes on | Finishes the move, then removes OpenBlade | Finishes the move |
| Done | Goes on | Removes OpenBlade | Says where the records are |
| Done, a note is damaged | Refuses with its own text | Removes OpenBlade | Refuses with the same text |

Without a window, `set-records-aside` changes nothing in every state. When a run
finished the move and fails later, its message says where the records are, that
OpenBlade is off and what stopped it. No such message says that nothing was changed
(`SetupRecordsAside.ExplainAsync`).

##### An open request

Between the first yes and the end of the move OpenBlade is off. Every other run
of Setup first finishes a move that has begun. A request alone moves nothing:

| Run | What happens to the request |
|---|---|
| An install, a repair or an update that the damaged records stop | It stays. The run changes nothing. Its message says why OpenBlade is off, how to continue and how to cancel |
| An install, a repair or an update that passes the check of the records, for example because they are readable again | It is taken back before the first change of that run |
| An install that fails for another reason before that point | It stays, and the message gives both reasons |
| An uninstall | It is taken back after the Service is removed, so a later installation does not find it |
| The uninstall that Burn runs after a refused install (its rollback, without this bundle's marker) | It stays |
| Any of these without a window | The same. The text goes to the setup log, and the exit code is that of the failure |

##### The button

Setup decides, and the graphical installer only shows. Before the failure, Setup
reports `RecordsDamaged` with one of three states. It reports nothing when this
Setup has no keys of released packages:

| State | Meaning |
|---|---|
| `NotAsked` | The records are damaged and there is no request |
| `WaitsForRestart` | There is a request, and no restart is proven |
| `Restarted` | There is a request, and Windows has restarted |

The page shows Setup's text and the button only with such a state. The button plans
one package, `OpenBladeRecordsAside`, which starts `set-records-aside` elevated. The
other packages and the installed bundle are left alone. The command checks
everything again, so an old page cannot start a move that is no longer right.
While it runs, the page has no **Cancel**: the command's own window has it. Setup
reports the kept folder as `RecordsMoved`, and the last page shows it with the next
step, to run the installer again.

The package is permanent and never detected as installed, so Burn neither
undoes it nor counts it as an installation. `OpenBladeRunRecordsStep` is 0 in every
other run and cannot be set from the command line.

##### What it leaves

The store folder stays and holds exactly two files (`NativeSetAsideNote`). A Setup
with native support installs no native version beside them yet:

- `set-aside.bin`: `OpenBlade.NativeSetAside.v1`, a random ID, the UTC time and
  the reason. Setup writes it before it moves anything.
- `set-aside-done.bin`: `OpenBlade.NativeSetAsideDone.v1`, the same ID and the
  digest of the first file. Setup writes it after the last move.

The first file alone keeps the managed Service stopped until another run of Setup
finishes the move. When the first file is gone, one of them is damaged or anything
is beside them, the Service stays stopped as well. Setup cannot repair that, and its message says so. Older versions with a
reader for the store do not know the names and refuse it.

With both files the managed Service starts, but it does not know how native left
the laptop. It holds everything (`SetAsideHold`): it reads and shows the real
state, sends no change at any start, sign-in, power change, suspend, resume or
shutdown, and turns the controls off with the reason. The hold closes writes for
now. It is no write in doubt, so Fan Stop is refused without the lock that needs
a restart. A real reason for that lock still sets it. Behind the write checks the
runtime has only a read-only provider (`SetAsideHeldDeviceProvider`), so a path
that asks no check cannot write either. The cooling pad, native display
brightness, Fan Stop and CPU voltage have their own device or driver and ask the
hold themselves.

Two user actions pass, each after a fresh read and all checks of an ordinary
change:

- **Set fans to Automatic** sends that one command. It is not saved as a setting,
  and the hold stays.
- **Apply my settings** ends the hold for good and applies the saved settings. The
  app does not offer it yet.

The end is one file, `%ProgramData%\OpenBlade\set-aside-released`, with the ID
of the note. The Service writes it before the first change. If it cannot, it sends
nothing. If OpenBlade stops after writing it, the next start is what it is after
any interrupted change: it reads first and does not repeat that change. A missing or damaged file, or
another ID, means that the hold stands.

Everything that can refuse **Apply my settings** comes before that file. After it,
a client that disconnects does not stop the change; only the Service's own stop
does. If the settings then fail, the hold is still over and the answer asks the
user to check the settings and choose again any that did not apply. While that
Service runs, it does not try them again. After a clean stop the next start
applies the saved settings, as every start does.

#### Folders in Program Files

Setup replaces the installation through `OpenBlade.installing.<id>` (the new
files), `OpenBlade.rollback.<id>` (the previous files) and
`OpenBlade.failed.<id>` (new files that were rolled back). Before it creates
one, it writes `OpenBlade.setup.<id>.journal` beside them and holds that file
open while it runs. The journal gets the line `finished` before Setup deletes a
folder it might still need, and is deleted after the last folder. A cut-off last
line does not count. The next run, managed or native, decides from the journal
and the folders that exist (`SetupPayloadLeftovers`):

| Journal and folders | Next install | Uninstall |
| --- | --- | --- |
| `finished`, any folder | deletes them | deletes them |
| No rollback folder | deletes the others | deletes them |
| A rollback folder and no installation | moves it back, then deletes the others | deletes them |
| A rollback folder and an installation, nothing else | adds the line `superseded`, keeps the folder and deletes it when an install succeeds | deletes it |
| Anything else, an unreadable journal, a link, or a folder without a journal | refuses before its first change and names every such folder | leaves it |

The fourth row is the native install that failed after it asked Windows to start
the native Service. `superseded` means that a later run built on the new
version, so the older backup is never moved back over it. A folder that is not
needed and cannot be deleted does not stop Setup; its journal stays, and the
next run tries again. An uninstall deletes these folders before the
installation, so that a crash cannot turn a backup into the installed version.
Released installers know only the folders and refuse while one exists.

Two runs that start at the same moment can both find no journal of the other.
Each lists the journals again after it created its own, so at least one of them
stops before it creates a folder.

When the graphical installer's Setup fails, Burn runs the same bundle's
uninstall. That uninstall must not remove a version that Setup could not put
back:

- Setup restores the bundle ownership marker that was there before, or removes
  its own, as the first step of its recovery. The uninstall then does not find
  this bundle's marker, also when the previous files cannot be moved back.
- A bundle's uninstall that finds no marker changes nothing and reports success in
  two cases. The uninstall entry of the command-line Setup exists: that Setup
  writes no marker, and a bundle removes the entry before it replaces anything, so
  the installed version is not the bundle's. Or a journal says that a rollback
  folder is or may be needed (`HoldsReplacedVersion`), and the next Setup run
  decides about the folders.
- With `--purge`, with this bundle's marker, or without a bundle, the user asked
  for the uninstall, and it removes everything.

Two cases stay open.

A bundle that replaces a version of the command-line Setup removes that version's
uninstall entry before it stops the Service, and a recovery writes the entry back
as its last step. When Setup is ended while the entry is away and no rollback
folder exists, that is before the folders are renamed or late in the recovery,
Burn's rollback removes the version that was installed. The saved data stays.

Setup writes the marker one step before the commit. When it is ended between the
two, Burn's rollback removes the new version and the rollback folder. Nothing on
disk tells this from a power loss at the same point, after which the new version
runs and the user removes it later in Windows Installed apps. Keeping the files
there would make that version impossible to remove. The rollback also removes the
installed version when Setup fails after it wrote the marker and Windows then
refuses to remove or restore the marker.

What Setup reports:

| Message | State |
| --- | --- |
| "The previous version of OpenBlade was restored" | The previous Service, managed or native, runs and passed its health check, or it is "left stopped, as it was before". |
| "Setup did not remove OpenBlade" | An uninstall was refused before it removed anything for good. The Service runs again, or is "still stopped, as it was before". |
| "OpenBlade cannot control this laptop, because the records that another version of OpenBlade left on this computer could not be confirmed" | The Service that Setup started runs only to say so ([A managed Service that may not take over](#a-managed-service-that-may-not-take-over)). Setup put the previous files back. Install the newest version. If this is already the newest version, report a problem on GitHub and attach the setup log. |
| "OpenBlade cannot control this laptop, because it could not check its records on this computer" | The same, but the Service could not read the records, or only its sign says that it is blocked. Restart the computer, then run the installer again. If this happens again, report a problem on GitHub and attach the setup log. |
| "Setup did not finish and could not put everything back" | The files are the previous ones, or the message names the folder that holds them. The Service, a startup entry or a shortcut may be missing. Restart the computer, which also starts the Service, then run Setup again. |
| "OpenBlade was not started again, because Fan Stop may still control the fans" | Everything else was put back. Restart the computer. |
| "Setup did not finish, and OpenBlade may be stopped" | Setup could not confirm that the installed version can run again, and restored nothing. Restart the computer, then run the same installer again. |
| "the installed version of OpenBlade can no longer start" | Its epoch is closed, or an earlier run ended while it closed it. Restart the computer, then run the same installer again. |
| "Setup did not finish removing OpenBlade" | OpenBlade "may be stopped", or it "can no longer start", as in the two rows above. Restart the computer, then remove OpenBlade again. |
| "Fan Stop has not finished" | The reservation is pending. When the message returns after a restart, the reservation has to be resolved by hand. |
| "Repair is needed" | The previous files are back and the epoch is open. The Service is stopped, and the startup entries and shortcuts are not restored. Run the native installer again. |
| "HyperBoost has a saved setting that was not restored" | The managed Service still has a restore to finish. Connect the charger, choose **Retry saved setting** there, then run the native installer again. Retry is refused while HyperBoost is on, for example after a crash: restart the computer and turn HyperBoost off first. |
| "OpenBlade could not confirm that HyperBoost is off" | The managed Service did not turn HyperBoost off, or could not read whether it is on. Close Synapse and other fan or performance software, turn HyperBoost off, then run the native installer again. If it cannot be turned off, restart the computer first. |
| "OpenBlade has not confirmed an earlier change to a laptop control" | The managed Service still has to read a control back. Open OpenBlade, wait until its controls are available, then run the native installer again. |
| "OpenBlade has not moved the settings of an earlier version yet" | An account from a single-user release never started a later version. Sign in to it and start OpenBlade once, then run the native installer again. |
| "OpenBlade could not read its saved data" | The named file is invalid, cannot be read, or is one the native Service would refuse. Run the installer again: another program may have held the file, and the managed Service removes a finished HyperBoost record when it starts. The managed version stays. Its diagnostics export says what it read. It does not contain `laptop-control-pending.json`, so ask for that file when the message names it. |
| "OpenBlade could not open its data folder" | `ProgramData\OpenBlade` cannot be read, or others may change it. Run the installer again. The managed version stays. |
| "This installer takes over from a running version of OpenBlade, and OpenBlade is not running" | A mailbox package found no running managed Service. Run the previous version's installer, then the native one. |
| "Setup could not move an unfinished installation" | Another program holds a file of an abandoned preparation. Restart the computer, then run the native installer again. |
| "Setup cannot verify these records of a native installation" | The store holds an entry that no interrupted preparation leaves. Nothing in it was changed. Keep the store and report the message. |
| "Another program still holds the deleted folder" | The store is being deleted. Restart the computer, then run Setup again. |
| "Setup cannot tell if they are needed" | Folders in Program Files that are not proven to be leftovers. Move them elsewhere, run Setup again, and delete them once OpenBlade works. When no version is installed, uninstall OpenBlade first, because its service is still registered. |
| "Setup could not write to Program Files" | The journal of this or an earlier run cannot be created or opened, for example on a full disk. The Windows error follows. |
| "Its files were kept, but its service and startup entries were not restored" | Setup could not stop OpenBlade or move the previous files back. Restart the computer, then run the same installer again. |
| "The OpenBlade service is registered, but its files are missing" | Uninstall OpenBlade, then run Setup again. |
| "the OpenBlade files on this computer were kept" | In the package log of the graphical installer. Burn's rollback found a version of the command-line Setup, or a rollback folder of an interrupted run, and removed nothing. If OpenBlade does not start, run an OpenBlade installer again. |
| "Another version of OpenBlade is installed" | In the package log. The bundle marker belongs to another bundle, for example one that replaced this one. Nothing was removed. |
| "Setup could not put back the previous version of OpenBlade" | The rollback folder is in use. Restart the computer, then run Setup again. |
| "Another OpenBlade Setup is running" | Another run holds its lock or its journal. It may wait for an answer in a window. Finish or close it. |
| "Another OpenBlade Setup started at the same moment" | A journal appeared after the first look. Run Setup again. If the other run still works, that run says so. |
| "This installer's version of OpenBlade cannot start on this computer" | The store still selects a native version, but its Service was replaced or removed. Run that version's installer again. |
| "This version of OpenBlade cannot start on this computer" | The managed Service could not accept the native records: they are damaged, unfinished, from a later version, or signed with a key that this version does not have. Nothing was changed. Install the newest version. If it says the same, keep the store and read the reason in the setup log. |
| "This version of OpenBlade cannot start on this computer, because the records that another version left here are damaged" | Setup can move them ([Records set aside](#records-set-aside)). Nothing was changed. Install a newer version if there is one, or choose **Move damaged records**. |
| "Setup moved the damaged records of OpenBlade to this folder" | This run finished a move and then failed, for the reason that follows. OpenBlade is off. Run Setup again. A native version cannot be installed after a move yet; install the newest version. |
| "OpenBlade was not removed, because Setup has not finished moving its damaged records" | A move has begun and something is in its way. Nothing was removed. Restart the computer, then remove OpenBlade again. |
| "Setup's own note about damaged records that it moved earlier is damaged" | The two notes in the native store are not whole or not alone. The records are in `%ProgramData%\OpenBlade.NativeSetAside-<id>`. Setup changes nothing. Keep both folders and report the message. |
| "OpenBlade is off, because its damaged records are waiting to be moved" | A request is open ([An open request](#an-open-request)). Choose **Move damaged records** to continue or to cancel. When a reason follows, this run failed for that reason. |
| "Setup could not check the records of another OpenBlade version" | Another program held the native records for about six seconds. Nothing was changed. Run the installer again. If that does not help, restart the computer and try again. |
| "Setup closed the records of an install that did not finish", then "Run the previous version's installer" | A mailbox package's later run retired the epoch. Run the previous version's installer, then the native one. |
| "Setup closed the records of an install that did not finish, but could not return the OpenBlade service to the previous version" | The epoch is Retired, and Windows still names the native image. Run the native installer again. |
| "Setup does not expect this file of the OpenBlade service" | The epoch is Retired, and Windows names another image in the store. The Service was not changed. Report the message. |

On the next run, a Retired selection is history when Windows still runs the
fixed managed Service: that Service is the predecessor, so another failure
restores it again.

Limits:

- Released managed installers cannot clear a folder in Program Files or an
  abandoned preparation. Run the native installer or its uninstall first.
- After an abandoned preparation or an interrupted creation of the store, the
  laptop controls of the managed version stay off until the native installer or
  its uninstall runs. The Tray says why.
- An ordinary Setup does not clear an abandoned preparation. Its install stops
  before it changes anything and asks for the newest version.
- A store that ever selected an epoch keeps its older rules. An abandoned folder
  beside a selection stays and fences the managed Service, also after the
  selection is Retired. A native install continues.
- A mailbox preparation with `preparation.bin` belongs to the managed Service,
  which cancels it at its next start. A failed install can leave one as well,
  for example when another program held its files during the rollback. Setup then
  shows "Repair is needed", but refuses to run again before that start. Restart
  Windows, or run the previous version's installer. A preparation that the
  managed Service cannot cancel stays fenced.
- A Service that an unfinished install configured for the native image is given
  back by the native installer only. Until then an ordinary Setup refuses to
  install or uninstall and names that installer.
- Folders in Program Files that a Setup without the journal left are never
  deleted. The message says what to do with them.
- A first install that lost power after it renamed the new files into place has
  no previous files to go back to. The next install replaces them.
- Setup no longer compares an incoming package with the images in a folder it
  moved away.
- The moved folders use disk space until the saved data is removed.
- A store that is being deleted stops the managed Service until the last handle
  closes. Windows then starts the Service again (see
  [store presence](windows-native-origin-status.md)).
- A managed Service build without a native trust domain refuses every retained
  epoch, including a Retired one.

WindowsSetupPlatform selects this wrapper when the installer carries an
authenticated native package. The next integrated stage
must connect immutable generation layout to SCM/Agent launch, eagerly acquire
loaded origin before dispatch, and supply the real status/ownership provider.
The native reader is already called by installed Service admission and can return
package commitment for a correctly provisioned committed epoch. FirmwareSource
still receives no independent loaded authority and no confirmed-performance
projection. Agent entry bindings remain closed. A package record cannot fill any
of those gaps. Boot, sign-in, original-process identity, real pipe peers, native
retirement and supported feature composition require their separate verification.

Tests in this stage run only audited pure/data/crypto and private-filesystem
cases. Native binaries and the NativeAOT scratch receiver are compile/link or
read-only data inputs. No product/fixture child, IPC, SCM, installation, hardware,
network, elevation or sleep/resume validation is implied.
