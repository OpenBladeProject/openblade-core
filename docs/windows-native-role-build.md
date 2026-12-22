# Building the native role images

`build/Build-NativeRoles.ps1` builds the release images of the native Service
and Session Agent. It signs, publishes, installs and starts nothing, and no
installer uses its output yet. The
[native package format](windows-native-package-epochs.md) describes the build
identity inside each image and the readers that check it.

## Run it

You need the pinned Rust toolchain, MSVC Build Tools with the Windows SDK, the
.NET SDK and a clean checkout with every change committed. Keep the checkout
outside your user folder, because the provenance names its path. Fetch the
locked crates once; the build itself stays offline:

```powershell
cargo fetch --locked --manifest-path tools/openblade-windows-host/Cargo.toml
powershell.exe -NoProfile -ExecutionPolicy Bypass -File build/Build-NativeRoles.ps1 -Output C:\tmp\native-roles
```

The output directory must not exist. The script works in a sibling
`.work-` directory and moves the finished output into place as its last step, so
an output directory always holds a complete, checked build. After a failure the
work directory stays for inspection and can be deleted. Allow about 1.5 GB while
it runs.

## What is built

`build/NativeRoleFeatures.json` is the only list of what the images contain. For
each role it names the binary, every Cargo feature and the capabilities the image
must report. Cargo gets exactly this list, without default features, and the
image records the features it was really compiled with. The two must be equal, so
the list names implied features as well: when a manifest change makes a feature
imply another one, the build stops until that feature is reviewed into the list.

Adding a feature here is a release decision. Both package readers must already
accept the image it gives. The script refuses fixture, scratch and test
support features, which the readers themselves accept by name.

The Session Agent is built without `agent-gpu-v1`. Both readers accept that
feature by name, but its image imports `pdh.dll` and `dxgi.dll`, which their
import lists do not admit. Once those imports are reviewed into both lists, add
`agent-gpu-v1` to the features and `session-gpu-apps-v1` to the capabilities.

## Output

| File | Content |
| --- | --- |
| `openblade-windows-service-candidate.exe`, `openblade-windows-agent-candidate.exe` | The unsigned images |
| `OpenBlade.NativeRoles.provenance.json` | Revision, checkout path, nonce, toolchain, flags, features, capabilities, imports, crates and hashes |
| `OpenBlade.NativeRoles.NOTICE.txt` | Licences of the crates, the Rust standard library and OpenBlade |
| `OpenBlade.NativeRoles.source.zip` | The repository at the exact revision |
| `OpenBlade.NativeRoles.crates.zip` | The source of every locked crate |

## What is checked

1. The checkout is clean before and after the build. The native crates compile in
   evidence, managed sources and test data from the whole repository.
2. The crates come from a copy that Cargo verifies against `Cargo.lock`. The
   images are compiled from that copy, and it is what the crate archive holds.
3. The production package reader admits each image. It runs inside its test
   project, which reads the images as data and writes one record for each.
4. Each record matches the list, the revision, the nonce, the compiler and the
   image's own hash.
5. No image contains a path of the build machine.
6. A second build, from the values in the provenance file and in other target
   directories, gives the same bytes.

The nonce is random for each package. The epoch store binds an artifact ID to
one digest, so a rebuild for release needs a new nonce, and a rebuild that
checks an existing package needs the recorded one.

## Check a package from its archives

Extract the source archive into the recorded `sourceDirectory`, spelled the same
way. The host package uses crates outside its Cargo workspace, and Cargo makes
their absolute path part of each crate's identity, so another path gives
different images. The crate archive can go anywhere.

Use the toolchain, MSVC and Windows SDK versions from the provenance file. Set
`OPENBLADE_NATIVE_BUILD_NONCE` and `OPENBLADE_NATIVE_SOURCE` to the recorded
nonce and revision. Point Cargo at the extracted crates with a `--config` file as
`Export-OpenBladeLockedCrates` in `build/NativeRoles.ps1` writes it, and build
each binary with the recorded features and flags, replacing `<crates>` and
`<target>` with your directories. Compare the result with `unsignedSha256`; a
signed image differs by its signature.

## Add the fan guardian

The Fan Stop guardian is not in the list, because both package readers still
refuse its role and the build accepts only images they admit. Once the readers
accept the role and its feature is admitted for release, add this entry to
`build/NativeRoleFeatures.json`:

```json
{
  "role": "guardian",
  "binary": "openblade-fan-stop-guardian",
  "features": [
    "driver-api-trust",
    "service-fan-stop-guardian-host-v1",
    "service-fan-stop-guardian-v1"
  ],
  "capabilities": ["service-fan-stop-guardian-host-v1"]
}
```

Then add the role to the expected roles in
`tests/Build.Tests/NativeRoles.Tests.ps1`,
`tests/OpenBlade.Deployment.Tests/NativeRoleBuildTests.cs` and
`tools/openblade-windows-host/src/native_package/role_feature_tests.rs`. The
build script needs no change.
