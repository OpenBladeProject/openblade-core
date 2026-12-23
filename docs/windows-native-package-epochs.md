# Windows native package and installation commitments

This layer authenticates a native package and publishes its installation epoch.
It does not prove which executable a process loaded, issue native ownership,
certify worker drain, activate the native backend, or replace the C# product.
It changes neither Contracts nor IPC. Windows is the only target in scope.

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
finishes and retires an epoch that never started.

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
- Launch the guardian from the held image and admit the Service's guardian
  client.

## The Tray and the installed Session Agent

The C# Tray stays in %ProgramFiles%\OpenBlade and manages the Session Agent of
the active backend. WindowsNativeSelectedAgent (OpenBlade.NativeCustody) answers
which one that is, and ActiveSessionAgent (OpenBlade.Tray) is its only caller.
The local-development deployment client links that file, so it expects the Agent
the Tray starts (see [the deployment broker](unattended-deployment-broker.md)).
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
  and then the selected epoch's Agent. Either can be running after a backend
  change, and the [sign-in lease](windows-native-agent-sign-in-lease.md) keeps
  them from running together. When the selection is refused, an epoch's Agent is not signalled; the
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
  refuses. The installed files and the epoch are unchanged by then. A first
  native install brings the managed version back. After a native version, and in
  every uninstall, the Service stays registered but stopped, and the sign-in
  tasks and shortcuts stay removed. An update, a repair and a return to the
  managed version have also removed the uninstall entry. Windows starts the
  Service again at the next restart. Running Setup again restores the rest, but
  only if the reservation was archived.

A restart of the computer ends a guardian that stays, but keeps a pending
reservation. Only the Service process that wrote the reservation archives it.
After that process has ended, the refusal does not clear by itself: the
reservation has to be resolved by hand first.

Setup asks again before it moves the payload folders, configures the Service for
the version it installs, or removes files or data. It does not ask before it
starts the previous Service again after a refusal.

### An ordinary Setup over a native version

Only a Setup built with native support opens the store, so only that Setup can
stop a native Service and retire its epoch. Any other Setup asks one question
before its first change: when the store exists, does the installed Service run an
image inside it? RunsFromStore gives the answer from the path alone. Setup puts
native images nowhere else, and the Tray applies the same rule.

| Installed Service | Ordinary Setup |
| --- | --- |
| None, or no store on the computer | As before. The service configuration is not read. |
| Outside the store | As before. Every published release registers `"%ProgramFiles%\OpenBlade\OpenBlade.Service.exe"`, LocalSystem, automatic start. A service that was reconfigured by hand is still replaced. |
| Inside the store, running or stopped | Install and uninstall stop, say that this installer cannot replace or remove the installed version, and name the installer that can. |
| Its configuration cannot be read, and a store exists | Setup stops before any change, says that it could not read the service's settings, and asks for a restart. The Windows error follows the message. |

Uninstall refuses too. Removing the Service and the program files succeeds, but
the epoch stays Committed and every managed Service is then refused, so the
reported success would leave no version that can be installed except a native
one. The native version's own installer or its entry in Windows Installed apps
removes it and retires the epoch. The uninstall refusal names only that
installer, because its reader may have come from Installed apps.

The install refusal also names the way back: remove the installed version in
Windows Installed apps, then run this installer. That works when this
installer's managed Service trusts the signature of the native version. A
release build trusts none yet, so its Service does not start after a
local-development native version, removed or not.

RunsFromStore looks for the store anywhere in the command line, not only in the
image path. The Tray starts no Agent for a command that names the store in an
argument either, and Setup must not disagree with it.

The refusal comes after the check that ignores a superseded bundle's uninstall.
Burn runs that uninstall after a native bundle replaced a managed one, and it
must still succeed.

Setups that were released before this check do not have it. Their install points
the Service at the managed version and fails; their uninstall removes the
Service. A native Setup recovers from both.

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

`NativeGuardianRehearsalTests` does the same for packages with the Fan Stop
guardian, which it admits for each test: every change between two roles, three
roles and the managed version, an upgrade that ends at each of its writes, every
refusal above, and what an uninstall keeps. One test holds production to refusing
such a package. An uninstall keeps every epoch with its images. The guardian's
history is in the saved data and goes only when that is removed.

The tests need `-p:OpenBladeNativePackageTests=true`, which the solution build
does not set. `build/Test-NativeSetupLifecycle.ps1` builds and runs them. CI
runs it after the solution tests, and after the Setup tests when a change
selects those.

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
the frontier on, the next run of the native installer closes the epoch when
nothing started from it:

- A package without a mailbox handoff finishes the publication, retires the
  epoch in PrepareServiceForInstallAsync and continues the install.
- A mailbox package takes over only from a running managed Service, which the
  open epoch keeps from starting. When Windows does not run the Service, that
  run retires the epoch with RetireNeverStarted, before the handoff capture, and
  stops. It does not start or restore the managed Service. Install the previous
  version, then run the native installer again. An epoch with any sign of a
  start keeps the handoff capture's refusal and is not changed.

After Retired, the managed Service is admitted. The previous installer is a
managed Setup that never opens the native store, so it repairs the installation
only after the epoch is Retired.

What Setup reports:

| Message | State |
| --- | --- |
| "The previous version of OpenBlade was restored" | The managed Service runs and passed its health check, or it is "left stopped, as it was before". |
| "Repair is needed" | The previous files are back and the epoch is open. The Service is stopped, and the startup entries and shortcuts are not restored. Run the native installer again. |
| "Setup closed the records of an install that did not finish" | A mailbox package's later run retired the epoch. Run the previous version's installer, then the native one. |

On the next run, a Retired selection is history when Windows still runs the
fixed managed Service: that Service is the predecessor, so another failure
restores it again.

Limits. Nothing closes the first two states today. On a first native install
Setup opens the store before it changes anything and refuses as described here.
After an earlier native generation it can still open the store, but the
abandoned folder fences the managed Service in the same way.

- A torn preparation: Begin failed before the frontier, and an entry it left
  holds different bytes than this package and request produce. The run reports
  "Repair is needed", but the same installer then refuses to run again ("Incoming
  package cannot renew retained mailbox preparation history." for a package
  without a mailbox handoff), and uninstall is refused too. The managed Service
  stays fenced. A failed write of a held evidence file removes the file, so a
  full disk does not cause this. A power loss can.
- A crash or power loss, not a failure, before the frontier. No message is
  shown. The managed Service is fenced and uninstall is refused, whichever entry
  was the last one. When that was release.sig or an earlier one, installing is
  refused too. From package.bin on, a package without a mailbox handoff can
  install again, but the abandoned folder still fences the managed Service after
  that run is closed. A mailbox package cannot, because it needs that Service
  running.
- An entry that was deleted while its creator keeps it open fences the managed
  Service until the handle closes and the Service is started again (see
  [store presence](windows-native-origin-status.md)).
- A staging, rollback or failed folder that Setup could not delete stops every
  later Setup run until it is inspected and removed.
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
