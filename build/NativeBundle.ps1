Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

# Puts the native role images and their inventory beside a finished managed app, and
# compares the installer with them. NativePackage.ps1 uses this for LocalDev, and
# Publish.ps1 -NativeRoles for a release: Add-OpenBladeNativeRoles before the installer
# is built, then Assert-OpenBladeNativeBundle, then Save-OpenBladeNativeRecord.
. (Join-Path $PSScriptRoot 'PublishPayloadValidation.ps1')
. (Join-Path $PSScriptRoot 'ManagedBuild.ps1')
. (Join-Path $PSScriptRoot 'NativeRoles.ps1')

# MSBuild takes a property from the environment when the command line does not give
# it. Every build gets these, so that no variable adds test or validation code.
$script:OpenBladeSwitchesOff = $script:OpenBladeManagedSwitchesOff + @(
    '--property:OpenBladePadlessHyperBoostLifecycleValidation=false',
    '--property:OpenBladeCpuVoltageValidation=false',
    '--property:OpenBladeThermalExternalDriftValidation=false')
# Git ignores these paths and no build of the package reads them, so a checkout may
# hold them. bin and obj count only at the root or beside a project, because Cargo
# builds every source file in a crate's src\bin.
$script:OpenBladeIgnoredOutputs = @(
    'artifacts', 'graft', 'raw', 'work', '\.claude', '\.superpowers', '\.trail', '\.worktrees', '\.(capture|query)-control-[^/]+',
    'src/OpenBlade\.Tray/bin-(developer-harness|localization-preview)', 'tests/[^/]+/TestResults',
    '(rust|tools/openblade-discovery|tools/openblade-windows-host)/target', 'tools/([^/]+/)+__pycache__')

function Assert-OpenBladeNoIgnoredInput {
    param([Parameter(Mandatory)][string]$Repository)

    # MSBuild and Cargo read files by name, also those that Git hides from a status check.
    $ignored = @(& git -C $Repository -c core.quotePath=false ls-files --others --ignored --exclude-standard)
    if ($LASTEXITCODE -ne 0) { throw 'The ignored files could not be read.' }
    $projects = @(& git -C $Repository ls-files -- '*.csproj' '*.wixproj')
    if ($LASTEXITCODE -ne 0) { throw 'The project files could not be read.' }
    $builds = @($projects | ForEach-Object { [regex]::Escape($_.Substring(0, $_.LastIndexOf('/') + 1)) }) + ''
    $inputs = @($ignored -cnotmatch "\A(($($builds -join '|'))(bin|obj)|$($script:OpenBladeIgnoredOutputs -join '|'))/")
    if ($inputs.Count -ne 0) {
        throw "Git ignores files that a build could read. Remove them or use a fresh clone: $(@($inputs | Select-Object -First 5) -join ', ')"
    }
}

function Get-OpenBladePackageRevision {
    param([Parameter(Mandatory)][string]$Repository)

    $revision = Get-OpenBladeCleanRevision -Repository $Repository
    Assert-OpenBladeNoIgnoredInput -Repository $Repository
    return $revision
}

function Get-OpenBladeBuildArguments {
    param(
        [switch]$LocalDev,
        [switch]$NativeSetup,
        [psobject]$Signer
    )

    # Begins every dotnet command. Only the installer build signs, and only with a given signer.
    return @(
        '--configuration', 'Release', '--property:NuGetAudit=false') + $script:OpenBladeSwitchesOff + @(
        if ($LocalDev) { '--property:OpenBladeLocalDevDeployment=true' } else { '--property:OpenBladeLocalDevDeployment=false' }
        if ($NativeSetup) { '--property:OpenBladeNativeStatusIntegration=true' } else { '--property:OpenBladeNativeStatusIntegration=false' }
        if ($null -ne $Signer) {
            '--property:SignOutput=true', "--property:OpenBladeSigningThumbprint=$($Signer.Thumbprint)",
            "--property:OpenBladeSignTool=$($Signer.SignTool)", "--property:OpenBladeTimestampUrl=$($Signer.TimestampUrl)"
        }
        else { '--property:SignOutput=false', '--property:OpenBladeSigningThumbprint=', '--property:OpenBladeSignTool=', '--property:OpenBladeTimestampUrl=' }
    )
}

function Get-OpenBladeToolBuildArguments {
    # A tool compiles assemblies that it shares with the product into the same obj folders. A later
    # release in this checkout takes them from there, so they get the debug options of the product.
    return (Get-OpenBladeBuildArguments) + @('--property:DebugType=None', '--property:DebugSymbols=false')
}

