# Building a native package

`build/Publish-NativePackage.ps1` builds one LocalDev installer that holds the
complete managed app and, beside it, the release images of the native Service
and Session Agent. The managed app is what the installer puts in Program Files
and what runs if the native images cannot. The images are in `payload\native`,
where only the native package reader takes them from.

The script signs nothing unless you ask for it. It never installs, starts,
publishes or deploys the result. For the ordinary installer, use
`build/Publish.ps1`, which can [add the native images to a release](#a-release-with-the-native-images).
Both scripts take the rules for the managed app from
`build/ManagedBuild.ps1`: the build options, the version, and the files that are
added beside the programs.

## Run it

Use a fresh clone outside your user folder, with a short path. Everything that
[the role build](windows-native-role-build.md#run-it) needs applies here too,
including the crates and packages it fetches once. The other project packages
must also be in the NuGet cache; running `build/Publish.ps1` once puts them
there.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File build/Publish-NativePackage.ps1 -Output C:\tmp\native-package
```

| Option | Use |
| --- | --- |
| `-Output` | A folder that does not exist yet, on the same volume as the checkout |
| `-LocalDevVersion` | A reserved `65535.x.y.z` version. The default is your next one |
| `-VcRedistPath`, `-DotNetRuntimePath`, `-PawnIoInstallerPath` | The pinned prerequisites. Without a path, the .NET runtime and PawnIO come from the build cache or are downloaded, and the Visual C++ runtime is downloaded |
| `-ImageSignerThumbprint`, `-SignTool`, `-TimestampUrl` | Sign the program files and the installer with this certificate, as `Publish.ps1` does |
| `-ManifestSigner` | `None` is the default. See [Signing](#signing) |
| `-TpmKeyName` | The key for `-ManifestSigner LocalDev` |

The script builds in `artifacts\np-*` in the checkout and removes that folder at
the end. If it cannot, a warning names the folder for you to delete; the package or
the error stays what it was. The output folder appears in one step, so it always
holds a complete, checked package. After a failure there is no output folder.

Run it once at a time in a checkout. A second run stops at once. `Publish.ps1` does
not know about this, so do not run it in the same checkout at the same time.

The script stops when Git ignores a file that a build could read, such as a
`.csproj.user` file. A development checkout may keep its build and test output:

- `bin` and `obj` at the root or beside a project, and the preview output of the Tray;
- the `target` folders of the three Rust workspaces;
- `tests\*\TestResults` and the `__pycache__` folders under `tools`;
- the root folders `artifacts`, `graft`, `raw`, `work`, `.claude`, `.superpowers`,
  `.trail`, `.worktrees`, `.capture-control-*` and `.query-control-*`.

## Output

| File | For |
| --- | --- |
| `OpenBlade-Setup.exe` | The laptop: the installer to sign, stage and test |
| `OpenBlade.NativePackage.provenance.json` | You and the reviewer: version, revision, signers, both hashes of each native image, file hashes and how close the installer is to each reader limit |
| `OpenBlade.NativeRoles.provenance.json` | A reviewer who [rebuilds the images](windows-native-role-build.md#check-a-package-from-its-archives). It names the checkout path |
| `OpenBlade.NativeRoles.NOTICE.txt` | Everyone who gets the installer: the licences of the native images |
| `OpenBlade.NativeRoles.source.zip`, `OpenBlade.NativeRoles.crates.zip` | Everyone who gets the installer: the corresponding source |

Hand over the last three files whenever you hand over the installer. They are
not inside it.

## What is built

1. The native library `openblade_ffi.dll`, as `Publish.ps1` builds it.
2. The managed Service, fan guardian, Session Agent, Tray and temperature helper,
   with the options that `Publish.ps1` gives them. All of them use the
   LocalDev build of the shared assemblies, because the Service needs it for the
   mailbox handoff and another build of an assembly has different bytes.
3. A Setup that can install a native epoch, and the installer window.
4. The [native role images](windows-native-role-build.md), each built twice.
5. The [role inventory](../src/OpenBlade.NativePackages/WindowsNativeRoleInventory.md),
   written from the final images. A signature changes the hash of an image, so
   this comes after signing.
6. The installer.

The script builds LocalDev packages only. Its steps follow the version rules of the
other channels too, which `NativePackage.Tests.ps1` checks:

| Channel | Managed programs | Installer and role inventory |
| --- | --- | --- |
| LocalDev | `65535.x.y.z+<whole revision>` | `65535.x.y.z` |
| Nightly | `X.Y.Z-nightly.N+<8 digits>` | `X.Y.Z.N` |
| Stable | `X.Y.Z+<whole revision>`, written by the SDK | `X.Y.Z`, listed as `X.Y.Z.0` in the inventory |

Every build gets each of its switches from the script: signing without a signer,
and test and validation code always, are off. An environment variable cannot turn
them on.

`Publish.ps1` on the same commit also does the following, which this script leaves
out:

- the installer window tests, the branding check and the Store report;
- the comparison of the native library with the managed code
  (`rust/Compare-Shadow.ps1`) and the checks of
  `tests/Build.Tests/NativePayload.Tests.ps1 -Payload`;
- the developer tools and the check that they and the package use the same lighting
  protocol;
- an upgrade build, which the installer must accept as the same product;
- the checks of the finished installer in `build/InstallerValidation.ps1`: its product
  name and version, a start that only shows its help, the Windows and .NET
  requirements, the registration, upgrade code and package commands, and a comparison
  of every file after WiX has extracted it.

This script compares the files with the installer's manifest instead, as described
below.

## A release with the native images

`Publish.ps1 -NativeRoles` builds a Stable or Nightly installer that also holds the
native images. It is off unless you ask for it, and no workflow asks for it. Without it,
the script runs the steps, options and files of an ordinary release, and does not load
the native build at all.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File build/Publish.ps1 -NativeRoles -SkipStoreReadiness
```

The checkout and the caches must be ready as [above](#run-it). The managed programs are
those of an ordinary release, built with the same options. After their checks, the script

1. checks that they carry the version and revision of this build;
2. builds the native images for the channel, writes the inventory, and puts both in `payload\native`;
3. builds the installer, and compares it with the images and the staged files as
   [below](#what-is-checked);
4. puts the notice, the sources, the role provenance and `OpenBlade.NativePackage.provenance.json` in
   `artifacts\win-x64\OpenBlade.NativeRoles`, and prints how close the installer is to each
   reader limit. The next run removes that folder or replaces it.

It then runs every check of an ordinary release, also on the upgrade build. That includes
one start of the installer that only shows its help.

The result is not ready for users. The Setup in it does not install the native
images: it leaves `payload\native` out of Program Files, and its Service trusts no native
package. Neither depends on this option: a managed release and one with the native images have
the same programs.

The script refuses these before it builds anything:

| Refused | Reason |
| --- | --- |
| `-BuildChannel LocalDev` | `Publish-NativePackage.ps1` builds that package, with the programs that a deployment needs |
| `-OfflineInstaller`, or no `-SkipStoreReadiness` | An installer with .NET inside may be larger than the package readers allow |
| `-SigningThumbprint` | Signing a release with the native images is a separate step that does not exist yet |
| A changed checkout, or one in your user folder | The provenance names the exact source and its path |

`build/NativeBundle.ps1` holds the steps that this option and `Publish-NativePackage.ps1` share.

## What is checked

- The checkout is clean before and after the build, also of ignored build inputs.
- The output folder can take the package. An empty folder is moved there first, so
  that another volume or a missing right stops the script before the build.
- The managed Service with the handoff has the files of the ordinary Service and
  two more, `OpenBlade.Deployment.dll` and `OpenBlade.DeploymentBroker.dll`. No
  other development-deployment file is in the package. The files that would
  start the broker as a program are left out.
- Two programs that share a file have the same bytes in it.
- The managed app has no `native` folder.
- Every OpenBlade program file and the native library carry the version and revision
  of this build. In Stable, the native library has no revision. The installer window
  has no such version.
- Each role image has the hash from its provenance before it is signed. The
  package reader admits a signed image again.
- After signing, nothing in the package changes. Only the role images and the
  inventory are added.
- `build/tools/OpenBlade.NativeInventory.Tool` opens the finished installer with
  the production extractor. The native images equal the inventory. Every staged file
  has the SHA-512 hash that the installer's manifest declares for it, which Burn
  checks before it installs the file. Apart from the prerequisites, the manifest
  names no other file.
- The installer is signed with the given certificate, or not at all without one.
- The installer is within each limit of that extractor. When it is not, the error
  names the limit, its value and the maximum. The limits are the cabinet size, the
  number of files, the expanded size, the largest file and the largest role image.

## Signing

`-ImageSignerThumbprint` signs the native library, every OpenBlade program file,
the native images and the installer, and checks each signature.

`-ManifestSigner LocalDev` signs the release manifest with your TPM key and puts
the installer in the fixed inbox, through the same tool and arguments as
`Invoke-LocalDevDeployment.ps1 -StageOnly`. It does not call the broker, so nothing
is installed. It is the last step, and works on the installer in the output folder.
If it fails, the script removes that folder again, or names it in a warning. The
inbox then holds the package only if the tool failed after it put the package there;
check the inbox before you try again.

`-ManifestSigner Stable` stops with "No Stable signing policy is configured."

## The signed manifest behind an installer

A release will carry its signed manifest in the installer file, so that one download
is enough. The three parts follow the installer (the "bundle") that WiX built:

| Part | Size |
| --- | --- |
| The bundle | As WiX records it in the bundle |
| The manifest, `release.json` | 1 to 4096 bytes |
| Its signature, `release.sig` | 64 bytes |
| Footer: length of the bundle | 8 bytes, little-endian |
| Footer: length of the manifest | 4 bytes, little-endian |
| Footer: format, now 1 | 4 bytes, little-endian |
| Footer: `OPENBLADE-REL`, CR, LF, `1A` | 16 bytes |

The manifest describes the bundle without these parts. `Publish-NativePackage.ps1`
and `Publish.ps1` do not add them. Setup reads them only when the program has a release
key, and it has none yet. See
[The package that a release keeps](windows-native-origin-status.md#the-package-that-a-release-keeps).

### Read it

`InstallerTrailer.Read` in `src/OpenBlade.NativePackages` has three answers:

| Answer | Meaning |
| --- | --- |
| `null` | A whole installer and nothing behind it, or only the Authenticode signature of the file |
| A trailer | The bundle, the manifest and the signature. Nothing is trusted yet |
| `InvalidDataException` | A cut or second trailer, a wrong footer, other data behind the bundle, or a file that is no whole installer |

The last answer never means "no trailer". The reader can tell the two apart because
WiX records where the bundle ends, and both cabinets must have the sizes that WiX
recorded. Whoever removes the whole trailer leaves an installer without one, so
`null` is not proof that the release had none.

The reader checks the form only. These changes come back as a trailer, and only
`OpenBladeSignedReleaseVerifier` refuses them:

- changed bytes in the manifest, in its signature or inside the bundle
- the trailer of another installer with the same length

The caller has two duties:

- Copy the file into protected staging first, and open only that copy, so that nobody
  can change it. The user can change the folder of the file that was started.
- Give the three parts to `OpenBladeSignedReleaseVerifier`, as a package opening does.

The bundle is a view of the open copy. It is not read into memory and there is no
second copy of about 100 MB. The verifier and the extractor read the view as they read a file.

### Write it

The inventory tool writes the trailer and reads it back. It refuses a manifest of another
installer, an installer with anything behind it, and an existing output file. It holds
no key and does not check the signature. The output gets its name when it is complete.
If the tool is stopped before that, a `.tmp` file next to it can remain. Delete that file.

```powershell
OpenBlade.NativeInventory.Tool.exe trailer <installer> <manifest> <signature> <output>
```

### Order of the signatures

An Authenticode signature of the whole file comes last and then also covers the
trailer. In the other order, the trailer breaks that signature.

1. Detach the engine with `wix burn detach`, sign it, and put it back with `wix burn reattach`.
2. Make and sign the manifest of that bundle.
3. Add the trailer.
4. Sign the whole file. Then make its `.sha256`.

Step 4 adds up to seven zeros and the certificate table, and sets the checksum and
the certificate directory in the header. WiX leaves both fields at zero, so the
reader shows them as zero. If they were not zero, the hash in the manifest does not
match. The certificate table must follow the trailer directly and end the file.

The extractor accepts the bundle of step 1, in which only the engine is signed: its certificate
table is complete, the two header fields are zero, and nothing is behind the last cabinet.

## The package between the two readers

`NativeBuiltPackageTests` makes a small package from inert images with the
inventory tool, and the production extractor and managed custody take it in. The
files of the published epoch are in
`tools/openblade-windows-host/tests/data/native-package-built-v1.json`, and the
Rust reader's tests read them. The managed test fails when the build or custody
writes other bytes. Then record the file again:

```powershell
$env:OPENBLADE_REGENERATE_NATIVE_BUILT_PACKAGE = "$PWD\tools\openblade-windows-host\tests\data"
dotnet test tests/OpenBlade.Deployment.Tests --filter FullyQualifiedName~NativeBuiltPackageTests
Remove-Item Env:OPENBLADE_REGENERATE_NATIVE_BUILT_PACKAGE
```

The test signs a new recording with a new key that it does not keep.

`NativeReleasePackageTests` does the same for a stable release, a nightly release and an
earlier release signed by the spare key, in `native-package-release-v1.json`. Set
`OPENBLADE_REGENERATE_NATIVE_RELEASE_PACKAGES` to the path of that file to record it
again. No build trusts the keys in it.

## Add a role

The script takes the roles from the role build, which reads
`build/NativeRoleFeatures.json`. When both package readers admit a new role, add it
to that list; `Publish-NativePackage.ps1` needs no change. The inventory tool
refuses a role that the readers do not admit yet. If a reader returns the new image
separately, `NativeBundleVerifier` in the inventory tool must compare it too.
Until it does, the script refuses the package.

The readers know the Fan Stop guardian, but
[do not admit it yet](windows-native-package-epochs.md#three-role-packages).
`NativeBundleVerifier` already compares its image. `NativePayloadWriter` still
writes an inventory of two roles and has to ask for the version with the guardian
when the readers admit it.
