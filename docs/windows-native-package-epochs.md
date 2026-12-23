# Windows native package and installation commitments

This layer authenticates a native package and publishes its installation epoch.
It does not prove which executable a process loaded, issue native ownership,
certify worker drain, activate the native backend, or replace the C# product.
It changes neither Contracts nor IPC, which is version 80. Windows is the only target in scope.

## Trust and artifact identity

The supported domain is the existing LocalDev deployment signature domain,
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

A bound build supplies OPENBLADE_NATIVE_BUILD_NONCE (fresh lowercase 32-byte hex)
and OPENBLADE_NATIVE_SOURCE (exact 40-character revision). The marker is retained
in each executable. Ordinary builds need neither variable and emit an explicitly
unbound marker that the package producer rejects. Build metadata is identification,
not trust; only the authenticated package and protected publisher establish its
accepted mapping. The publishing caller is responsible for honest exact-source
build inputs, like the existing release process.

The version 1 app-local recipe contains exactly the Service and Session Agent
executables. Both must be native x64 PE images without CLR or delay-import
contracts. C# and Rust inspect the compiled section and canonical import names.
The fresh app directory has exactly those two files. Both link the C runtime
statically, so their only external imports are reviewed inbox Windows system DLLs,
an external platform boundary; this recipe grants no dynamic-load origin or optional
Razer/NVIDIA/THX module authority. It installs no CIG policy. Additional app-local
assets or optional module consumers require the next integrated loader/origin
recipe and their existing admission, rather than inheriting another backend.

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

The fixed protected namespace is ProgramData/OpenBlade/NativeEpochs. The installer
may provision that root only below the existing protected OpenBlade parent. Each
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