function Invoke-OpenBladeImageSigner {
    param(
        [Parameter(Mandatory)][psobject]$Signer,
        [Parameter(Mandatory)][string[]]$Path
    )

    foreach ($file in $Path) {
        & $Signer.SignTool sign /sha1 $Signer.Thumbprint /fd SHA256 /tr $Signer.TimestampUrl /td SHA256 $file | Out-Host
        if ($LASTEXITCODE -ne 0) { throw "Signing failed with exit code $LASTEXITCODE for $file" }
        Assert-OpenBladeImageSignature -Signer $Signer -Path $file
    }
}

function Assert-OpenBladeImageSignature {
    param(
        [Parameter(Mandatory)][psobject]$Signer,
        [Parameter(Mandatory)][string]$Path
    )

    $signature = Get-AuthenticodeSignature -LiteralPath $Path
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Thumbprint -ne $Signer.Thumbprint) {
        throw "The requested certificate did not validly sign $Path"
    }
}

function Assert-OpenBladeInstallerSignature {
    param(
        [Parameter(Mandatory)][string]$Path,
        [psobject]$Signer
    )

    # The provenance names the requested signer, so the installer must agree in both cases.
    if ($null -ne $Signer) { Assert-OpenBladeImageSignature -Signer $Signer -Path $Path }
    elseif ((Get-AuthenticodeSignature -LiteralPath $Path).Status -ne 'NotSigned') { throw 'The installer is signed, but no image signer was given.' }
}

