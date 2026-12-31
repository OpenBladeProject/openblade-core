# Native Windows origin and status integration

The managed Windows Service and Session Agent remain the default. The internal
`OpenBladeNativeStatusIntegration=true` Setup build also requires
`OpenBladeLocalDevDeployment=true`. It selects the original authenticated active
LocalDev package through the broker producer; it accepts no executable path or
signing key from the command line. No Stable trust root is established.

Setup publishes two native images and a minimal public verification projection
under a fresh `%ProgramData%\OpenBlade.NativeEpochs/<epoch>/app` namespace.
The root has protected SYSTEM/Administrators full control and Users read/execute.
The private OpenBlade machine-data parent, broker and token DACLs stay private.
An existing old NativeEpochs store denies automatic transition, including retired
history; its mappings and unresolved state are preserved. No relocation or
adoption is performed. Package v2 binds the projection digest and static-CRT
system-import closure; original signed package, full role digests and per-artifact
compiled identities are independently checked. Previous v1 mapping records remain
part of conflict detection when present in an explicitly admitted store.

Both native mains acquire their actual main module, compiled role record,
authenticated selected package, token/session and original process object before
Service dispatch or Agent monitor construction. The guarantee relies on trusted
privileged installer and SCM configuration writers maintaining non-reused protected
namespaces. Arbitrary malicious Administrator/SYSTEM replacement is outside that
TCB guarantee. No undocumented loaded image file-object API is assumed.

Committed boot needs no live Setup process. Provisional Service readiness retains
the original privileged Setup process bound by the epoch's startup-owner digest;
it grants no firmware admission. The only allowed live phase promotion is that
exact attempt becoming committed. Failed/unknown observations and delivered
relevant SCM callbacks latch loss. This does not detect transients that were never
reported or sampled. StartPending may omit its PID only while the independently
captured own-process origin is retained; readonly peers require Running/nonzero PID.

The installed Service exposes real metadata GetStatus and SubscribeStatus. The
separate `service-mailbox-observation-v1` composition connects ObserveState to the
existing serialized exact RZ09-0581 1532:02E0 usage1/2 paired 0D/82 getter. It
requires the original generation, exclusive read custody, known-empty native
owner history and authenticated managed transport handoff. Its compiled
capability is `service-mailbox-observation-v1`; it cannot claim metadata-only
capability or mutation authority. The default managed product and the separate
metadata-only composition remain valid.

Read evidence is distinct from IPC caller admission and write admission. The
getter requires neither Full adapter power nor a nonzero UI session. Ordinary
tray callers still pass the existing active-local-interactive IPC check. A
private, nonserialized fresh-read witness is checked before returning a fresh
ObserveState result. GetStatus/subscriptions carry retained presentation only;
they cannot mint that witness. Write capabilities remain absent and the existing
strong ConfirmedPerformance meaning for Agent/firmware consumers is unchanged.
Use no-live-sensors requests when validating fresh paired observation. Direct
completion across a low-power transition remains physically unvalidated.

The shared C#/Rust fixture covers Balanced, Performance, Silent, BatterySaver,
BatteryBalanced, their admitted manual forms, FixedMaximum and HyperBoost.
FixedMaximum and HyperBoost retain an unknown preset; only HyperBoost reports
its confirmed active flag. No fan target/RPM is inferred. Custom remains
incomplete until actual CPU/GPU 0D/87 getters exist. Unknown/channel-mismatched
responses retain poisoning/no-replay semantics. This bounded getter does not
replace the whole managed ObserveAsync power/controller/reconciliation path.

The status-only Agent monitor retains a separately verified SCM own-process,
autostart, LocalSystem, exactly quoted selected Service path and one original
limited-query+synchronize process object. It checks package/SCM/process identity,
the connected pipe PID/session before and after exchanges/events, and a duplicate
of that same pipe object during bounded idle checks. It never queries a System
token, elevates or implements firmware Authority. A Service process that ended
between the SCM's answer and its open (Windows error 87) makes the Service
unavailable, and one that ends while it is being identified retires the
generation. Both are tried again. Every other failed open or identification, a
wrong registration and another process are refusals. Only the performance
shortcut asks this Service for a fresh observation, through `observeState`, which
that Service answers with a readback of its own or refuses.

Firmware owner history lives in a private owner directory outside replaceable
epochs. Canonical append-only Reserved/Active/Retiring/Retired records bind the
predecessor, installation, artifact, original process and nonce. Exclusive custody
and flush/readback precede publication; partial records remain unresolved. Missing
managed handoff never becomes a first retirement certificate. A typed read lease
can hold a genuinely known-empty history without appending a synthetic Retired
record or obtaining write reservation. A failed or uncertain worker drain
quarantines custody on Drop. These are software contracts, not live native
ownership proof. Interrupted bootstrap repair is limited to the authenticated
never-selected root and empty owner directory before its original lock exists;
selected, partial and unknown history remain fenced.

