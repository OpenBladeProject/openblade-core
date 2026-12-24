Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

# Builds one LocalDev installer that holds the complete managed app and, beside it
# in payload\native, the release images of the native roles. The last function runs
# the steps in order; docs/windows-native-package-build.md explains them.
. (Join-Path $PSScriptRoot 'BuildIdentity.ps1')
. (Join-Path $PSScriptRoot 'PublishPayloadValidation.ps1')
. (Join-Path $PSScriptRoot 'InstallerPrerequisites.ps1')
. (Join-Path $PSScriptRoot 'PawnIoPrerequisite.ps1')
. (Join-Path $PSScriptRoot 'WindowsAppRuntimeNotificationResource.ps1')
. (Join-Path $PSScriptRoot 'development-deployment/LocalDevBuildVersion.ps1')
. (Join-Path $PSScriptRoot 'NativeRoles.ps1')

# The mailbox handoff in the managed Service loads these two assemblies. No other
# development-deployment file belongs in the package.
$script:OpenBladePackagedDeploymentAssemblies = @('OpenBlade.Deployment.dll', 'OpenBlade.DeploymentBroker.dll')
# A project that references the broker also publishes the files that start it as a
# program. Nothing in the package does that, so they are left out.
$script:OpenBladeBrokerStartFiles = @('OpenBlade.DeploymentBroker.exe', 'OpenBlade.DeploymentBroker.deps.json',
    'OpenBlade.DeploymentBroker.runtimeconfig.json')
$script:OpenBladeDeploymentFilePatterns = @('OpenBlade.Deployment.*', 'OpenBlade.DeploymentBroker.*', 'OpenBlade.DeploymentClient.*',
    'OpenBlade.DevelopmentDeployment.*', 'OpenBlade.LocalDevDeployment.*', 'OpenBlade-Local-Dev-Deployment.*',
    'OpenBlade.NativeInventory.Tool.*')
# MSBuild takes a property from the environment when the command line does not give
# it. Every build gets these, so that no variable adds test or validation code.
$script:OpenBladeSwitchesOff = @(
    '--property:OpenBladeNativePackageTests=false',
    '--property:OpenBladeCandidateReceiptFixture=false',
    '--property:OpenBladePackageProofFixture=false',
    '--property:OpenBladeScratchNativeReceiver=false',
    '--property:OpenBladeAlgorithmTestImport=false',
    '--property:OpenBladeDeveloperHarness=false',
    '--property:OpenBladeLocalizationPreview=false',
    '--property:OpenBladePadlessHyperBoostLifecycleValidation=false',
    '--property:OpenBladeCpuVoltageValidation=false',
    '--property:OpenBladeThermalExternalDriftValidation=false',
    '--property:OpenBladeIncludePseudoLocalization=false')
# Git ignores these paths and no build of the package reads them, so a checkout may
# hold them. bin and obj count only at the root or beside a project, because Cargo
# builds every source file in a crate's src\bin.
$script:OpenBladeIgnoredOutputs = @(
    'artifacts', 'graft', 'raw', 'work', '\.claude', '\.superpowers', '\.trail', '\.worktrees', '\.(capture|query)-control-[^/]+',
    'src/OpenBlade\.Tray/bin-(developer-harness|localization-preview)', 'tests/[^/]+/TestResults',
    '(rust|tools/openblade-discovery|tools/openblade-windows-host)/target', 'tools/([^/]+/)+__pycache__')

function Resolve-OpenBladePackageOutput {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Output
    )

    if (-not [IO.Path]::IsPathRooted($Output)) { throw 'The output folder must be an absolute path.' }
    $path = [IO.Path]::GetFullPath($Output).TrimEnd('\')
    if (Test-Path -LiteralPath $path) { throw 'The output folder already exists.' }
    if (-not (Test-Path -LiteralPath (Split-Path -Parent $path) -PathType Container)) { throw 'The folder that will hold the output does not exist.' }
    # The finished package moves into place in one step, which works only within a volume.
    if ([IO.Path]::GetPathRoot($path) -ne [IO.Path]::GetPathRoot($Repository)) { throw 'The output folder must be on the volume of the checkout.' }
    return $path
}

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