The process decides once, in `ReadLease::acquire`, while it holds the three
exclusive handles (`ManagedHandoff\exclusion.lock`, `owner\writer.lock` and
its generation's `attempts\custody.lock`) and before it records its own read
run. `continuity::clean_end` (`owner_continuity.rs`) returns the proof that
`Store::activate_first` needs, so nothing opens an owner run without the
decision. The end before a process is clean when all of these hold:

- Every earlier launch of this generation has its drain record
  (`require_launch_budget`). A process writes its drain only after it retired
  its read lease, and a lease that had activated retires by publishing
  Retiring and Retired, so a drained launch let go of the laptop itself.
- The last owner run is over: there is none, it ended Retired, or it was only
  reserved. Active is published before the first write, so a run that was only
  reserved never started.
- A whole run, four records, still fits the bound on record files after old
  runs are sealed (Sealed runs below).
- The thermal journal has no `.pending` stage, authenticates whole, ends in
  a settled row and holds no fan change that is still owned. An interrupted
  rollover does not authenticate here, as managed's retirement refuses it.

A read that fails counts as an unclean end. The rule is the same for the
first process of a generation and for every later one. The decision writes
nothing, and only a clean end is followed by sealing. A recovery-only process
adds its own launch, drain and read-run records. It also finishes a roll of
the journal whose files are all written, when the first status reads the
journal (`journal_view`). That is a file operation and sends nothing to the
laptop.

The journal is part of the rule because Setup's exit classification
(`WindowsNativeThermalHistory.Classify`) hands back an unsettled row or an
owned fan change only when it belongs to the last owner. A run opened over
another owner's unsettled row would break that if it then crashed. A retiring
generation whose last run is Retired must meet the same journal conditions
(`Rows` with `requireSettled`). One that Setup retires after a crash hands its
open rows to managed and leaves its chain open, so processes of every later
native generation stay recovery-only too.

The Driver-mode record and the one-shot pending record are not part of the
rule. They name no owner run, each pauses its own writer in every process,
and the process that owns the writer resolves them with its existing
read-only step.

### How a process ends

Retired means that a run is over and left no command in doubt. A Stop therefore
retires its run only when the rows after the journal's last roll end in a
settled row and own no fan change (`Store::retire_active`,
`owner_retirement.rs`). A temporary full charge that is still on is settled, so
the run retires over it and Setup hands nothing back for it. A roll closes
nothing else, so those rows decide for the whole journal, and authenticating
all of it does not fit the time a Stop has. A journal stage, an unfinished roll and a tail that cannot be read count
as doubt. Every other step of the Stop runs as usual, but the process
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
| No drain. Its run ended Retired, was only reserved, or never existed: a start that failed or was cut, a reader that was ended, or a cut between retiring and draining. | Recovery-only | Records the exit and retires. |
| No drain and a run that is still Active or Retiring: a crash, a Stop that found doubt, or a Stop that did not finish. | Recovery-only | Records the exit, hands the open row, the owned fan change, the live temporary charge and the journal stage of that run, empty or not, to managed (`handback.json`), and retires. |
| Several launches without a drain, in any mix of the above | Recovery-only | As above, with one exit for each. |
| Any of the above, and a stage beside the records: a cut inside one, or before its first byte | As without the stage | As without the stage. |
| A run that is Retired over an unsettled row or an owned fan change; a drain beside a run that is Active or Retiring; a record that is torn or missing under its own name. The Service leaves none of these. | Recovery-only, or no start | Refuses and changes nothing. |
| An interrupted roll of the journal | Recovery-only. Its first status finishes a roll whose files are all written. | Refuses and changes nothing, until a later start has finished the roll. |

A generation whose last run ended Retired, was only reserved or never existed
may be retired after a process that did not drain, and the next generation may
then write: that process had no firmware write open, and the journal it left is
settled. Whether native control should stay off after such an end too is still
a decision of the project owner.

Setup publishes the handback, a proof snapshot, the exits and the retirement in
that order. A run that is interrupted after any of them goes on from there and
finds the earlier records identical.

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
(`sealed_files::Folder::publish`): written to a stage in the same directory,
flushed, read back, renamed without replacing anything, flushed again and read
back under the new name. A name therefore never holds part of a record. The
stages are `owner-record.pending` and `attempt.pending`; no reader takes either
as evidence, whatever it holds, and the next publication replaces it. When the
publication of Active, Retiring or Retired fails, the record may still be in
place. That process then neither retires nor drains.

The journal stage `thermal-mutation.journal.pending` is the exception. It says
that a row was being published, so it counts as doubt and is handed back. Its
content is never read, so one without bytes is handed back like any other.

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
| Launch record files of one generation | 4096 launches | The process refuses to start before it records a launch. Admitted drains still publish. Setup replaces the generation. |
| Read-run files | For each generation, the first pair and the pairs since its last clean start | None. |
| Thermal journal | 1 MiB active tail and any number of sealed 1 MiB segments | None. Every start still reads all of it (below). |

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
   stays recovery-only (`Unclean::OwnerSeal`) when that fails. A seal that
   only failed to finish does not refuse the process, unless no run fits.
4. Record this process's read run.
5. Seal launches the same way while 64 drained ones are in record files. This
   process's own launch is never one of them.
6. Delete the read-run pairs of this generation's earlier processes that
   retired. A pair is deleted only when both files are complete and exact, the
   acquired file first; an acquired file without its retired one is kept.

Steps 5 and 6 are upkeep: a failure there changes nothing for this process.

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

Sealing one owner file took 77 ms. The thermal journal costs 15 ms for each
MiB (about 1600 changes) every time a start authenticates it.

### Exclusion

Records never decide which process is alive. The three handles are opened
with no sharing and stay held until the process ends, and the service control
manager runs one process of the Service.

- Two processes that start together: one opens `attempts\custody.lock` and
  the other fails there and exits. The same holds for the owner writer.
- A Stop that times out while its successor starts: the old process still
  holds the handles, so the successor cannot acquire. When the old process is
  then ended, its launch has no drain, and every later process is
  recovery-only.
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
than the ones above, which today's readers refuse.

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
of two processes, every unclean ending and the bound.
`NativeThermalHistoryTests.cs` reads the shared histories and retires a
restarted generation through retirement, the generation proof and managed
resolution. `owner_seal_tests.rs` and `sealed_launches_tests.rs` end a seal at
each of its steps, run 200 starts and check the bounds.
`owner_retirement_tests.rs` stops over every state of the journal and cuts each
step of each owner record. `NativeHandbackTests.UncleanEnds.cs` retires or
refuses real generations with every end of the table above, interrupts Setup
after each record it publishes, and shares its histories
(`native-unclean-ends-v1.json`) with the Rust readers.
`NativeSealedHistoryTests.cs` writes the shared sealed histories
(`native-owner-runs-v1.json`) with its own encoder and requires the same
references, commitments and proofs with and without the sealed files. `ReadLease::acquire` itself needs the installed origin and is
covered only by the private-root tests, which CI does not run.

## The Tray and the installed Session Agent

The C# Tray stays in %ProgramFiles%\OpenBlade and manages the Session Agent of
the active backend. WindowsNativeSelectedAgent (OpenBlade.NativeCustody) answers
which one that is, and ActiveSessionAgent (OpenBlade.Tray) is its only caller.
It runs with the signed-in user's token, reads only what the public root lets
Users read, takes no writer or custody lock, and writes nothing.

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
  and then the selected epoch's Agent. Both can be running after a backend
  change. When the selection is refused, an epoch's Agent is not signalled; the
  Tray traces the reason and still exits.
- About shows the package version and source revision from roles.bin for both
  components, because the native images carry no version resource. It shows
  Unavailable when the selection is refused.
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
| Any other preparation | Begin's own entries are finished: an entry that exists must hold exactly the bytes this package and request produce, and a missing one is written. It is published as Provisional and then retired. |

RetireNeverStarted is the retirement Setup already uses for recovery, with the
same Retired record, so an older build reads the store as before. Under the
writer and the attempt custody lock it first requires no submission.bin, no
Committed record, nothing in attempts but custody.lock, and no owner record that
names the epoch. The in-memory possibleNativeActivation flag only skips the
attempt; it never replaces this check.

Setup keeps the epoch fenced, restores neither the Service nor its
registrations, and reports that repair is needed when the payload outcome is
unknown, a kept entry is torn or different, there is any sign of a start, or a
record cannot be published. Custody accepts nothing new.

Each interruption leaves a state that an earlier rule already covers. Up to the
frontier it is one of Begin's own abandoned preparations, which stays fenced
(see [what a later Begin does with it](windows-native-origin-status.md)). From
the frontier on, the next Setup run finishes the publication and retires the
epoch. After Retired, the managed Service is admitted.

Setup reports "The previous version of OpenBlade was restored" with the reason
for the failure, or "Repair is needed". On the next run, a Retired selection is
history when Windows still runs the fixed managed Service: that Service is the
predecessor, so another failure restores it again.

Limits:

- A crash, unlike a failure, before the frontier leaves the fence. A later
  managed install does not lift it.
- A failed write of a held evidence file removes the file, so a full disk does
  not leave a torn one. A power loss can.
- A managed Service build without a native trust domain refuses every retained
  epoch, including a Retired one.

No production constructor selects this wrapper yet. The next integrated stage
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