Guarded shutdown retains cleanup proof after origin revocation. Metadata-only
composition writes its original status drain; the read composition requires
actual native worker/callback retirement and a distinct transport drain. Setup
binds it to the retained original Service process, independently refuses unresolved
firmware-owner history, then retires package selection. Enrollment replacement or
removal refuses active or inconsistent selection/history before changing private
trust. Metadata Retired and status drain are not firmware-drain certificates.
Enrollment replacement/removal retains managed and legacy exclusion plus native
custody proof throughout maintenance, refusing active signed ownership or an
unresolved transfer. First enrollment has a separate protected creation mutex
and positively unenrolled admission, so an unenrolled default Service may keep
running. It never stops that Service automatically.

## Managed upgrade prerequisite

An old, uninstrumented Service cannot be certified retrospectively. Before native
read cutover, a later authorized rollout must install and run a handoff-capable
managed build from an enrolled, signed standard LocalDev package.

No installable package contains such a build yet. Only a Service compiled with
`OpenBladeLocalDevDeployment=true` carries the LocalDev trust domain and broker
(`OPENBLADE_LOCAL_DEV_DEPLOYMENT` in `ServiceMailboxHandoff.cs`). `build/Publish.ps1`
passes that property only to Setup and the installer UI, and only on the
LocalDev channel. Its payload guard refuses `OpenBlade.Deployment.dll` and the broker in every
channel. The standard LocalDev package therefore installs a Service without
trust or handoff capability. A real LocalDev Service build needs Publish.ps1 to
pass the property to the Service and to the Guardian and Capture that carry its
references, and a reviewed LocalDev-channel exception to that guard, while
release channels keep refusing both assemblies.