function Enter-OpenBladePackageCheckout {
    param([Parameter(Mandatory)][string]$Artifacts)

    # Two builds in one checkout would share its obj folders. The lock is an open file,
    # so it ends with this process at the latest.
    [void][IO.Directory]::CreateDirectory($Artifacts)
    if (([IO.File]::GetAttributes($Artifacts) -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw "The artifacts folder must not be a link: $Artifacts"
    }
    try {
        return [IO.FileStream]::new((Join-Path $Artifacts 'native-package.lock'), [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite,
            [IO.FileShare]::None, 1, [IO.FileOptions]::DeleteOnClose)
    }
    catch { throw "The checkout could not be locked. Another native package build may be using it. $($_.Exception.Message)" }
}

function Assert-OpenBladeOutputMove {
    param(
        [Parameter(Mandatory)][string]$Work,
        [Parameter(Mandatory)][string]$Output
    )

    # A link or a mounted volume can put the output on another volume under the same
    # drive letter. An empty folder shows that before the build does.
    $probe = Join-Path $Work 'probe'
    $moved = "$Output.$([IO.Path]::GetFileName($Work))"
    [void][IO.Directory]::CreateDirectory($probe)
    try { [IO.Directory]::Move($probe, $moved) }
    catch { throw "The package could not move to its output folder, which must be on the volume of the checkout. $($_.Exception.Message)" }
    [IO.Directory]::Delete($moved)
}

function Assert-OpenBladeManifestSigner {
    param(
        [Parameter(Mandatory)][string]$ManifestSigner,
        [string]$TpmKeyName
    )

    if ($ManifestSigner -eq 'Stable') { throw 'No Stable signing policy is configured.' }
    if (($ManifestSigner -eq 'LocalDev') -ne (-not [string]::IsNullOrWhiteSpace($TpmKeyName))) {
        throw 'Give -TpmKeyName together with -ManifestSigner LocalDev, and only then.'
    }
}

function Resolve-OpenBladeImageSigner {
    param(
        [string]$Thumbprint,
        [string]$SignTool,
        [string]$TimestampUrl
    )

    if ([string]::IsNullOrWhiteSpace($Thumbprint)) {
        if (-not [string]::IsNullOrWhiteSpace($SignTool)) { throw 'Give -ImageSignerThumbprint together with -SignTool.' }
        return $null
    }
    if ($Thumbprint -notmatch '\A[0-9A-Fa-f]{40}\z') { throw 'The image signer is a certificate thumbprint of 40 hexadecimal digits.' }
    if ([string]::IsNullOrWhiteSpace($SignTool)) { $path = (Get-Command 'signtool.exe' -ErrorAction Stop).Source }
    else {
        $path = [IO.Path]::GetFullPath($SignTool)
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "SignTool is missing: $path" }
    }
    return [pscustomobject]@{ Thumbprint = $Thumbprint; SignTool = $path; TimestampUrl = $TimestampUrl }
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

function Get-OpenBladePackagePublishArguments {
    param(
        [Parameter(Mandatory)][psobject]$BuildIdentity,
        [Parameter(Mandatory)][string]$NativePayload
    )

    # With the arguments of every build, the options that Publish.ps1 gives a LocalDev build.
    return @(
        '--runtime', 'win-x64',
        '--property:PublishTrimmed=false',
        "--property:Version=$($BuildIdentity.Version)",
        "--property:AssemblyVersion=$($BuildIdentity.AssemblyVersion)",
        "--property:FileVersion=$($BuildIdentity.FileVersion)",
        "--property:InformationalVersion=$($BuildIdentity.InformationalVersion)",
        '--property:IncludeSourceRevisionInInformationalVersion=false',
        '--property:DebugType=None',
        '--property:DebugSymbols=false',
        '--property:SatelliteResourceLanguages=en-US%3Bzh-CN%3Bru-RU',
        "--property:OpenBladeNativePayloadDirectory=$NativePayload",
        '--property:OpenBladeNativeDevelopmentBuild=false')
}

function Invoke-OpenBladePackagePublish {
    param(
        [Parameter(Mandatory)][string]$Project,
        [Parameter(Mandatory)][string]$Output,
        [Parameter(Mandatory)][string[]]$Arguments
    )

    & dotnet publish $Project @Arguments --output $Output | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "dotnet publish failed with exit code $LASTEXITCODE for $Project" }
}

function Remove-OpenBladeBrokerStartFiles {
    param([Parameter(Mandatory)][string]$Directory)

    foreach ($name in $script:OpenBladeBrokerStartFiles) {
        $path = Join-Path $Directory $name
        if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    }
}

function Assert-OpenBladeServiceAdditions {
    param(
        [Parameter(Mandatory)][string]$Service,
        [Parameter(Mandatory)][string]$OrdinaryService
    )

    # The handoff may add the named assemblies to the ordinary Service and nothing else.
    $ordinary = Get-OpenBladeFileHashes -Directory $OrdinaryService
    $handoff = Get-OpenBladeFileHashes -Directory $Service
    $missing = @($ordinary.Keys | Where-Object { -not $handoff.ContainsKey($_) })
    if ($missing.Count -ne 0) { throw "The Service with the mailbox handoff lacks $($missing[0])." }
    $added = @($handoff.Keys | Where-Object { -not $ordinary.ContainsKey($_) })
    if (($added -join '|') -cne ($script:OpenBladePackagedDeploymentAssemblies -join '|')) {
        throw "The mailbox handoff adds unexpected files to the Service: $($added -join ', ')"
    }
}

function Add-OpenBladePublishOutput {
    param(
        [Parameter(Mandatory)][string]$Source,
        [Parameter(Mandatory)][string]$Payload
    )

    # Programs share assemblies. A differing copy means that they come from
    # different builds, so nothing is copied until every shared file agrees.
    $files = Get-OpenBladeFileHashes -Directory $Source
    foreach ($file in $files.GetEnumerator()) {
        $existing = Join-Path $Payload $file.Key
        if ((Test-Path -LiteralPath $existing) -and (Get-OpenBladeLowerSha256 -Path $existing) -cne $file.Value) {
            throw "Two programs of the managed app need different copies of $($file.Key)."
        }
    }
    foreach ($file in $files.Keys) {
        $destination = Join-Path $Payload $file
        [void][IO.Directory]::CreateDirectory((Split-Path -Parent $destination))
        [IO.File]::Copy((Join-Path $Source $file), $destination, $true)
    }
}

function New-OpenBladePackageManagedApp {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Work,
        [Parameter(Mandatory)][string]$Payload,
        [Parameter(Mandatory)][string]$NativePayload,
        [Parameter(Mandatory)][string[]]$PublishArguments,
        [string]$PawnIoInstallerPath
    )

    $source = Join-Path $Repository 'src'
    $framework = $PublishArguments + @('--self-contained', 'false')
    # Every program uses the LocalDev build of the shared assemblies. The ordinary
    # build of the same source has other bytes, so the two cannot be mixed.
    $localDev = (Get-OpenBladeBuildArguments -LocalDev) + $framework
    $programs = @{}
    foreach ($name in @('Service', 'FanStop.Guardian', 'SessionAgent', 'Tray', 'CpuTemperature')) {
        $programs[$name] = Join-Path $Work $name
        Invoke-OpenBladePackagePublish -Project (Join-Path $source "OpenBlade.$name\OpenBlade.$name.csproj") `
            -Output $programs[$name] -Arguments $localDev
        Remove-OpenBladeBrokerStartFiles -Directory $programs[$name]
    }
    # Only its file names are used.
    $ordinaryService = Join-Path $Work 'ordinary'
    Invoke-OpenBladePackagePublish -Project (Join-Path $source 'OpenBlade.Service\OpenBlade.Service.csproj') `
        -Output $ordinaryService -Arguments ((Get-OpenBladeBuildArguments) + $framework)
    Assert-OpenBladeServiceAdditions -Service $programs['Service'] -OrdinaryService $ordinaryService

    foreach ($file in @('openblade_ffi.dll', 'OpenBlade.Native.provenance.json', 'OpenBlade.Native.NOTICE.txt')) {
        Copy-Item -LiteralPath (Join-Path $NativePayload $file) -Destination $Payload
    }
    Add-OpenBladePublishOutput -Source $programs['Service'] -Payload $Payload
    Add-GuardianPublishPayload -Guardian $programs['FanStop.Guardian'] -Payload $Payload
    Add-OpenBladePublishOutput -Source $programs['SessionAgent'] -Payload $Payload
    Add-OpenBladePublishOutput -Source $programs['Tray'] -Payload $Payload
    Add-CpuTemperaturePublishPayload -Helper $programs['CpuTemperature'] -Payload $Payload
    [void](Copy-OpenBladePawnIoPrerequisite -SourcePath $PawnIoInstallerPath -DestinationDirectory $Payload)
    Add-CpuTemperatureLicensePayload -Repository $Repository -Payload $Payload
    Add-WindowsAppRuntimeNotificationResource -Payload $Payload -RuntimeVersion (Get-WindowsAppRuntimeVersionFromAssets `
            -AssetsPath (Join-Path $source 'OpenBlade.Tray\obj\fixtures.Fixtures.l\project.assets.json'))
}

function Add-OpenBladePackageSetup {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Work,
        [Parameter(Mandatory)][string]$Bundle,
        [Parameter(Mandatory)][string[]]$PublishArguments
    )

    # This Setup can install a native epoch from the package.
    $setup = Join-Path $Work 'setup'
    Invoke-OpenBladePackagePublish -Project (Join-Path $Repository 'src\OpenBlade.Setup\OpenBlade.Setup.csproj') -Output $setup `
        -Arguments ((Get-OpenBladeBuildArguments -LocalDev -NativeSetup) + $PublishArguments + @('--self-contained', 'true',
            '--property:PublishSingleFile=true', '--property:IncludeNativeLibrariesForSelfExtract=true', '--property:EnableCompressionInSingleFile=true'))
    Remove-OpenBladeBrokerStartFiles -Directory $setup
    Add-OpenBladePublishOutput -Source $setup -Payload $Bundle
}

function New-OpenBladePackageInstallerUi {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Output
    )

    Invoke-OpenBladePackagePublish -Project (Join-Path $Repository 'build\installer\OpenBlade.Installer.UI\OpenBlade.Installer.UI.csproj') `
        -Output $Output -Arguments ((Get-OpenBladeBuildArguments -LocalDev) + @('--framework', 'net472', '--runtime', 'win-x64',
            '--self-contained', 'false', '--property:DebugType=None', '--property:DebugSymbols=false'))
}

function Assert-OpenBladeManagedBundle {
    param([Parameter(Mandatory)][string]$Bundle)

    $payload = Join-Path $Bundle 'payload'
    if (Test-Path -LiteralPath (Join-Path $payload 'native')) { throw 'The managed app must not have a native folder of its own.' }
    $deployment = @(Get-ChildItem -LiteralPath $Bundle -Recurse -File -Force | Where-Object {
            $name = $_.Name
            @($script:OpenBladeDeploymentFilePatterns | Where-Object { $name -like $_ }).Count -ne 0
        } | ForEach-Object { $_.FullName.Substring($Bundle.Length + 1) } | Sort-Object)
    $named = @($script:OpenBladePackagedDeploymentAssemblies | ForEach-Object { "payload\$_" })
    if (($deployment -join '|') -cne ($named -join '|')) {
        throw "The package may hold only the named development-deployment files, but it holds: $($deployment -join ', ')"
    }
    Assert-ServicePublishPayload -Payload $payload
    Assert-ProductionBundleFootprint -Bundle $Bundle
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
        [Parameter(Mandatory)][psobject]$BuildIdentity
    )

    # Installed programs that disagree on their version count as different builds.
    foreach ($path in @(Get-OpenBladeProgramFiles -Bundle $Bundle) + (Join-Path $Bundle 'payload\openblade_ffi.dll')) {
        $version = Get-OpenBladeProductVersion -Path $path
        if ($version -cne $BuildIdentity.InformationalVersion) {
            throw "$($path.Substring($Bundle.Length + 1)) has version '$version' instead of '$($BuildIdentity.InformationalVersion)'."
        }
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
                    -Compiler $provenance.compiler[0] -PrivatePath @($Repository, $env:USERPROFILE))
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

function New-OpenBladePackageInstaller {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Bundle,
        [Parameter(Mandatory)][string]$Prerequisites,
        [Parameter(Mandatory)][string]$InstallerUi,
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][string]$Output,
        [psobject]$Signer
    )

    $arguments = (Get-OpenBladeBuildArguments -Signer $Signer) + @("--property:OpenBladeBundle=$Bundle",
        "--property:OpenBladePrerequisites=$Prerequisites", '--property:OpenBladeEmbedDotNetRuntime=no',
        "--property:OpenBladeInstallerUi=$InstallerUi", "--property:OpenBladeVersion=$Version")
    & dotnet build (Join-Path $Repository 'build\installer\OpenBlade.Installer.wixproj') @arguments --output $Output | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "The installer build failed with exit code $LASTEXITCODE" }
    $installer = Join-Path $Output 'OpenBlade-Setup.exe'
    if (-not (Test-Path -LiteralPath $installer -PathType Leaf)) { throw 'The installer build produced no OpenBlade-Setup.exe.' }
    return $installer
}

function Invoke-OpenBladeLocalDevManifestSigner {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Installer,
        [Parameter(Mandatory)][psobject]$BuildIdentity,
        [Parameter(Mandatory)][string]$TpmKeyName
    )

    # Signs the manifest with the TPM key and stages it, with the installer, in the
    # fixed inbox. It does not call the broker, which is what installs a package.
    $arguments = Get-OpenBladeBuildArguments
    & dotnet run --project (Join-Path $Repository 'build\tools\OpenBlade.LocalDevDeployment.Tool\OpenBlade.LocalDevDeployment.Tool.csproj') `
        @arguments '--' stage --installer $Installer --version $BuildIdentity.Version `
        --source-revision $BuildIdentity.SourceRevision --key-name $TpmKeyName | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "Signing and staging the LocalDev manifest failed with exit code $LASTEXITCODE" }
}

function Write-OpenBladePackageProvenance {
    param(
        [Parameter(Mandatory)][string]$Directory,
        [Parameter(Mandatory)][psobject]$BuildIdentity,
        [Parameter(Mandatory)][object[]]$Roles,
        [Parameter(Mandatory)][psobject]$Verified,
        [Parameter(Mandatory)][string]$ManifestSigner,
        [psobject]$Signer
    )

    $provenance = [ordered]@{
        schemaVersion = 1; channel = $BuildIdentity.Channel; version = $BuildIdentity.Version; sourceRevision = $BuildIdentity.SourceRevision
        imageSigner = if ($null -ne $Signer) { $Signer.Thumbprint.ToLowerInvariant() } else { $null }
        manifestSigner = $ManifestSigner
        roles = $Roles
        comparedFiles = $Verified.files
        readerLimits = @($Verified.limits)
        files = @(Get-ChildItem -LiteralPath $Directory -File | Sort-Object Name | ForEach-Object {
                [ordered]@{ name = $_.Name; size = $_.Length; sha256 = Get-OpenBladeLowerSha256 -Path $_.FullName }
            })
    }
    [IO.File]::WriteAllText((Join-Path $Directory 'OpenBlade.NativePackage.provenance.json'),
        ($provenance | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))
}

function Publish-OpenBladePackageOutput {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Staged,
        [Parameter(Mandatory)][string]$Output,
        [Parameter(Mandatory)][psobject]$BuildIdentity,
        [Parameter(Mandatory)][string]$ManifestSigner,
        [string]$TpmKeyName
    )

    # Fails when the output folder has appeared since the start.
    [IO.Directory]::Move($Staged, $Output)
    if ($ManifestSigner -ne 'LocalDev') { return }
    # The inbox gets only a package that is complete in its output folder. Without a
    # staged manifest, that folder would name a signer that did not sign.
    try {
        Invoke-OpenBladeLocalDevManifestSigner -Repository $Repository -Installer (Join-Path $Output 'OpenBlade-Setup.exe') `
            -BuildIdentity $BuildIdentity -TpmKeyName $TpmKeyName
    }
    catch {
        $failure = $_
        try { [IO.Directory]::Move($Output, $Staged) }
        catch { Write-Warning "The package was not staged and its folder could not be removed. Delete it yourself: $Output ($($_.Exception.Message))" }
        throw $failure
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

function New-OpenBladeNativePackage {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Output,
        [string]$LocalDevVersion,
        [string]$VcRedistPath,
        [string]$DotNetRuntimePath,
        [string]$PawnIoInstallerPath,
        [string]$ImageSignerThumbprint,
        [string]$SignTool,
        [string]$TimestampUrl = 'http://timestamp.digicert.com',
        [ValidateSet('None', 'LocalDev', 'Stable')][string]$ManifestSigner = 'None',
        [string]$TpmKeyName
    )

    # Refuse a request that cannot succeed before anything is built.
    $watch = [Diagnostics.Stopwatch]::StartNew()
    $outputPath = Resolve-OpenBladePackageOutput -Repository $Repository -Output $Output
    Assert-OpenBladeManifestSigner -ManifestSigner $ManifestSigner -TpmKeyName $TpmKeyName
    $signer = Resolve-OpenBladeImageSigner -Thumbprint $ImageSignerThumbprint -SignTool $SignTool -TimestampUrl $TimestampUrl
    Assert-OpenBladePublicCheckout -Repository $Repository
    $revision = Get-OpenBladePackageRevision -Repository $Repository
    [xml]$properties = Get-Content -LiteralPath (Join-Path $Repository 'Directory.Build.props') -Raw
    if ((Get-OpenBladeDotNetRuntimePrerequisite).Version -cne $properties.SelectSingleNode('//OpenBladeMinimumDotNetRuntimeVersion').InnerText) {
        throw 'The pinned .NET runtime is not the minimum that the product needs.'
    }
    if (-not $LocalDevVersion) { $LocalDevVersion = Get-OpenBladeNextLocalDevBuildVersion }
    $identity = Resolve-OpenBladeBuildIdentity -BaseVersion $properties.SelectSingleNode('//OpenBladeVersion').InnerText `
        -Channel LocalDev -LocalDevVersion $LocalDevVersion -SourceRevision $revision

    # Everything is built below this folder, whose short name leaves room for deep build paths.
    $artifacts = Join-Path $Repository 'artifacts'
    $work = Join-Path $artifacts ('np-' + [guid]::NewGuid().ToString('N').Substring(0, 8))
    $bundle = Join-Path $work 'bundle'
    $payload = Join-Path $bundle 'payload'
    $staged = Join-Path $work 'output'
    $checkout = Enter-OpenBladePackageCheckout -Artifacts $artifacts
    try {
        [void][IO.Directory]::CreateDirectory($payload)
        [void][IO.Directory]::CreateDirectory($staged)
        Assert-OpenBladeOutputMove -Work $work -Output $outputPath
        $prerequisites = Join-Path $work 'prerequisites'
        [void](Copy-OpenBladeVcRedist -SourcePath $VcRedistPath -DestinationDirectory $prerequisites)
        [void](Copy-OpenBladeDotNetRuntime -SourcePath $DotNetRuntimePath -DestinationDirectory $prerequisites)

        # The managed app compiles the hash of its native library in, so that library is signed first.
        $library = Join-Path $work 'ffi'
        Build-OpenBladeNativePayload -Repository $Repository -Output $library -BuildIdentity $identity | Out-Host
        $libraryUnsigned = Get-OpenBladeLowerSha256 -Path (Join-Path $library 'openblade_ffi.dll')
        if ($null -ne $signer) {
            Invoke-OpenBladeImageSigner -Signer $signer -Path (Join-Path $library 'openblade_ffi.dll')
            Update-OpenBladeNativePayloadHash -Payload $library
        }

        $arguments = Get-OpenBladePackagePublishArguments -BuildIdentity $identity -NativePayload $library
        New-OpenBladePackageManagedApp -Repository $Repository -Work $work -Payload $payload -NativePayload $library `
            -PublishArguments $arguments -PawnIoInstallerPath $PawnIoInstallerPath
        Add-OpenBladePackageSetup -Repository $Repository -Work $work -Bundle $bundle -PublishArguments $arguments
        $installerUi = Join-Path $work 'installer-ui'
        New-OpenBladePackageInstallerUi -Repository $Repository -Output $installerUi
        Assert-OpenBladeManagedBundle -Bundle $bundle
        Assert-OpenBladeProgramVersions -Bundle $bundle -BuildIdentity $identity
        if ($null -ne $signer) {
            Invoke-OpenBladeImageSigner -Signer $signer -Path (@(Get-OpenBladeProgramFiles -Bundle $bundle) + @(
                    (Join-Path $payload 'LibreHardwareMonitorLib.dll'), (Join-Path $installerUi 'OpenBlade.Installer.UI.exe')))
        }
        Assert-OpenBladeNativePayload -Payload $payload -Repository $Repository -BuildIdentity $identity `
            -ExpectedUnsignedSha256 $libraryUnsigned -RequireSignature:($null -ne $signer)
        # From here on, only the native folder may be added to the bundle.
        $files = Get-OpenBladeFileHashes -Directory $bundle

        $rolePackage = Join-Path $work 'roles'
        New-OpenBladeNativeRolePackage -Repository $Repository -Output $rolePackage -BuildChannel $identity.Channel -BuildRevision $identity.BuildRevision
        $images = Join-Path $work 'images'
        $roles = @(Get-OpenBladePackageRoles -Repository $Repository -RolePackage $rolePackage -Images $images -Revision $revision `
                -Work $work -Signer $signer)

        # A signature changes the hash of an image, so the inventory is written from the final images.
        $toolDirectory = Join-Path $work 'tool'
        $toolArguments = Get-OpenBladeBuildArguments
        & dotnet build (Join-Path $Repository 'build\tools\OpenBlade.NativeInventory.Tool\OpenBlade.NativeInventory.Tool.csproj') `
            @toolArguments --output $toolDirectory | Out-Host
        if ($LASTEXITCODE -ne 0) { throw 'The native inventory tool could not be built.' }
        $tool = Join-Path $toolDirectory 'OpenBlade.NativeInventory.Tool.dll'
        foreach ($file in @(Invoke-OpenBladeNativeInventoryTool -Tool $tool -Arguments @('write', $images, $bundle, $revision, $identity.Version))) {
            $files.Add($file.path, $file.sha256)
        }

        $installer = New-OpenBladePackageInstaller -Repository $Repository -Bundle $bundle -Prerequisites $prerequisites `
            -InstallerUi $installerUi -Version $identity.BundleVersion -Output (Join-Path $work 'installer') -Signer $signer
        Assert-OpenBladeBundleUnchanged -Bundle $bundle -Expected $files
        $verified = Invoke-OpenBladeNativeInventoryTool -Tool $tool -Arguments @('verify', $installer, $bundle, $revision, $identity.Version)
        Assert-OpenBladePackagedRoles -Roles $roles -Actual @($verified.roles)

        Copy-Item -LiteralPath $installer -Destination $staged
        $checked = Join-Path $staged 'OpenBlade-Setup.exe'
        if ((Get-OpenBladeLowerSha256 -Path $checked) -cne $verified.sha256) { throw 'The installer changed after its check.' }
        Assert-OpenBladeInstallerSignature -Path $checked -Signer $signer
        Get-ChildItem -LiteralPath $rolePackage -File | Where-Object { $_.Extension -ne '.exe' } | Copy-Item -Destination $staged
        Write-OpenBladePackageProvenance -Directory $staged -BuildIdentity $identity -Roles $roles -Verified $verified `
            -ManifestSigner $ManifestSigner -Signer $signer
        if ((Get-OpenBladePackageRevision -Repository $Repository) -cne $revision) { throw 'The source changed during the build.' }
        Publish-OpenBladePackageOutput -Repository $Repository -Staged $staged -Output $outputPath -BuildIdentity $identity `
            -ManifestSigner $ManifestSigner -TpmKeyName $TpmKeyName
    }
    finally {
        Remove-OpenBladePackageWork -Work $work -Artifacts $artifacts
        $checkout.Dispose()
    }

    Write-Host ("Native package {0}: {1} ({2:n0} s)" -f $identity.Version, $outputPath, $watch.Elapsed.TotalSeconds)
    foreach ($limit in @($verified.limits)) {
        Write-Host ('  {0}: {1:n0} of at most {2:n0}' -f $limit.name, $limit.actual, $limit.maximum)
    }
}
