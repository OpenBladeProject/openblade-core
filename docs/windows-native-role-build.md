# Building the native role images

`build/Build-NativeRoles.ps1` builds the release images of the native Service
and Session Agent. It signs, publishes, installs and starts nothing.
`Publish-NativePackage.ps1` and `Publish.ps1 -NativeRoles` put its output in an installer; see
[building a native package](windows-native-package-build.md). The
[native package format](windows-native-package-epochs.md) describes the build
identity inside each image and the readers that check it.

## Run it

You need the pinned Rust toolchain, MSVC Build Tools with the Windows SDK, the
.NET SDK and a clean checkout with every change committed. Keep the checkout
outside your user folder, because the provenance names its path. Fetch the
locked crates and the reader test's packages once; the build itself stays
offline:

```powershell
cargo fetch --locked --manifest-path tools/openblade-windows-host/Cargo.toml
dotnet restore tests/OpenBlade.Deployment.Tests/OpenBlade.Deployment.Tests.csproj
powershell.exe -NoProfile -ExecutionPolicy Bypass -File build/Build-NativeRoles.ps1 -Output C:\tmp\native-roles
```

The output directory must not exist. The script works in a sibling
`.work-` directory and moves the finished output into place as its last step, so
an output directory always holds a complete, checked build. After a failure the
work directory stays for inspection and can be deleted. Allow about 1.5 GB while
it runs.

### The version the images state

The images state their version in the Service status, the log health record, crash
reports and diagnostic exports. `-BuildChannel` and `-BuildRevision` choose it:

| Channel | Version |
| --- | --- |
| `Nightly` with `-BuildRevision N` | `X.Y.Z-nightly.N+<rev>` |
| `Stable`, and `LocalDev`, the default | `X.Y.Z+<rev>` |

`X.Y.Z` comes from `Directory.Build.props` and `<rev>` is the first eight digits
of the source revision. Stable and Nightly images state what the managed programs
of that release show. A Stable program file holds the whole revision, because
`ManagedBuild.ps1` leaves its version to the SDK; the programs show eight digits of it.
`Publish-NativePackage.ps1` passes the channel of its package.

Each image also holds the version in a section of its own, `.obver`. Without it, the
compiler may spread a short version over several instructions, and no one could read
it from the file. The script stops when that section of a finished image is missing
or holds another version.

The script hands the version to `build.rs` as `OPENBLADE_NATIVE_VERSION`. A bound
build stops when it is missing, has another form, or names another product version
or revision. A build without a nonce and a source revision states `X.Y.Z` and
refuses the variable.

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
| `OpenBlade.NativeRoles.provenance.json` | Stated version, revision, checkout path, nonce, toolchain, flags, features, capabilities, imports, crates and hashes |
| `OpenBlade.NativeRoles.NOTICE.txt` | Licences of the crates, the Rust standard library and OpenBlade |
| `OpenBlade.NativeRoles.source.zip` | The repository at the exact revision |
| `OpenBlade.NativeRoles.crates.zip` | The source of every locked crate |

## What is checked

1. The checkout is clean before and after the build, and every file in the source
   archive has the same bytes on disk. The native crates compile in evidence,
   managed sources and test data from the whole repository.
2. Each cached crate is copied and the copy has the checksum in `Cargo.lock`.
   Cargo unpacks only those copies, because it does not check its own cache
   again. The images are compiled from the unpacked crates, and those are what
   the crate archive holds.
3. The production package reader admits each image. It runs inside its test
   project, which reads the images as data and writes one record for each.
4. Each record matches the list, the revision, the nonce, the compiler and the
   image's own hash.
5. No image contains a path of the build machine.
6. A second build gives the same bytes. It reads the stated version, revision,
   nonce, features and flags back from the provenance file and uses other target
   directories.

The nonce is random for each package. The epoch store binds an artifact ID to
one digest, so a rebuild for release needs a new nonce, and a rebuild that
checks an existing package needs the recorded one.

## Check a package from its archives

Extract the source archive into the recorded `sourceDirectory`, spelled the same
way. The host package uses crates outside its Cargo workspace, and Cargo makes
their absolute path part of each crate's identity, so another path gives
different images. The crate archive can go anywhere.

Install the Rust toolchain, MSVC and Windows SDK versions from the provenance
file. Then run this in an x64 Native Tools PowerShell without other `CARGO`,
`RUST` or `LINK` settings, after changing the first three paths:

```powershell
$package = 'C:\tmp\native-roles'
$crates = 'C:\tmp\native-check\vendor'
$target = 'C:\tmp\native-check\target'

$record = Get-Content "$package\OpenBlade.NativeRoles.provenance.json" -Raw | ConvertFrom-Json
[IO.File]::WriteAllText("$crates.toml", @"
[source.crates-io]
replace-with = "openblade-locked"
[source.openblade-locked]
directory = '$crates'
"@)
$env:OPENBLADE_NATIVE_BUILD_NONCE = $record.buildNonce
$env:OPENBLADE_NATIVE_SOURCE = $record.sourceRevision
$env:OPENBLADE_NATIVE_VERSION = $record.productVersion
$env:CARGO_INCREMENTAL = '0'
$env:CARGO_PROFILE_RELEASE_PANIC = $record.panic
$env:CARGO_ENCODED_RUSTFLAGS = ($record.flags -join [char]31).Replace('<crates>', $crates).Replace('<target>', $target)
Set-Location "$($record.sourceDirectory)\rust"
foreach ($role in $record.roles) {
    $env:CARGO_TARGET_DIR = "$target\$($role.role)"
    cargo build --frozen --release --config "$crates.toml" `
        --manifest-path "$($record.sourceDirectory)\tools\openblade-windows-host\Cargo.toml" `
        --target $record.target --no-default-features --features ($role.features -join ',') --bin $role.binary
    $image = "$env:CARGO_TARGET_DIR\$($record.target)\release\$($role.binary).exe"
    "$($role.role): $((Get-FileHash $image).Hash -eq $role.unsignedSha256)"
}
```

Each role prints `True` when the image matches. A signed image differs by its
signature.

## In CI

`.github/workflows/native-roles.yml` runs this build, both builds and the reader's
inspection included, on every push to `main` and on pull requests that change
what builds the images. The Rust workflow builds debug candidates only.

Those runs build LocalDev images. To check another channel, start the workflow by
hand with the channel and, for a Nightly, its number. Every run checks that the
provenance and both images state the version of its channel.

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