The guard allows `OpenBlade.NativePackages.dll`, which holds the package readers and the
Release trust domain. Every build installs it. Every Service build that is not LocalDev
takes its trust from `ReleaseNativePackageTrust.Product`. As soon as the list of release
keys has a key, such a Service enrolls with the signed package that Setup kept, as
described under [The package that a release keeps](#the-package-that-a-release-keeps).

The list is empty today, so every such Service gets `RefusingNativePackageAuthenticator`. It never
enrolls a managed run, so a preserved build selection alone does not stop it,
but it still resolves every retained native epoch, managed transfer and legacy
history. History that needs authentication refuses. The Service then does not
take over the laptop: it runs only to
[say why](windows-native-package-epochs.md#a-managed-service-that-may-not-take-over).
When it is stopped it reports `SERVICE_STOPPED` with exit code 0, which Setup's
restart actions ignore. Besides the host's own startup-fault entry, it logs one
critical entry with the reason and the refusal's detail.
Apart from lock contention, below, exactly these admission failures fence the
same way: an `IOException` (including `NativeRecoveryException`), an
`InvalidDataException` (including a malformed base64 record field and, in a
LocalDev build, a malformed enrollment), an `UnauthorizedAccessException`, and,
in a LocalDev build, its own signature or manifest verification failure. Any
other exception fails startup without a fence, and SCM restarts the Service. A
release build installed on a PC with retained LocalDev native or transfer
history therefore keeps the laptop controls off for as long as that history is
there, even after a LocalDev build has resolved it. A history of LocalDev runs
alone does not stop it, as described under
[Two trust domains on one computer](#two-trust-domains-on-one-computer).

A sharing (Win32 error 32) or lock (33) violation, or an oplock break whose
holder did not acknowledge it within the open's short wait (742, below), is
not a fence, at any depth of the failure, including inside a
`NativeRecoveryException`. Startup retries
it for about six seconds, logging each wait, then logs one critical entry with
the held path and Win32 error and fails, so Setup's restart actions start the
Service again. Every admission open, whether a directory, a lock or a record,
is retried this way when the held entry itself, not a reparse target, passes
the same owner and DACL check as a successful open; no admission path treats
it as absent storage. For example:

- the native root's `writer.lock`, `owner\writer.lock` and each retained
  epoch's `attempts\custody.lock`;
- the handoff exclusion, `exclusion.lock`, for example while a stopping
  Service still owns it;
- the optional handoff storage: `%ProgramData%\OpenBlade`, its `writer.lock`,
  the `ManagedHandoff` child and that child's records and locks;
- the legacy `%ProgramData%\OpenBlade.ManagedHandoff` root, its
  `exclusion.lock` and its records;
- in a LocalDev build, the storage an enrolled run opens.

A held entry that fails that check, or whose descriptor cannot be read,
refuses as untrusted instead, naming the path, so its owner cannot turn a
refusal into a retry by holding it open. Optional storage that is missing or untrusted
(Win32 errors 2, 3 or 5, or an ownership, protection, creation or record
refusal) stays optional, even while another process holds it: startup
continues without it on the first attempt and creates nothing in it. Required
custody that is untrusted fences, held or not. Access denied (5) is never
retried, because it cannot be told apart from a DACL or ownership refusal.

A trusted entry that a standard user can open could be held by that user, so
admission avoids depending on such an open (#1022):

- Directory ancestors, including `C:\` and `%ProgramData%`, which grant Users
  read, are held with only `READ_CONTROL`, `READ_ATTRIBUTES` and `SYNCHRONIZE`.
  Such an open takes no part in share accounting, so no hold can refuse it. Only
  the innermost directory of each pin requests list access and denies delete
  sharing. No rename or delete protection is lost against untrusted
  principals. Once the innermost pin is open, nobody can rename or delete an
  ancestor: NTFS refuses to rename a directory while any handle below it is
  open, whatever that handle's access, and a directory with an open entry below
  it cannot be deleted. Before then, the checked ancestors grant `DELETE` and
  `DELETE_CHILD` to trusted principals only, and each open checks its final
  path. Install's own pin on `%ProgramData%` has no handle below it at first;
  Setup checks the ancestors again once the native root is pinned, including
  that each held ancestor still has its own path.
- The admission locks, `writer.lock`, `owner\writer.lock` and
  `exclusion.lock`, are created with a protected DACL that grants full control
  to SYSTEM and Administrators only, so a standard user cannot open them for
  data, hold them sharing nothing or lock a byte range. That does not stop an
  oplock: a principal that can list a lock's folder can open the lock for
  `FILE_READ_ATTRIBUTES` alone, whatever the lock's own DACL, and take an
  oplock through that handle. The native root is Users-listable, so
  `writer.lock` can be held that way. `owner\`, the handoff folders and each
  epoch's `attempts` folder are private (see the table below and #1041). Setup
  makes `attempts` with the private recipe in the same call that creates it. An
  epoch that an earlier build prepared keeps its Users-listable `attempts` and
  loads as before; nothing changes it, and the exposure ends with that epoch.
  Earlier builds created the native root's `writer.lock` with the root's inherited
  DACL, which grants Users read. Setup replaces exactly that inherited
  descriptor with the private one before it takes the lock. It opens the lock
  without data access, so no share mode refuses it, and with
  `FILE_COMPLETE_IF_OPLOCKED`, so the open does not wait for a user's oplock
  break. Its DACL write breaks a read and handle-caching oplock that a user
  took through an attribute-only or read open, and waits for it within the
  one-second publication bound; a holder that never acknowledges fails the
  move as contention (742) and leaves the legacy descriptor for the next run. A
  rerun leaves a private lock unchanged, and any other descriptor refuses and is
  preserved. A user's handle opened before the change keeps its access until it
  is closed; an oplock break it does not acknowledge makes a later
  `AcquireWriter` report contention instead of waiting (see below).
  `owner\writer.lock` inherits the private owner directory's DACL, so existing
  ones are not changed.

No admission open waits without a bound for an oplock break (#1028). A
standard user who can open an entry can take a batch oplock on a file, or a
read and handle-caching oplock on a directory it holds sharing nothing, and
never acknowledge the break; an open that waited for it would wait with no
bound. Every existing-entry open in C# (`WindowsNativeEpochFiles.OpenChecked`,
its held-entry probe and Publish's cleanup open of its unpublished file) and in
Rust (`windows_protected_path::open_relative`, which every native package,
owner and store open uses) passes `FILE_COMPLETE_IF_OPLOCKED`. The exceptions
are opens that meet no holder's oplock or do not wait for one:
`CreateNew` publications and directory creation, which make a new entry;
`File.Exists` and `Directory.Exists` existence probes, which request
attributes only; directory enumerations, which follow a successful
share-accounted pin of the same directory; and Publish's rename and cleanup
delete by handle, which are bounded separately (see below), as the native
Service's renames and deletes of its sealed files are (`held_file`). With the
flag:

- an open that conflicts with the holder's share mode fails at once as a
  sharing violation (32);
- an open that only starts a break succeeds with
  `STATUS_OPLOCK_BREAK_IN_PROGRESS`. A handle whose requested rights are all
  descriptor and attribute rights, such as an ancestor pin, the held-entry
  probe or Setup's `writer.lock` migration, keeps working; each side decides
  this from the actual requested access mask. Any other handle would wait at
  its first read or delete, so the open waits at most 250 ms for the holder
  to acknowledge, through `FSCTL_OPLOCK_BREAK_NOTIFY` on a separate
  asynchronous attribute-only probe of the same file, cancelled at the bound.
  An indexer, backup or antivirus holder acknowledges well within that, and
  the open keeps its handle. Otherwise the open checks the entry's owner and
  DACL through its handle, closes it and reports
  `ERROR_OPLOCK_BREAK_IN_PROGRESS` (742).

Admission treats 742 like 32 and 33: trusted contention is retried within
the six-second bound and then fails without a fence; an untrusted held entry
fences on the first attempt, naming the path. The Rust native Service and
Session Agent fail their admission at once on any of them; SCM restarts the
Service. Each of these is covered on private fixtures with real oplocks, both
acknowledged promptly and never acknowledged.

### The package that a release keeps

This applies to a build that is not LocalDev and that has a release key. Without a key
Setup does not open the started file, copies nothing and creates nothing.

After Setup has stopped the old Service and put the new files in place, and before it
starts the new Service, it keeps the signed package (`SetupReleasePackage`):

1. The graphical installer names the file that the user started: `--bundle-path` with
   Burn's `WixBundleSourceProcessPath`. That file is in a folder the user can change, so
   Setup copies it into the handoff store as `incoming-installer.tmp` and reads only the
   copy. Nothing else can open the copy, and Windows deletes it when Setup closes it.
2. Setup checks the signature and the hash, and that the installed Service is the one in
   the package.
3. It writes the package to `build-<sha256>` and selects it in `build-current.bin`. A
   release is known by its manifest, because one manifest can have several valid
   signatures. A folder that is incomplete or damaged is written again, also when its
   marker (`verified.bin`) cannot be read. A folder whose marker names another manifest
   is never replaced. A damaged `build-current.bin` selects nothing and is replaced.
4. It removes kept packages that nothing names: not the new or the previous selection,
   not the last run, and no transfer. Each package is about 100 MB.

The managed Service then enrolls with the selected package. If Setup puts the previous
version back, it selects the previous package again first. When there was none, or the
selection was damaged, it removes the selection, and that version runs without an
enrollment as it did before.

Nothing here is needed to run OpenBlade. No trailer, a damaged one, an unknown key, a
full disk or a locked store only leaves a line in the setup log. The Service then runs
without an enrollment, and a native version cannot take over from it yet.

Repair and uninstall run from Burn's cached copy, which has neither the payloads nor the
trailer. Repair therefore finds nothing to keep and leaves the selection as it is. The
kept package still matches the repaired files. If the first install could not keep the
package, run the downloaded installer again. Uninstall does not get the path and leaves
the kept package with the other machine data.

### Two trust domains on one computer

A developer's computer can run LocalDev builds and releases in turn. They share the
handoff store, and a history with runs of both trust domains stops every Service. So
before a Service preserves a package or records a run, it compares its own domain with
the one of the kept history (`ManagedMailboxHistory.RequireDomain`). When they differ,
it writes nothing, logs both names and runs without an enrollment, at every start. Setup
asks the same before it copies its package, and then keeps none.

The build of the first domain finds its records unchanged and enrolls again. A native
version cannot take over from a build of the second one. That needs a computer without
the other history: uninstall and remove the saved settings.

A history that cannot be read is not taken for an empty one. The Service does not take
over the laptop then, as before.

### Reading past a user's lock

A user who can read a file can also lock a byte range of it exclusively. No
share mode refuses that, and every `ReadFile` of another handle that touches the
range then fails with `ERROR_LOCK_VIOLATION` (33), never the open. A lock can
also wait for another one and be granted when that one goes, so a user could
have one ready for the next start.

NTFS applies these locks to `ReadFile` and `WriteFile`, not to a mapped view. So
when a read of a held file fails with 33, custody reads the same handle through
a read-only view instead (`windows_protected_path::Unlocked` in Rust,
`NativeEpochStream` in C#). It gets the file's own bytes at once: nothing waits,
nothing is tried again, and no other error is passed over. Every check of the
bytes, the identity, the owner and the DACL stays as it was. The handle denies
writers, so the bytes cannot change between two reads. A lock on a record, a
package file or an image therefore delays neither a start nor a running process.

The files of a Razer driver package (`driver_trust::package`) are read the same
way, since every user may read them too. So is OpenBlade's own hash of them
when the package is verified. Two things can still refuse the driver:

- Windows' own signature and catalog check cannot read past a lock, so a lock
  that is there when the package is verified refuses it. A verified package is
  trusted for a minute and then verified again. A refused one is not
  remembered: the next use verifies it again.
- A user can open one of these files sharing nothing. OpenBlade's own open then
  fails (32) for as long as that handle is open.

Machine data, `%ProgramData%\OpenBlade`, needs neither these reads nor the
bounded renames of `held_file`. Setup gives it to SYSTEM and Administrators
alone, what is in it inherits that, and native custody checks the folder before
it opens a store there. A standard user can neither list these folders nor open
a file in them, so no user can lock one or take an oplock on it. This
covers the user settings, the cooling pad state and the Fan Stop guardian
store. The native root, `%ProgramData%\OpenBlade.NativeEpochs`, is the one that
users may list.

### What a user's hold on a record does to a running process

The native Service and Agent verify their package again and again, and a failed
verification denies native control until the process restarts. So they keep what
they read open from the start: nobody can then open one of these files sharing
nothing, and there is no later open that an oplock could hold up.

- `current.bin` and the newest `selection-*` record stay open. Each verification
  asks which file the name leads to, with an open for attributes only that no
  holder can refuse or delay, and reads the held file again. On a committed
  epoch, another file under the name, a newer record or a missing one is
  refused, even with equal bytes. On a provisional epoch the Service opens the
  file that has the name now, and refuses it unless its bytes are the ones it
  started with or Setup's commit of the same epoch.
- `managed-handoff.bin` and `Committed.bin` stay open from the first time each
  was opened and its owner and DACL were accepted. A Service that started on
  the provisional epoch opens `Committed.bin` when it first sees Setup's commit.
- Setup's commit of a provisional epoch publishes new records while the Service
  runs. Those have to be opened, and somebody, Setup included, can hold one at
  that moment. The Service then stays on the provisional epoch it verified last.
  A provisional epoch admits no hardware write. The Service also waits when it
  sees the commit before Setup has published all of it. All of these waits
  together end four seconds after the first one began (`PROMOTION_BUDGET`). A
  verification after that denies the process if a record is still held or the
  commit is still incomplete. A committed epoch has no next record, so it does
  not wait.
- Setup ends right after its commit, and a provisional epoch whose Setup is gone
  is denied. While a record is held, the Service cannot see whether Setup has
  committed, so only then does it not ask whether Setup still runs. The next
  verification that can read the records follows the commit or denies.

### Store presence

ProgramData lets any user create a folder, file or junction named
`OpenBlade.NativeEpochs`. One check, `WindowsNativeEpochFiles.ObserveStore`,
decides what that entry is for the managed Service's admission, enrollment
maintenance, Setup and the Tray. It opens the entry itself, never a junction's
target, for its descriptor only:

| Result | Entry | Managed Service, enrollment and Setup's selection | Native install | Tray |
| --- | --- | --- | --- | --- |
| Absent | explicitly not found | no native history | creates the store | managed Agent |
| Foreign | readable owner other than SYSTEM, Administrators or TrustedInstaller | no native history | refuses and names the entry | managed Agent, unless the Service runs from it |
| DeletePending | was deleted, and a program still holds it open | the Service fails its start and Windows starts it again; the others refuse and name the entry | refuses and names the entry | managed Agent, unless the Service runs from it |
| Unreadable | exists, but its owner cannot be read | every store check applies, so they refuse | every store check applies, so it refuses | managed Agent, unless the Service runs from it |
| Present | everything else | every store check applies | every store check applies | every store check applies |

Setup creates the store owned by Administrators in one call, and a standard user
cannot assign a trusted owner, so a foreign entry holds no history. It is never
adopted, repaired or removed. A trusted-owned store with a wrong DACL is Present
and keeps its fence, because its hardware-write history is real.

The Tray can accept an unreadable entry because Setup lets Users read the store
it creates, and only administrators can point the Service into it. An entry that
its owner hides from other users therefore does not stop the managed Agent. A
Setup without native support uses the Tray's rule and refuses when the installed
Service runs from the store. It also refuses an install when the store is
DeletePending or its `current.bin` keeps the managed Service from starting (see
[an ordinary Setup over a native version](windows-native-package-epochs.md#an-ordinary-setup-over-a-native-version)).

The owner of an entry can deny everyone, SYSTEM included, the right to read its
descriptor. For that case only, the managed Service's admission reads the owner
again (`NativeStoreDeniedOwner`): as LocalSystem, after an access-denied result,
on a duplicate of its token that has `SeBackupPrivilege` enabled. A trusted
owner makes the entry Present and an untrusted one Foreign. One thread
impersonates that token for the one open and is reverted in every path; the
process token never changes. The open asks for `READ_CONTROL` and attributes,
so it cannot read store content. If the privilege is not held or the read
fails, the entry stays Unreadable. Setup and enrollment maintenance do not use
it, so they refuse such an entry until an administrator removes it. No test runs as LocalSystem, so the
read with the real privilege is unproven.

An entry that was deleted while a program keeps it open is DeletePending until
that handle closes; then it is Absent. Only the NT status tells it apart from an
access refusal, because Win32 reports both as error 5. The managed Service
treats it as contention: it waits about six seconds and then fails its start, so
the recovery actions start it again. It is not admitted before the entry is
gone, because the entry can be a store with history.

A trusted-owned folder that its DACL lets a user rename into place is still
Present and fences the managed Service. An administrator who takes ownership of the real store
with a user account makes it Foreign, which drops its fence.

### Admission opens and who can hold them

R = read data (`GENERIC_READ` or `FILE_GENERIC_READ`), L = list and
`READ_CONTROL`, A = attribute-only (`READ_CONTROL`, `READ_ATTRIBUTES`,
`SYNCHRONIZE`). Share is the open's own share mode. "Users" says which holds a
standard user can take on the entry today: "yes" means it can open the entry
for data, so all three holds; "oplock" means it can open the entry only for
its attributes, which its list access to the entry's folder grants whatever
the entry's own DACL, so it can take an oplock and never acknowledge the break
(742) but cannot hold the entry sharing nothing or lock a byte range; "no"
means neither, because the entry's folder is private too. A byte-range lock refuses no
open. The handle that has it refuses an open that shares nothing, as any handle
that reads data does (see
[Reading past a user's lock](#reading-past-a-users-lock)).

| Entry | Opened by | Access, share | Users |
| --- | --- | --- | --- |
| `C:\`, `%ProgramData%` (and fixture ancestors) | all | A, all | yes; no effect |
| `OpenBlade.NativeEpochs` presence check | MS, SE, Tray | A, all | yes; no effect |
| `OpenBlade.NativeEpochs` root | MS, SE, NS, NA | L, read+write (Rust R) | yes |
| `root.bin`, the `selection-*` frontier | MS, SE, NS, NA | R, read | yes |
| `current.bin` | MS, SE, NS, NA | R, read+delete | yes |
| `<epoch>`, `<epoch>\app` | MS, SE, NS, NA | L, read+write (Rust R) | yes |
| `<epoch>\{phase,origin,package,release,verification,roles}` records | MS, SE, NS, NA | R, read | yes |
| `<epoch>.reserved` | MS, SE | R, read | yes |
| `<epoch>\package.exe` | MS, SE, NS, NA | R, read | yes |
| `<epoch>\app\OpenBlade.Service.exe` | MS, SE, NS, NA | R, read | yes |
| `<epoch>\app\OpenBlade.SessionAgent.exe` | MS, SE, NS, NA; executed by the sign-in task | R, read | yes, and must stay so |
| `<epoch>\{startup-owner,startup-policy,submission,managed-handoff,preparation}.bin` | MS, SE, NS | R, read | yes |
| `<epoch>\attempts` and its launch, drain, exit and sealed-launch records | MS, SE, NS | L, read+write (directory) / R, read (records); NS also renames its records and deletes sealed ones, waiting one second at most for a holder, and three seconds in all for a record or for each fold at a start | no (private); yes in an epoch of an earlier build |
| `<epoch>\attempts\custody.lock` | MS, SE, NS | R, none | no (private); oplock in an epoch of an earlier build |
| `writer.lock` | MS, SE | R, none | oplock (private DACL, listable folder); yes while legacy, until Setup migrates it |
| `owner\` and its records and `writer.lock` | MS, SE, NS | L / R | no (private) |
| `%ProgramData%\OpenBlade\ManagedHandoff` records and locks | MS, SE | R | no (private) |
| legacy `%ProgramData%\OpenBlade.ManagedHandoff` | MS, SE | R | its original descriptors |

MS = managed Service (LocalSystem, startup admission, retried for about six
seconds); SE = Setup (elevated; a held lock fails the operation); NS = native
Rust Service (LocalSystem, `read_package` at origin acquisition); NA = native
Session Agent (the signed-in user, `read_installed_package` at origin
acquisition and per Service generation). Both keep the records they read open.
Each later `require_current` reads the held selection records again and opens
no record that it holds, only the ones of a commit that Setup publishes (see
[above](#what-a-users-hold-on-a-record-does-to-a-running-process)). The
per-user battery report store under
`%LOCALAPPDATA%` is outside custody; only its own user can hold it. While
Setup's Begin runs, it holds `verification.bin`, `release.json`,
`release.sig`, `roles.bin`, `package.exe` and the `app` images from their
creation, so a user can read them then but cannot hold them sharing nothing
(#1062).

### What a standard user can still delay

Every "yes" row above is still Users-readable, because the native Session
Agent verifies its package by reading them as the signed-in user. A standard
user who holds one of them sharing nothing, or with an oplock, makes the managed
Service retry and then fail within its bound, and makes the native Service or
Agent fail its admission at once; SCM then restarts the Service. A process on a
committed epoch is no longer exposed. A Service that waits for Setup's commit is
exposed only while the commit is published, and only to a hold that outlasts
its four seconds (see
[above](#what-a-users-hold-on-a-record-does-to-a-running-process)). No admission
open waits without a bound any more, and starting without a record that cannot
be opened would admit custody on evidence nobody checked, so that stays fatal.

The root's `writer.lock` has the same bounded effect through an oplock alone:
`AcquireWriter` reports 742 after its 250 ms wait, the managed Service retries
for about six seconds and then fails, and Setup fails the operation (#1041). It
stays where it is for now, because moving it closes nothing while the same user
can hold the root or `root.bin` with the same effect. It cannot leave the root,
which must stay listable because the Agent enumerates the selection frontier
there. It is also the lock that every managed build, including one Setup rolls
back to, takes for Setup/Service mutual exclusion and expects in the root's
exact entry checks, so a new location would have to be taken together with the
old one, which keeps the exposure. It is to be revisited with the
private-records layout at the cutover (#1014).

The entries of `<epoch>\attempts` had a worse effect. The native Service opens
or renames them at every start and Stop, so one oplock could hold up both. Its
renames and deletes now wait one second at most for a holder (`held_file`), and
a held stage sends a record through the second one. Only the two Services and
Setup open that folder, never the Agent, so Setup also makes it private. A user
can still open the folder itself for its attributes, but an oplock on it holds
up nothing in it (`NobodyElseCanHoldAnEntryOfThePrivateAttemptsFolder`). An
epoch of an earlier build keeps its listable folder until it is replaced.

This bounded failure is an accepted known limit for now. Removing it needs
the records and the public root to become unreadable by Users, and that is
not enough on its own, because the Agent image cannot become private: the
sign-in task, a Windows Error Reporting restart and a Restart Manager launch
all run `<epoch>\app\OpenBlade.SessionAgent.exe` as the user, which needs
read and execute access to it, and both Services and Setup hash that image
during admission. Two layouts would close it:

- two copies: Setup also writes a Users-executable launch copy of the Agent
  outside the verified epoch, the epoch copy becomes private, and admission
  hashes only the private copy;
- no hashing at admission: the Services stop reading the Agent image when
  they admit custody, and the Agent's verification moves elsewhere.

Either changes the epoch recipe, the sign-in task path and the Agent's trust
bootstrap, and needs a journaled ACL migration for existing stores, with a
brokered or private read of the records the Agent reads today. The epoch
layout stays unchanged until native packaging and the cutover, where this is
to be revisited. Legacy handoff storage keeps its original descriptors.

Setup's publication of a record does not wait without a bound either (#1036).
Publish renames its verified `receipt-*.tmp` over the destination by handle
with `FileRenameInfoEx`, which has no counterpart to
`FILE_COMPLETE_IF_OPLOCKED`: it breaks a batch or handle-caching oplock on
the file or on a replaced destination such as `current.bin`, and waits until
the holder acknowledges. A standard user can take such an oplock through a
handle opened for attributes only, which its read access to a public record,
or its list access to the folder, grants, and which no share mode refuses, so
Publish's own handles cannot keep the holder out. The rename therefore runs
on its own thread, and one still waiting after one second is cancelled with
`CancelSynchronousIo`. A cancelled rename has not happened: the file is still
at its unpublished name, which its final path confirms, and the destination
is unchanged. Publish then fails with `ERROR_OPLOCK_BREAK_IN_PROGRESS` (742),
which is contention. Publish's cleanup marks its unpublished file deleted by
handle under the same bound; when that is cancelled, or the holder shares no
delete, the file is kept, as a power loss would keep it. A rename, delete or
DACL write that does not return within five seconds of its cancellation is
reported as having an unknown outcome, since it may still complete: Publish
leaves its file as it is, and a writer lock Setup was moving is either
private or still legacy, which a rerun moves. A read and handle-caching oplock on the folder itself does
not hold up adding or replacing a record. These are covered on private
fixtures with real attribute-only and reader oplocks, never acknowledged and
promptly acknowledged.

A kept file never lands in a record folder (#1041). Admission refuses any
name it does not know there, so a file staged beside its record, which a user
who can list the folder can hold, used to fence admission until someone
removed it by hand, with "Unknown or unmatched native namespace evidence was
preserved" or, on a first install, "Owner initialization requires a
never-selected native bootstrap". The product root's records are now staged
in `%ProgramData%\OpenBlade\NativeStaging`, inside Setup's
installer-protected machine-data folder, on the root's volume and outside the
root, so builds that check the root's exact entries never see it:

- The staging directory has the private recipe Setup gives its machine-data
  folder: protected, full control to SYSTEM and Administrators only. Publish
  creates it when it is absent (a first install also creates the machine-data
  folder with that recipe before it publishes `root.bin`), and every
  publication checks its exact owner, DACL, path and volume through a pin that
  denies delete sharing, so a directory anyone else made or widened is
  refused. A standard user cannot list it, so it cannot open, and so cannot
  hold, a file staged there.
- A file staged there first inherits that private DACL. Just before the
  rename, Publish writes through its handle the DACL a file created in the
  record's folder inherits (`InheritedFileDacl`), under the same one-second
  bound, and reads it back, so a record is never in place with the wrong DACL.
  A private custody record keeps its own explicit recipe.
- The rename by handle then moves the file into place in one step. A user who
  learns the file's random name, for example from a change notification, can
  open it by path once it has its record's DACL and hold it, and wins that
  race reliably. The rename then fails as contention and the file stays in
  staging, not in the record folder.

Staging keeps a held file out of the record folder; it does not make the
publication succeed. A held publication still fails a native epoch
transaction (`WindowsNativeEpochTransaction.Begin`) with bounded contention
(742), and the transaction leaves its preparation behind.

Begin's own evidence files cannot be held that way (#1062). It writes
`verification.bin`, `release.json`, `release.sig`, `roles.bin`, `package.exe`
and the two `app` images in place, and keeps a handle on each from the moment
it creates the file until the transaction ends: the writer shares read, a
checked read handle opens before the writer closes, and the handle
`RetainEvidence` keeps opens before that one closes. Each open makes the same
owner, DACL, path, link and reparse checks as before, and `RetainEvidence`
checks the kept handles again instead of reopening the files by name. A user
can still read these files while Begin runs, but cannot open one sharing
nothing.

The published records `RetainEvidence` keeps (`package.bin`,
`startup-owner.bin`, `origin.bin`) are opened right after their publication,
and the `app` folder is pinned right after it is created, all before the
frontier write. `RetainEvidence` runs after the frontier write and opens
nothing by name, so a hold on an evidence file or on a record it keeps can no
longer fail Begin once the frontier exists. A hold on `current.bin` still
can. Begin reads `current.bin` back by name right after publishing it, so a
user who holds it sharing nothing at that moment fails Begin after the
selection, and every retry needs explicit recovery. That is the same kind of
failure as the held readable records in
[What a standard user can still delay](#what-a-standard-user-can-still-delay).
Closing it would need `Publish` to return a handle on the published file.

A user can still make Begin fail before its frontier write:

- by holding the epoch or `app` folder when Begin creates it;
- by holding one of the kept records between its publication and Begin's
  open of it. The gap is short, but a holder that keeps retrying wins it
  nearly every time;
- by holding any publication (`package.bin`, `startup-owner.bin`,
  `startup-policy.bin`, `origin.bin`, `Provisional.bin`) as bounded
  contention.

Only the first of these, and a held `package.bin` publication, leave a
preparation that stopped before `package.bin`.

Setup moves an abandoned preparation out of a store that never selected anything
before it begins (see
[an abandoned preparation](windows-native-package-epochs.md#an-abandoned-preparation)).
What Begin itself does with one that is still there depends on where it stopped:

- Before its frontier write, on a first install with a package that needs no
  mailbox handoff: if the folder holds only what Begin writes, in Begin's
  order up to at least `package.bin`, and every file matches the incoming
  package byte for byte (records name that epoch, ordinal 1 and no
  predecessor), a later Begin and Setup's preflight pass it. The folder and its
  reservation are kept as they are; nothing selects or reads them as
  authority, because they have no frontier and no selection. So a retry after
  a hold that came once `package.bin` was published now succeeds. Anything
  else still refuses with `UnknownBootstrapHistory` until explicit recovery:
  a different package, an unknown or partial file, a reservation without its
  folder, or a preparation that stopped before `package.bin`, since nothing
  in it names the package. That includes a hold on the epoch or `app` folder
  when Begin creates it and a held `package.bin` publication.
- Before its frontier write, on an upgrade: unchanged, a later Begin succeeds
  and leaves the abandoned folder in the root.
- With the mailbox handoff: unchanged, still fenced ("Native preparation has
  no positive origin intent." or "Unknown or unmatched native preparation
  remains fenced."). The managed custody authenticates every retained
  generation and its resolution proofs commit to that set, and a handoff
  preparation's origin intent can bind a managed transfer request, so passing
  it needs the managed recovery path, not Begin.
- At or after its frontier write: unchanged, every later Begin requires
  explicit recovery. Setup's next run does that when nothing was started.

A kept folder still counts for the managed custody (`ManagedMailboxNativeCustody`),
which fences on any unretired preparation, as it already did for a folder an
upgrade left behind. A managed-to-native install that fails before native
startup closes its own epoch before Setup restores the managed Service, so that
Service is admitted. A crash instead of a failure keeps the fence. See
[Failure before native startup](windows-native-package-epochs.md#failure-before-native-startup).

A file kept in the staging directory has the staging directory's private
DACL, or its record's if it was held after the DACL write. It is never read
as evidence, and the next publication uses a new name. Setup's uninstall with
saved-data removal deletes it with the machine-data folder. Stores whose
folders standard users cannot list, such as the handoff storage, still stage
beside their records, and so does LocalDev trust enrollment
(`WindowsNativeTrustLifecycle`), whose private lock record lives under Program
Files. A `receipt-*.tmp` that an earlier build left in the native root still
fences admission until it is removed by hand.

Setup's native epoch admission and LocalDev enrollment changes take the same
custody without this retry. A held lock fails the operation; after Setup has
changed a native predecessor, it then requires explicit native recovery
(`PreStartTransitionInterrupted`) instead of replaying the transition.

During a managed upgrade the LocalDev Service authenticates the broker's original signed package,
verifies its actual resolved Service dependency closure and loaded module IDs,
and preserves the original package/signature/enrollment binding in protected
`%ProgramData%\OpenBlade\ManagedHandoff` storage under the installer-protected
namespace before broker staging disappears. A new authenticated run revalidates
its current enrollment. Legacy storage remains unchanged in its old namespace. Self-reported hashes, copied markers,
SCM Stopped and process exit cannot replace this prerequisite. Without enrollment,
ordinary managed operation continues but cannot issue a transferable receipt.

One shared scope reserves before actual CreateFile/native submission and follows
control/battery, fan-RPM, retained lighting/keyboard and matrix workers, handles,
deferred disposal and late callbacks. After producers and guarded cleanup finish,
remaining legitimate owner close runs before final admission sealing. Its actual
retirement task is separate from bounded disposal waiting and stays rooted on
timeout or failure. Shutdown waits within the caller's remaining budget for that
task and successful terminal resources.
Full external Fan Stop Guardian exclusion is checked independently. Fault,
timeout or unknown guardian custody prevents the protected create-once receipt.
Stored/uncertain firmware settings alone do not prevent a transport-only receipt;
that receipt makes no claim of Automatic fans, Normal keyboard or write authority.

Setup retains the actual original process before requesting stop, authenticates
its signed managed build, and requires a bounded cancellable monotonic wait for
that original's exit plus its protected receipt. Installed-tree pins are released only then, permitting activation.
StagePayload -> PrepareService/stop -> StopAgent -> Activate ordering is preserved.
Before startup submission, Begin records original custody, policy and origin,
then binds the exact receipt/request/package through immutable per-request intent
to one epoch. Partial mapping/terminal publication can finish only for those same
bytes under authenticated custody. The native read factory retains exclusive
transfer through worker and native callback retirement. Positive terminal
resolution permits a new authenticated managed run, new original process and
new request/receipt. Unknown history, receipt reuse and ambiguous submission
remain fenced. Intact ffc legacy mappings use a separately pinned historical
exit-contract proof; they are never remapped.

A valid-origin attempt that never acquired a reader can keep diagnostic GetStatus
and subscriptions. It certifies only its own transport work on stop. Read
revocation remains sticky while independent origin permits metadata; real origin
loss remains fatal. Both caller projections retain last confirmed thermal
presentation for five monotonic seconds from getter completion, using current
metadata and no fresh-read or write authority. At expiry those values become
unavailable. See [mailbox corrections](windows-rust-mailbox-corrections.md).

Offline tests use pure algorithms, inert native-operation adapters and private
current-token filesystem fixtures. Native launch, standard-user access, SCM,
process/token/pipe semantics and native kernel behavior remain compiled-only
controlled gates. Full 51 Service requests, 17 Agent forms, background lifecycle,
model/backend parity, default packaging and cutover remain subsequent work.
Specifically unfinished are Custom 0D/87, adapter/power suppliers, thermal writes,
automation/recovery, configuration/profiles/durable journals, other models and
optional driver/audio/display/lighting/input/CPU backends. Linux, macOS and SwiftUI
remain deferred. No installed role, process/token/pipe/SCM/task probe, hardware,
VM or sleep/resume validation was executed in this stage. Held compiled bytes and
injected tests are offline evidence; default native cutover remains blocked.
