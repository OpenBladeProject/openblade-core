# Building a native package

`build/Publish-NativePackage.ps1` builds one LocalDev installer that holds the
complete managed app and, beside it, the release images of the native Service
and Session Agent. The managed app is what the installer puts in Program Files
and what runs if the native images cannot. The images are in `payload\native`,
where only the native package reader takes them from.

The script signs nothing unless you ask for it. It never installs, starts,
publishes or deploys the result. For the ordinary installer, use
`build/Publish.ps1`, which this script does not change.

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

The script builds in `artifacts\np-*` in the checkout and always removes that
folder. The output folder appears in one step at the end, so it always holds a
complete, checked package. After a failure there is no output folder.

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
   with the options of a LocalDev `Publish.ps1` build. All of them use the
   LocalDev build of the shared assemblies, because the Service needs it for the
   mailbox handoff and another build of an assembly has different bytes.
3. A Setup that can install a native epoch, and the installer window.
4. The [native role images](windows-native-role-build.md), each built twice.
5. The [role inventory](../build/development-deployment/WindowsNativeRoleInventory.md),
   written from the final images. A signature changes the hash of an image, so
   this comes after signing.
6. The installer.

`Publish.ps1` also runs the installer window tests, the branding check, the
Store report, an upgrade build and a start of the installer that only shows its
help. This script leaves those out. Run `Publish.ps1` on the same commit for them.

## What is checked

- The checkout is clean before and after the build.
- The managed Service with the handoff has the files of the ordinary Service and
  two more, `OpenBlade.Deployment.dll` and `OpenBlade.DeploymentBroker.dll`. No
  other development-deployment file is in the package. The files that would
  start the broker as a program are left out.
- Two programs that share a file have the same bytes in it.
- The managed app has no `native` folder.
- Each role image has the hash from its provenance before it is signed. The
  package reader admits a signed image again.
- After signing, nothing in the package changes. Only the role images and the
  inventory are added.
- `build/tools/OpenBlade.NativeInventory.Tool` opens the finished installer with
  the production extractor. The native images, the inventory, and every managed
  program and its configuration equal the staged files, and the number of files
  is right.
- The installer is within each limit of that extractor. When it is not, the error
  names the limit, its value and the maximum. The limits are the cabinet size, the
  number of files, the expanded size, the largest file and the largest role image.

## Signing

`-ImageSignerThumbprint` signs the native library, every OpenBlade program file,
the native images and the installer, and checks each signature.

`-ManifestSigner LocalDev` signs the release manifest with your TPM key and puts
the installer in the fixed inbox, through the same tool and arguments as
`Invoke-LocalDevDeployment.ps1 -StageOnly`. It does not call the broker, so nothing
is installed. This is the last step before the output folder appears.

`-ManifestSigner Stable` stops with "No Stable signing policy is configured."

## Add a role

The script takes the roles from the role build, which reads
`build/NativeRoleFeatures.json`. When both package readers admit a new role, add it
to that list; `Publish-NativePackage.ps1` needs no change. The inventory tool
refuses a role that the readers do not admit yet. If a reader returns the new image
separately, `NativeBundleVerifier` in the inventory tool must compare it too.
Until it does, the tool refuses the package.