function Get-OpenBladeFileHashes {
    param([Parameter(Mandatory)][string]$Directory)

    # Relative path to SHA-256 for every file, hidden ones included.
    $root = [IO.Path]::GetFullPath($Directory).TrimEnd('\') + '\'
    $hashes = [Collections.Generic.SortedDictionary[string, string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($item in Get-ChildItem -LiteralPath $root -Recurse -Force) {
        if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw "A build output holds a link: $($item.FullName)" }
        if (-not $item.PSIsContainer) { $hashes.Add($item.FullName.Substring($root.Length), (Get-OpenBladeLowerSha256 -Path $item.FullName)) }
    }
    return $hashes
}

function Get-OpenBladeProgramFiles {
    param([Parameter(Mandatory)][string]$Bundle)

    Get-ChildItem -LiteralPath $Bundle -Recurse -File |
        Where-Object { $_.Extension -in @('.exe', '.dll') -and $_.Name.StartsWith('OpenBlade.', [StringComparison]::Ordinal) } |
        ForEach-Object { $_.FullName }
}

function Get-OpenBladeProductVersion {
    param([Parameter(Mandatory)][string]$Path)

    [Diagnostics.FileVersionInfo]::GetVersionInfo($Path).ProductVersion
}

function Assert-OpenBladeProgramVersions {
    param(
        [Parameter(Mandatory)][string]$Bundle,
        [Parameter(Mandatory)][psobject]$BuildIdentity,
        [Parameter(Mandatory)][string]$Revision
    )

    # Installed programs that disagree on their version count as different builds. The
    # native library takes its text from the build identity, which has no revision in Stable.
    $programVersion = Get-OpenBladeManagedProductVersion -BuildIdentity $BuildIdentity -Revision $Revision
    $library = Join-Path $Bundle 'payload\openblade_ffi.dll'
    foreach ($path in @(Get-OpenBladeProgramFiles -Bundle $Bundle) + $library) {
        $expected = if ($path -ceq $library) { $BuildIdentity.InformationalVersion } else { $programVersion }
        $version = Get-OpenBladeProductVersion -Path $path
        if ($version -cne $expected) { throw "$($path.Substring($Bundle.Length + 1)) has version '$version' instead of '$expected'." }
    }
}

function Get-OpenBladePackageRoles {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$RolePackage,
        [Parameter(Mandatory)][string]$Images,
        [Parameter(Mandatory)][string]$Revision,
        [Parameter(Mandatory)][string]$Work,
        [psobject]$Signer
    )

    # Returns the recorded roles with the hash that their images have in the package.
    $provenance = Get-Content -LiteralPath (Join-Path $RolePackage 'OpenBlade.NativeRoles.provenance.json') -Raw | ConvertFrom-Json
    if ($provenance.sourceRevision -cne $Revision) { throw 'The native roles come from another revision.' }
    [void][IO.Directory]::CreateDirectory($Images)
    foreach ($role in @($provenance.roles)) {
        $image = Join-Path $Images "$($role.binary).exe"
        Copy-Item -LiteralPath (Join-Path $RolePackage "$($role.binary).exe") -Destination $image
        if ((Get-OpenBladeLowerSha256 -Path $image) -cne $role.unsignedSha256) { throw "The $($role.role) image differs from its provenance." }
        if ($null -ne $Signer) { Invoke-OpenBladeImageSigner -Signer $Signer -Path $image }
    }
    if ($null -ne $Signer) {
        # A signature changes the image, so the package reader has to admit it again.
        Invoke-OpenBladeNativeRoleReader -Repository $Repository -Images $Images -Revision $Revision -PackageSource (Join-Path $Work 'no-packages')
    }
    foreach ($role in @($provenance.roles)) {
        $image = Join-Path $Images "$($role.binary).exe"
        if ($null -ne $Signer) {
            [void](Assert-OpenBladeNativeRoleImage -Role $role -Images $Images -Revision $Revision -Nonce $provenance.buildNonce `
                    -ProductVersion $provenance.productVersion -Compiler $provenance.compiler[0] -PrivatePath @($Repository, $env:USERPROFILE))
            Remove-Item -LiteralPath (Join-Path $Images "$($role.binary).record")
        }
        [ordered]@{
            role = $role.role; binary = $role.binary; size = (Get-Item -LiteralPath $image).Length
            unsignedSha256 = $role.unsignedSha256; sha256 = Get-OpenBladeLowerSha256 -Path $image
        }
    }
}

function Invoke-OpenBladeNativeInventoryTool {
    param(
        [Parameter(Mandatory)][string]$Tool,
        [Parameter(Mandatory)][string[]]$Arguments
    )

    $result = & dotnet $Tool @Arguments
    if ($LASTEXITCODE -ne 0) { throw "The native inventory tool refused the package while running '$($Arguments[0])'." }
    # Windows PowerShell emits a JSON list as one object; returning a variable gives its items.
    $parsed = ($result -join "`n") | ConvertFrom-Json
    return $parsed
}

function Assert-OpenBladePackagedRoles {
    param(
        [Parameter(Mandatory)][object[]]$Roles,
        [Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Actual
    )

    $expected = @($Roles | ForEach-Object { "payload\native\$($_.binary).exe $($_.size) $($_.sha256)" } | Sort-Object)
    $found = @($Actual | ForEach-Object { "$($_.path) $($_.size) $($_.sha256)" } | Sort-Object)
    if (($found -join '|') -cne ($expected -join '|')) {
        throw "The package does not hold exactly the built role images: expected $($expected -join ', '); found $($found -join ', ')"
    }
}

function Assert-OpenBladeBundleUnchanged {
    param(
        [Parameter(Mandatory)][string]$Bundle,
        [Parameter(Mandatory)][Collections.Generic.IDictionary[string, string]]$Expected
    )

    $actual = Get-OpenBladeFileHashes -Directory $Bundle
    foreach ($file in $actual.Keys) {
        if (-not $Expected.ContainsKey($file)) { throw "The package holds a file that no step supplied: $file" }
        if ($actual[$file] -cne $Expected[$file]) { throw "A packaged file changed after its last step: $file" }
    }
    foreach ($file in $Expected.Keys) {
        if (-not $actual.ContainsKey($file)) { throw "The package lost a file: $file" }
    }
}

function Add-OpenBladeNativeRoles {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Work,
        [Parameter(Mandatory)][string]$Bundle,
        [Parameter(Mandatory)][psobject]$BuildIdentity,
        [Parameter(Mandatory)][string]$Revision,
        [psobject]$Signer
    )

    # Takes the finished managed app in the bundle folder, which gets only a native folder
    # here. Returns what the later steps compare the installer with.
    $files = Get-OpenBladeFileHashes -Directory $Bundle
    $rolePackage = Join-Path $Work 'roles'
    New-OpenBladeNativeRolePackage -Repository $Repository -Output $rolePackage -BuildChannel $BuildIdentity.Channel -BuildRevision $BuildIdentity.BuildRevision | Out-Host
    $images = Join-Path $Work 'images'
    $roles = @(Get-OpenBladePackageRoles -Repository $Repository -RolePackage $rolePackage -Images $images -Revision $Revision `
            -Work $Work -Signer $Signer)

    # A signature changes the hash of an image, so the inventory is written from the final images.
    # It states the numeric version of the installer; a Nightly has its number as the fourth part.
    $toolDirectory = Join-Path $Work 'tool'
    $toolArguments = Get-OpenBladeToolBuildArguments
    & dotnet build (Join-Path $Repository 'build\tools\OpenBlade.NativeInventory.Tool\OpenBlade.NativeInventory.Tool.csproj') `
        @toolArguments --output $toolDirectory | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'The native inventory tool could not be built.' }
    $tool = Join-Path $toolDirectory 'OpenBlade.NativeInventory.Tool.dll'
    foreach ($file in @(Invoke-OpenBladeNativeInventoryTool -Tool $tool -Arguments @('write', $images, $Bundle, $Revision, $BuildIdentity.BundleVersion))) {
        $files.Add($file.path, $file.sha256)
    }
    return [pscustomobject]@{
        Bundle = $Bundle; BuildIdentity = $BuildIdentity; Revision = $Revision; Signer = $Signer
        RolePackage = $rolePackage; Roles = $roles; Tool = $tool; Files = $files
    }
}

function Assert-OpenBladeNativeBundle {
    param(
        [Parameter(Mandatory)][psobject]$Native,
        [Parameter(Mandatory)][string]$Installer
    )

    # Returns the size and hash of the installer, its roles and how close it is to each reader limit.
    Assert-OpenBladeBundleUnchanged -Bundle $Native.Bundle -Expected $Native.Files
    $verified = Invoke-OpenBladeNativeInventoryTool -Tool $Native.Tool `
        -Arguments @('verify', $Installer, $Native.Bundle, $Native.Revision, $Native.BuildIdentity.BundleVersion)
    Assert-OpenBladePackagedRoles -Roles $Native.Roles -Actual @($verified.roles)
    return $verified
}

function Save-OpenBladeNativeRecord {
    param(
        [Parameter(Mandatory)][psobject]$Native,
        [Parameter(Mandatory)][psobject]$Verified,
        [Parameter(Mandatory)][string]$Installer,
        [Parameter(Mandatory)][string]$Directory,
        [string]$ManifestSigner = 'None'
    )

    # Writes the notice, the sources and the provenance that belong to this installer.
    if ((Get-OpenBladeLowerSha256 -Path $Installer) -cne $Verified.sha256) { throw 'The installer changed after its check.' }
    Assert-OpenBladeInstallerSignature -Path $Installer -Signer $Native.Signer
    Get-ChildItem -LiteralPath $Native.RolePackage -File | Where-Object { $_.Extension -ne '.exe' } | Copy-Item -Destination $Directory
    $files = @(Get-Item -LiteralPath $Installer) + @(Get-ChildItem -LiteralPath $Directory -File | Where-Object { $_.FullName -ne $Installer })
    $provenance = [ordered]@{
        schemaVersion = 1; channel = $Native.BuildIdentity.Channel; version = $Native.BuildIdentity.Version; sourceRevision = $Native.Revision
        imageSigner = if ($null -ne $Native.Signer) { $Native.Signer.Thumbprint.ToLowerInvariant() } else { $null }
        manifestSigner = $ManifestSigner
        roles = $Native.Roles
        comparedFiles = $Verified.files
        readerLimits = @($Verified.limits)
        files = @($files | Sort-Object Name | ForEach-Object {
                [ordered]@{ name = $_.Name; size = $_.Length; sha256 = Get-OpenBladeLowerSha256 -Path $_.FullName }
            })
    }
    [IO.File]::WriteAllText((Join-Path $Directory 'OpenBlade.NativePackage.provenance.json'),
        ($provenance | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))
}

function Write-OpenBladeReaderLimits {
    param([Parameter(Mandatory)][psobject]$Verified)

    foreach ($limit in @($Verified.limits)) {
        Write-Host ('  {0}: {1:n0} of at most {2:n0}' -f $limit.name, $limit.actual, $limit.maximum)
    }
}
function Remove-OpenBladePackageWork {
    param(
        [Parameter(Mandatory)][string]$Work,
        [Parameter(Mandatory)][string]$Artifacts
    )

    # The package is complete or its error is already known, so a leftover folder changes neither.
    try { Remove-ValidatedPublishPath -Path $Work -PermittedRoot $Artifacts }
    catch { Write-Warning "The work folder could not be removed. Delete it yourself: $Work ($($_.Exception.Message))" }
}
