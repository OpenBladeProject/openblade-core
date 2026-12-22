[CmdletBinding()]
param(
    # A new directory. The builds run in a sibling work directory on its volume.
    [Parameter(Mandatory)][string]$Output
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'NativeRoles.ps1')

if ($env:OS -ne 'Windows_NT') { throw 'Native role images need Windows x64 and the MSVC tools.' }
if (-not [IO.Path]::IsPathRooted($Output)) { throw 'The output directory must be an absolute path.' }
$repository = Split-Path -Parent $PSScriptRoot
$outputPath = [IO.Path]::GetFullPath($Output).TrimEnd('\')
if (Test-Path -LiteralPath $outputPath) { throw 'The output directory already exists.' }
Assert-OpenBladePublicCheckout -Repository $repository

$roles = Read-OpenBladeNativeRoleList -Path (Join-Path $PSScriptRoot 'NativeRoleFeatures.json')
$revision = Get-OpenBladeCleanRevision -Repository $repository
$pin = [regex]::Match((Get-Content -LiteralPath (Join-Path $repository 'rust/rust-toolchain.toml') -Raw), '(?m)^channel = "([0-9.]+)"\r?$').Groups[1].Value
if (-not $pin) { throw 'Missing exact Rust toolchain pin.' }
Assert-OpenBladeCargoConfigurationAbsent -Directory (Join-Path $repository 'rust')

# A failed run leaves this directory for inspection and no output directory.
$work = "$outputPath.work-" + [guid]::NewGuid().ToString('N').Substring(0, 8)
$staged = Join-Path $work 'output'
$images = Join-Path $work 'images'
[void][IO.Directory]::CreateDirectory($staged)
$crateDirectory = Join-Path $work 'vendor'
$crateConfiguration = Join-Path $work 'crates.toml'
# Cargo reads configuration from the current directory, so work where it was checked.
Push-Location (Join-Path $repository 'rust')
try {
    $locked = @(Get-OpenBladeLockedCrates -LockPath (Join-Path $repository "$script:OpenBladeNativeRolePackage/Cargo.lock"))
    Export-OpenBladeLockedCrates -Repository $repository -Pin $pin -Destination $crateDirectory -Configuration $crateConfiguration
    $builtFrom = @{}
    foreach ($role in $roles) {
        $builtFrom[$role.role] = @(Get-OpenBladeNativeRoleCrates -Repository $repository -Pin $pin -CrateConfiguration $crateConfiguration -Role $role)
    }

    $source = @{
        Repository = $repository; CrateDirectory = $crateDirectory; CrateConfiguration = $crateConfiguration
    }
    $nonce = New-OpenBladeNativeBuildNonce
    $toolchain = Build-OpenBladeNativeRoleImages @source -Roles $roles -Revision $revision -Nonce $nonce `
        -TargetDirectory (Join-Path $work 'first') -Destination $images
    Invoke-OpenBladeNativeRoleReader -Repository $repository -Images $images -Revision $revision
    $sysroot = & rustc "+$pin" --print sysroot
    if ($LASTEXITCODE -ne 0) { throw 'Cannot locate the pinned Rust toolchain.' }
    $roleRecords = @(foreach ($role in $roles) {
            Assert-OpenBladeNativeRoleImage -Role $role -Images $images -Revision $revision -Nonce $nonce `
                -Compiler $toolchain.Compiler[0] -PrivatePath @($repository, $work, $sysroot, $env:USERPROFILE)
            Copy-Item -LiteralPath (Join-Path $images "$($role.binary).exe") -Destination $staged
        })

    $crateRecords = @(foreach ($crate in $locked) {
            [ordered]@{
                name = $crate.Name; version = $crate.Version; checksum = $crate.Checksum
                roles = @($roles | ForEach-Object { $_.role } | Where-Object { $builtFrom[$_] -ccontains "$($crate.Name) $($crate.Version)" })
            }
        })
    $noticeCrates = @($locked | Where-Object {
            $label = "$($_.Name) $($_.Version)"
            @($builtFrom.Values | Where-Object { $_ -ccontains $label }).Count -ne 0
        })
    $notice = New-OpenBladeNativeRoleNotice -Repository $repository -Revision $revision -Crates $noticeCrates `
        -CrateDirectory $crateDirectory -RustLibraryNotice (Get-OpenBladeRustLibraryNotice -Pin $pin)
    [IO.File]::WriteAllText((Join-Path $staged 'OpenBlade.NativeRoles.NOTICE.txt'), $notice, [Text.UTF8Encoding]::new($false))
    & git -C $repository archive --format=zip "--output=$(Join-Path $staged 'OpenBlade.NativeRoles.source.zip')" $revision
    if ($LASTEXITCODE -ne 0) { throw 'The source archive could not be written.' }
    New-OpenBladeCrateArchive -Directory $crateDirectory -Destination (Join-Path $staged 'OpenBlade.NativeRoles.crates.zip')

    $provenancePath = Join-Path $staged 'OpenBlade.NativeRoles.provenance.json'
    $provenance = [ordered]@{
        schemaVersion = 1; sourceRevision = $revision; sourceDirectory = $repository; buildNonce = $nonce
        target = $script:OpenBladeNativeRoleTarget; profile = 'release'; panic = 'unwind'; staticCrt = $true
        compiler = $toolchain.Compiler; linkerVersion = $toolchain.LinkerVersion; linkerSha256 = $toolchain.LinkerSha256
        msvcVersion = $toolchain.MsvcVersion; windowsSdkVersion = $toolchain.WindowsSdkVersion
        # The crate and target directories do not affect the images.
        flags = @('-C target-feature=+crt-static', '-C link-arg=/Brepro', "--remap-path-prefix=$repository=/openblade",
            '--remap-path-prefix=<crates>=/crates', '--remap-path-prefix=<target>=/build')
        roles = $roleRecords; crates = $crateRecords
        files = @(Get-ChildItem -LiteralPath $staged -File | Where-Object { $_.Extension -ne '.exe' } | Sort-Object Name | ForEach-Object {
                [ordered]@{ name = $_.Name; size = $_.Length; sha256 = Get-OpenBladeLowerSha256 -Path $_.FullName }
            })
    }
    [IO.File]::WriteAllText($provenancePath, ($provenance | ConvertTo-Json -Depth 8), [Text.UTF8Encoding]::new($false))

    Assert-OpenBladeNativeRolesReproduce @source -ProvenancePath $provenancePath `
        -TargetDirectory (Join-Path $work 'second') -Destination (Join-Path $work 'rebuilt')
    if ((Get-OpenBladeCleanRevision -Repository $repository) -cne $revision) { throw 'The source changed during the build.' }
}
finally { Pop-Location }
[IO.Directory]::Move($staged, $outputPath)
Remove-Item -LiteralPath $work -Recurse -Force
Write-Host "Native role images: $outputPath"
