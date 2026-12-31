[CmdletBinding()]
param(
    [ValidateSet('Debug', 'Release')]
    [string]$Configuration = 'Release',
    [string]$VcRedistPath,
    [string]$DotNetRuntimePath,
    [string]$PawnIoInstallerPath,
    [switch]$OfflineInstaller,
    [string]$SigningThumbprint,
    [string]$SignTool,
    [string]$MakeAppx,
    [string]$TimestampUrl = 'http://timestamp.digicert.com',
    [switch]$VerifyPrivacyPolicy,
    # Pull-request CI skips Microsoft Store readiness authoring; release and
    # local publication keep producing OpenBlade-Store-Readiness.json.
    [switch]$SkipStoreReadiness,
    # Adds the native role images and their inventory to the installer. Off for every
    # release until Setup can install them; see docs/windows-native-package-build.md.
    [switch]$NativeRoles,
    [ValidateSet('Stable', 'Nightly', 'LocalDev')]
    [string]$BuildChannel = 'Stable',
    [ValidateRange(0, 65535)]
    [int]$BuildRevision = 0,
    [string]$LocalDevVersion,
    [string]$SourceRevision,
    [string]$WorkflowRunId,
    [switch]$ThermalExternalDriftValidation,
    [switch]$CpuVoltageValidation
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent $PSScriptRoot
$artifacts = [IO.Path]::GetFullPath((Join-Path $repository 'artifacts'))
. (Join-Path $PSScriptRoot 'PublishPayloadValidation.ps1')
. (Join-Path $PSScriptRoot 'InstallerValidation.ps1')
. (Join-Path $PSScriptRoot 'InstallerPrerequisites.ps1')
. (Join-Path $PSScriptRoot 'ManagedBuild.ps1')
. (Join-Path $PSScriptRoot 'StoreSubmissionValidation.ps1')
. (Join-Path $PSScriptRoot 'BuildIdentity.ps1')
. (Join-Path $PSScriptRoot 'SparsePackageIdentity.ps1')
. (Join-Path $PSScriptRoot 'NativePayload.ps1')
if ($NativeRoles) { . (Join-Path $PSScriptRoot 'NativeBundle.ps1') }

& (Join-Path $PSScriptRoot 'Verify-Branding.ps1') -Repository $repository
if ($LASTEXITCODE -ne 0) {
    throw "OpenBlade branding verification failed with exit code $LASTEXITCODE"
}

$bundle = [IO.Path]::GetFullPath((Join-Path $artifacts 'win-x64\OpenBlade'))
$installer = [IO.Path]::GetFullPath((Join-Path $artifacts 'win-x64\OpenBlade-Setup.exe'))
$storeReadiness = [IO.Path]::GetFullPath((
    Join-Path $artifacts 'win-x64\OpenBlade-Store-Readiness.json'))
$nightlyMetadata = [IO.Path]::GetFullPath((
    Join-Path $artifacts 'win-x64\OpenBlade-Nightly.json'))
$nightlyChecksum = [IO.Path]::GetFullPath((
    Join-Path $artifacts 'win-x64\OpenBlade-Setup.exe.sha256'))
$developerTools = [IO.Path]::GetFullPath((Join-Path $artifacts 'win-x64\OpenBlade.DeveloperTools'))
$nativeRecords = [IO.Path]::GetFullPath((Join-Path $artifacts 'win-x64\OpenBlade.NativeRoles'))
$stagingRoot = [IO.Path]::GetFullPath((Join-Path $artifacts ('.staging\' + [Guid]::NewGuid().ToString('N'))))
$stagingBundle = Join-Path $stagingRoot 'OpenBlade'
$stagingDeveloperTools = Join-Path $stagingRoot 'OpenBlade.DeveloperTools'
$stagingGuardian = Join-Path $stagingRoot 'OpenBlade.FanStop.Guardian'
$stagingCpuTemperature = Join-Path $stagingRoot 'OpenBlade.CpuTemperature'
$stagingInstallerOutput = Join-Path $stagingRoot 'installer'
$stagingInstallerUi = Join-Path $stagingRoot 'installer-ui'
$stagingUpgradeProbeOutput = Join-Path $stagingRoot 'installer-upgrade-probe'
$stagingUpgradeProbe = Join-Path $stagingUpgradeProbeOutput 'OpenBlade-Setup.exe'
$stagingUpgradeProbeObj = (
    Join-Path $stagingRoot 'installer-upgrade-probe-obj').TrimEnd(
        [IO.Path]::DirectorySeparatorChar) + [IO.Path]::DirectorySeparatorChar
$stagingPrerequisites = Join-Path $stagingRoot 'prerequisites'
$stagingInstaller = Join-Path $stagingInstallerOutput 'OpenBlade-Setup.exe'
$stagingStoreReadiness = Join-Path $stagingRoot 'OpenBlade-Store-Readiness.json'
$stagingNightlyMetadata = Join-Path $stagingRoot 'OpenBlade-Nightly.json'
$stagingNightlyChecksum = Join-Path $stagingRoot 'OpenBlade-Setup.exe.sha256'
$stagingNativeRecords = Join-Path $stagingRoot 'OpenBlade.NativeRoles'
# The short name leaves room for the deep paths of the native build.
$nativeWork = Join-Path $artifacts ('np-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
$payload = Join-Path $stagingBundle 'payload'

function Assert-SafeArtifactPath {
    param([Parameter(Mandatory)][string]$Path)

    $candidate = [IO.Path]::GetFullPath($Path).TrimEnd([IO.Path]::DirectorySeparatorChar)
    $root = $artifacts.TrimEnd([IO.Path]::DirectorySeparatorChar)
    $prefix = $root + [IO.Path]::DirectorySeparatorChar
    if (-not $candidate.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Refusing to modify path outside the artifacts directory: $candidate"
    }
}

function Invoke-CheckedPublish {
    param(
        [Parameter(Mandatory)][string]$Project,
        [Parameter(Mandatory)][string]$Output,
        [string[]]$AdditionalArguments = @()
    )

    & dotnet publish $Project @publishArguments @AdditionalArguments --output $Output
    if ($LASTEXITCODE -ne 0) {
        throw "dotnet publish failed with exit code $LASTEXITCODE for $Project"
    }
}

Assert-SafeArtifactPath -Path $bundle
Assert-SafeArtifactPath -Path $installer
Assert-SafeArtifactPath -Path $storeReadiness
Assert-SafeArtifactPath -Path $nightlyMetadata
Assert-SafeArtifactPath -Path $nightlyChecksum
Assert-SafeArtifactPath -Path $developerTools
Assert-SafeArtifactPath -Path $nativeRecords
Assert-SafeArtifactPath -Path $stagingRoot

[xml]$buildProperties = Get-Content -LiteralPath (Join-Path $repository 'Directory.Build.props')
$openBladeVersionNode = $buildProperties.SelectSingleNode(
    '/Project/PropertyGroup/OpenBladeVersion')
if ($null -eq $openBladeVersionNode -or
    [string]::IsNullOrWhiteSpace($openBladeVersionNode.InnerText)) {
    throw 'Directory.Build.props does not define OpenBladeVersion.'
}
$buildIdentity = Resolve-OpenBladeBuildIdentity `
    -BaseVersion $openBladeVersionNode.InnerText `
    -Channel $BuildChannel `
    -BuildRevision $BuildRevision `
    -LocalDevVersion $LocalDevVersion `
    -SourceRevision $SourceRevision

if ($SkipStoreReadiness -and $VerifyPrivacyPolicy) {
    throw 'Privacy-policy verification is part of Store readiness and cannot be skipped with it.'
}

if ($NativeRoles) {
    if ($buildIdentity.Channel -eq 'LocalDev') { throw 'Use Publish-NativePackage.ps1 for a LocalDev installer with the native roles.' }
    if ($OfflineInstaller) { throw 'The size of an offline installer with the native roles is not known yet. Leave out -OfflineInstaller.' }
    if (-not $SkipStoreReadiness) { throw 'The Store package cannot have the native roles yet. Add -SkipStoreReadiness.' }
    if (-not [string]::IsNullOrWhiteSpace($SigningThumbprint)) { throw 'An installer with the native roles cannot be signed yet. Leave out -SigningThumbprint.' }
    Assert-OpenBladePublicCheckout -Repository $repository
    $nativeRevision = Get-OpenBladePackageRevision -Repository $repository
}

if ($ThermalExternalDriftValidation -and $buildIdentity.Channel -ne 'LocalDev') {
    throw 'Thermal external-drift validation installers are restricted to the LocalDev channel.'
}
if ($ThermalExternalDriftValidation -and $SourceRevision -notmatch '^[0-9a-fA-F]{40}$') {
    throw 'Thermal external-drift validation installers require an exact source revision.'
}

if ($CpuVoltageValidation) {
    if ($buildIdentity.Channel -ne 'LocalDev' -or $SourceRevision -notmatch '^[0-9a-fA-F]{40}$') {
        throw 'CPU voltage validation installers require LocalDev and an exact source revision.'
    }
    if ($ThermalExternalDriftValidation) {
        throw 'CPU voltage validation cannot be combined with thermal external-drift validation.'
    }
    $validationHead = (& git -C $repository rev-parse HEAD).Trim()
    if ($LASTEXITCODE -ne 0 -or $validationHead -ne $SourceRevision) {
        throw 'CPU voltage validation requires SourceRevision to match the current checkout HEAD.'
    }
    $validationChanges = & git -C $repository status --porcelain
    if ($LASTEXITCODE -ne 0 -or -not [string]::IsNullOrWhiteSpace(($validationChanges -join "`n"))) {
        throw 'CPU voltage validation publication requires a clean source checkout, including nonignored untracked files.'
    }
    $buildIdentity.InformationalVersion = "$($buildIdentity.Version)+voltage-validation.$($buildIdentity.SourceRevision.Substring(0, 8).ToLowerInvariant())"
}

function Invoke-OpenBladeSigning {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][string]$ResolvedSignTool
    )

    & $ResolvedSignTool sign `
        /sha1 $SigningThumbprint `
        /fd SHA256 `
        /tr $TimestampUrl `
        /td SHA256 `
        $Path
    if ($LASTEXITCODE -ne 0) {
        throw "Authenticode signing failed with exit code $LASTEXITCODE for $Path"
    }
}
$publishArguments = @(
    '--configuration', $Configuration,
    '--property:OpenBladePadlessHyperBoostLifecycleValidation=false',
    '--property:OpenBladeNativeStatusIntegration=false'
) + $script:OpenBladeManagedSwitchesOff
# Every project must use the same profile: Protocol is shared by service and tools.
if ($CpuVoltageValidation) {
    $publishArguments += '--property:OpenBladeCpuVoltageValidation=true', "--property:SourceRevision=$SourceRevision"
}
else {
    $publishArguments += '--property:OpenBladeCpuVoltageValidation=false'
}
# Here only Setup and the installer window have a LocalDev build, and only in that channel.
$localDevOff = '--property:OpenBladeLocalDevDeployment=false'
$installedPublishArguments = @('--self-contained', 'false', $localDevOff)
$serviceValidationArguments = @(
    if ($ThermalExternalDriftValidation) {
        '--property:OpenBladeThermalExternalDriftValidation=true',
        "--property:SourceRevision=$SourceRevision"
    }
    else {
        '--property:OpenBladeThermalExternalDriftValidation=false'
    }
)
$setupPublishArguments = Get-OpenBladeSetupArguments
$installerUiPublishArguments = (Get-OpenBladeInstallerUiArguments) + $script:OpenBladeManagedSwitchesOff
if ($buildIdentity.Channel -eq 'LocalDev') {
    $setupPublishArguments += '--property:OpenBladeLocalDevDeployment=true'
    $installerUiPublishArguments += '--property:OpenBladeLocalDevDeployment=true'
}
else {
    $setupPublishArguments += $localDevOff
    $installerUiPublishArguments += $localDevOff
}
$signingEnabled = -not [string]::IsNullOrWhiteSpace($SigningThumbprint)
$resolvedSignTool = $null
if ($signingEnabled) {
    if ([string]::IsNullOrWhiteSpace($SignTool)) {
        $signToolCommand = Get-Command 'signtool.exe' -ErrorAction Stop
        $resolvedSignTool = $signToolCommand.Source
    }
    else {
        $resolvedSignTool = [IO.Path]::GetFullPath($SignTool)
        if (-not (Test-Path -LiteralPath $resolvedSignTool -PathType Leaf)) {
            throw "The requested SignTool executable is missing: $resolvedSignTool"
        }
    }
}

try {
    New-Item -ItemType Directory -Path $payload -Force | Out-Null

    # Sign the native component before compiling its hash into Core.Native.
    $nativeOutput = Join-Path $stagingRoot 'native'
    Build-OpenBladeNativePayload -Repository $repository -Output $nativeOutput -BuildIdentity $buildIdentity
    $nativeUnsignedSha256 = (Get-FileHash -LiteralPath (Join-Path $nativeOutput 'openblade_ffi.dll') -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($signingEnabled) {
        Invoke-OpenBladeSigning -Path (Join-Path $nativeOutput 'openblade_ffi.dll') -ResolvedSignTool $resolvedSignTool
        Update-OpenBladeNativePayloadHash -Payload $nativeOutput
    }
    Assert-OpenBladeNativePayload -Payload $nativeOutput -Repository $repository `
        -BuildIdentity $buildIdentity -ExpectedUnsignedSha256 $nativeUnsignedSha256 -RequireSignature:$signingEnabled
    $publishArguments += Get-OpenBladeManagedProgramArguments -BuildIdentity $buildIdentity -NativePayload $nativeOutput
    Copy-OpenBladeNativeLibrary -NativePayload $nativeOutput -Payload $payload
    & (Join-Path $repository 'rust/Compare-Shadow.ps1') -LibraryPath (Join-Path $payload 'openblade_ffi.dll') `
        -Configuration $Configuration -NativePayloadDirectory $nativeOutput
    if ($LASTEXITCODE -ne 0) { throw 'Developer native shadow comparison failed.' }

    Invoke-CheckedPublish (Join-Path $repository 'src\OpenBlade.Service\OpenBlade.Service.csproj') `
        $payload ($installedPublishArguments + $serviceValidationArguments)
    Invoke-CheckedPublish (Join-Path $repository 'src\OpenBlade.FanStop.Guardian\OpenBlade.FanStop.Guardian.csproj') `
        $stagingGuardian ($installedPublishArguments + $serviceValidationArguments)
    Add-GuardianPublishPayload -Guardian $stagingGuardian -Payload $payload
    Invoke-CheckedPublish (Join-Path $repository 'src\OpenBlade.SessionAgent\OpenBlade.SessionAgent.csproj') `
        $payload $installedPublishArguments
    Invoke-CheckedPublish (Join-Path $repository 'src\OpenBlade.Tray\OpenBlade.Tray.csproj') `
        $payload $installedPublishArguments
    Invoke-CheckedPublish (Join-Path $repository 'src\OpenBlade.CpuTemperature\OpenBlade.CpuTemperature.csproj') `
        $stagingCpuTemperature $installedPublishArguments
    Complete-OpenBladeManagedPayload -Repository $repository -Payload $payload -CpuTemperature $stagingCpuTemperature `
        -TrayAssets (Join-Path $repository 'src\OpenBlade.Tray\obj\project.assets.json') -PawnIoInstallerPath $PawnIoInstallerPath
    # Protocol is shared by the installed service and the capture validator.
    # Publish both with identical debug/satellite properties so a clean build
    # cannot produce byte-different Protocol assemblies solely because one
    # contains a portable-PDB debug directory.
    Invoke-CheckedPublish (Join-Path $repository 'src\OpenBlade.Capture\OpenBlade.Capture.csproj') `
        $stagingDeveloperTools @('--self-contained', 'true', $localDevOff)
    # Capture carries the same native DLL and must retain its provenance and notices.
    foreach ($nativeMetadata in @('OpenBlade.Native.provenance.json', 'OpenBlade.Native.NOTICE.txt')) {
        Copy-Item -LiteralPath (Join-Path $nativeOutput $nativeMetadata) -Destination (Join-Path $stagingDeveloperTools $nativeMetadata)
    }
    Invoke-CheckedPublish (Join-Path $repository 'src\OpenBlade.Setup\OpenBlade.Setup.csproj') `
        $stagingBundle $setupPublishArguments
    $forbiddenDevelopmentPayload = Get-ChildItem `
        -LiteralPath $stagingBundle `
        -Recurse `
        -File `
        -Force | Where-Object {
            $_.Name -like 'OpenBlade.DeploymentBroker.*' -or
            $_.Name -like 'OpenBlade.DeploymentClient.*' -or
            $_.Name -like 'OpenBlade.DevelopmentDeployment.Setup.*' -or
            $_.Name -like 'OpenBlade.LocalDevDeployment.Tool.*' -or
            $_.Name -eq 'OpenBlade.Deployment.dll' -or
            $_.Name -in @(
                'OpenBlade.LocalDevDeployment.json',
                'OpenBlade-Local-Dev-Deployment.json',
                'OpenBlade-Local-Dev-Deployment.sig')
        } | Select-Object -First 1
    if ($null -ne $forbiddenDevelopmentPayload) {
        throw "Release publishing contains local-development deployment artifact '$($forbiddenDevelopmentPayload.FullName)'."
    }
    $installerUiProject = Join-Path $repository (
        'build\installer\OpenBlade.Installer.UI\OpenBlade.Installer.UI.csproj')
    $installerUiTestProject = Join-Path $repository (
        'build\installer\OpenBlade.Installer.UI.Tests\OpenBlade.Installer.UI.Tests.csproj')
    & dotnet test $installerUiTestProject `
        --configuration $Configuration `
        --framework net472 `
        --runtime win-x64 `
        --property:NuGetAudit=false
    if ($LASTEXITCODE -ne 0) {
        throw "OpenBlade installer UI tests failed with exit code $LASTEXITCODE"
    }
    & dotnet publish $installerUiProject `
        --configuration $Configuration `
        --property:NuGetAudit=false `
        @installerUiPublishArguments `
        --output $stagingInstallerUi
    if ($LASTEXITCODE -ne 0) {
        throw "OpenBlade installer UI publish failed with exit code $LASTEXITCODE"
    }

    $captureExecutable = Join-Path $stagingDeveloperTools 'OpenBlade.Capture.exe'
    if (-not (Test-Path -LiteralPath $captureExecutable -PathType Leaf)) {
        throw "OpenBlade developer-tools artifact is missing: $captureExecutable"
    }

    Assert-LightingValidationProtocolPair `
        -ServicePayload $payload `
        -DeveloperTools $stagingDeveloperTools

    Assert-ProductionBundleFootprint -Bundle $stagingBundle
    [void](Copy-OpenBladeVcRedist `
        -SourcePath $VcRedistPath `
        -DestinationDirectory $stagingPrerequisites)
    $dotNetPrerequisite = Get-OpenBladeDotNetRuntimePrerequisite
    if ($dotNetPrerequisite.Version -ne [string]$buildProperties.SelectSingleNode('/Project/PropertyGroup/OpenBladeMinimumDotNetRuntimeVersion').InnerText) {
        throw 'The pinned .NET prerequisite and product runtime minimum do not match.'
    }
    [void](Copy-OpenBladeDotNetRuntime `
        -SourcePath $DotNetRuntimePath `
        -DestinationDirectory $stagingPrerequisites)
    $embedDotNetRuntime = if ($OfflineInstaller) { 'yes' } else { 'no' }

    if ($signingEnabled) {
        foreach ($file in Get-ChildItem -LiteralPath $stagingBundle -Recurse -File |
            Where-Object {
                ($_.Extension -in @('.exe', '.dll')) -and
                ($_.Name.StartsWith('OpenBlade.', [StringComparison]::Ordinal) -or
                    $_.FullName -ceq (Join-Path $payload 'LibreHardwareMonitorLib.dll'))
            }) {
            Invoke-OpenBladeSigning -Path $file.FullName -ResolvedSignTool $resolvedSignTool
        }
        Invoke-OpenBladeSigning `
            -Path (Join-Path $stagingInstallerUi 'OpenBlade.Installer.UI.exe') `
            -ResolvedSignTool $resolvedSignTool
    }

    # Native signing precedes managed compilation. Verify both final copies against
    # that fixed manifest; never rewrite its hash to bless changed payload bytes.
    foreach ($nativePayload in @($payload, $stagingDeveloperTools)) {
        Assert-OpenBladeNativePayload -Payload $nativePayload -Repository $repository `
            -BuildIdentity $buildIdentity -ExpectedUnsignedSha256 $nativeUnsignedSha256 -RequireSignature:$signingEnabled
    }
    & (Join-Path $repository 'tests/Build.Tests/NativePayload.Tests.ps1') -Payload $payload -DeveloperTools $stagingDeveloperTools

    if ($NativeRoles) {
        # The managed programs above stay those of an ordinary release. How they trust and
        # install the roles belongs to them, not to this script.
        Assert-OpenBladeProgramVersions -Bundle $stagingBundle -BuildIdentity $buildIdentity -Revision $nativeRevision
        $native = Add-OpenBladeNativeRoles -Repository $repository -Work $nativeWork -Bundle $stagingBundle `
            -BuildIdentity $buildIdentity -Revision $nativeRevision
    }

    New-Item -ItemType Directory -Path $stagingInstallerOutput -Force | Out-Null
    $installerBuildArguments = @(
        'build',
        (Join-Path $repository 'build\installer\OpenBlade.Installer.wixproj'),
        '--configuration', $Configuration,
        '--property:NuGetAudit=false',
        "--property:OpenBladeBundle=$stagingBundle",
        "--property:OpenBladePrerequisites=$stagingPrerequisites",
        "--property:OpenBladeEmbedDotNetRuntime=$embedDotNetRuntime",
        "--property:OpenBladeInstallerUi=$stagingInstallerUi",
        "--property:OpenBladeVersion=$($buildIdentity.BundleVersion)",
        '--output', $stagingInstallerOutput
    )
    if ($signingEnabled) {
        $installerBuildArguments += @(
            '--property:SignOutput=true',
            "--property:OpenBladeSigningThumbprint=$SigningThumbprint",
            "--property:OpenBladeSignTool=$resolvedSignTool",
            "--property:OpenBladeTimestampUrl=$TimestampUrl"
        )
    }
    & dotnet @installerBuildArguments
    if ($LASTEXITCODE -ne 0) {
        throw "OpenBlade installer build failed with exit code $LASTEXITCODE"
    }
    if ($NativeRoles) { $nativeVerified = Assert-OpenBladeNativeBundle -Native $native -Installer $stagingInstaller }

    Assert-OpenBladeInstallerBundle `
        -Installer $stagingInstaller `
        -PublishedBundle $stagingBundle `
        -InstallerProject (Join-Path $repository 'build\installer\OpenBlade.Installer.wixproj') `
        -ExpectedVersion $buildIdentity.BundleVersion `
        -OfflineInstaller:$OfflineInstaller `
        -ValidationRoot (Join-Path $stagingRoot 'installer-validation') `
        -PermittedRoot $artifacts

    $parsedVersion = [Version]$buildIdentity.BundleVersion
    $upgradeProbeVersion = '{0}.{1}.{2}' -f @(
        $parsedVersion.Major,
        $parsedVersion.Minor,
        ($parsedVersion.Build + 1))
    New-Item -ItemType Directory -Path $stagingUpgradeProbeOutput -Force | Out-Null
    & dotnet build (Join-Path $repository 'build\installer\OpenBlade.Installer.wixproj') `
        --configuration $Configuration `
        --property:NuGetAudit=false `
        --property:OpenBladeBundle=$stagingBundle `
        --property:OpenBladePrerequisites=$stagingPrerequisites `
        --property:OpenBladeEmbedDotNetRuntime=$embedDotNetRuntime `
        --property:OpenBladeInstallerUi=$stagingInstallerUi `
        --property:OpenBladeVersion=$upgradeProbeVersion `
        --property:BaseIntermediateOutputPath=$stagingUpgradeProbeObj `
        --property:MSBuildProjectExtensionsPath=$stagingUpgradeProbeObj `
        --output $stagingUpgradeProbeOutput
    if ($LASTEXITCODE -ne 0) {
        throw "OpenBlade upgrade-identity probe build failed with exit code $LASTEXITCODE"
    }
    Assert-OpenBladeInstallerBundle `
        -Installer $stagingUpgradeProbe `
        -PublishedBundle $stagingBundle `
        -InstallerProject (Join-Path $repository 'build\installer\OpenBlade.Installer.wixproj') `
        -ExpectedVersion $upgradeProbeVersion `
        -OfflineInstaller:$OfflineInstaller `
        -ValidationRoot (Join-Path $stagingRoot 'upgrade-probe-validation') `
        -PermittedRoot $artifacts

    if (-not $SkipStoreReadiness) {
        Write-OpenBladeStoreReadinessReport `
            -Bundle $stagingBundle `
            -Installer $stagingInstaller `
            -ReportPath $stagingStoreReadiness `
            -RequireSignatures:$signingEnabled `
            -OfflineInstaller:$OfflineInstaller `
            -VerifyPrivacyPolicy:$VerifyPrivacyPolicy | Out-Null
    }

    if ($buildIdentity.Channel -eq 'Nightly') {
        Write-OpenBladeNightlyArtifactMetadata `
            -Installer $stagingInstaller `
            -MetadataPath $stagingNightlyMetadata `
            -ChecksumPath $stagingNightlyChecksum `
            -BuildIdentity $buildIdentity `
            -WorkflowRunId $WorkflowRunId | Out-Null
    }

    if ($NativeRoles) {
        New-Item -ItemType Directory -Path $stagingNativeRecords | Out-Null
        Save-OpenBladeNativeRecord -Native $native -Verified $nativeVerified -Installer $stagingInstaller -Directory $stagingNativeRecords
        if ((Get-OpenBladePackageRevision -Repository $repository) -cne $nativeRevision) { throw 'The source changed during the build.' }
    }

    # A managed installer must not lie beside the native records of an earlier run. They go first and
    # in one step: if a file of them is in use, the build stops here and the earlier output is whole.
    # Move-Item would move the other files one by one.
    if (Test-Path -LiteralPath $nativeRecords) {
        [IO.Directory]::Move($nativeRecords, (Join-Path $stagingRoot 'earlier-records'))
    }

    Complete-ValidatedBundleReplacement `
        -StagingBundle $stagingBundle `
        -Bundle $bundle `
        -PermittedRoot $artifacts

    if (Test-Path -LiteralPath $developerTools) {
        Remove-ValidatedPublishPath -Path $developerTools -PermittedRoot $artifacts
    }
    New-Item -ItemType Directory -Path (Split-Path -Parent $developerTools) -Force | Out-Null
    Move-Item -LiteralPath $stagingDeveloperTools -Destination $developerTools

    if (Test-Path -LiteralPath $installer) {
        Remove-ValidatedPublishPath -Path $installer -PermittedRoot $artifacts
    }
    Move-Item -LiteralPath $stagingInstaller -Destination $installer

    # Always remove the previous report so a skipped run cannot leave a stale one.
    if (Test-Path -LiteralPath $storeReadiness) {
        Remove-ValidatedPublishPath -Path $storeReadiness -PermittedRoot $artifacts
    }
    if (-not $SkipStoreReadiness) {
        Move-Item -LiteralPath $stagingStoreReadiness -Destination $storeReadiness
    }

    if ($NativeRoles) { Move-Item -LiteralPath $stagingNativeRecords -Destination $nativeRecords }

    foreach ($nightlyArtifact in @($nightlyMetadata, $nightlyChecksum)) {
        if (Test-Path -LiteralPath $nightlyArtifact) {
            Remove-ValidatedPublishPath -Path $nightlyArtifact -PermittedRoot $artifacts
        }
    }
    if ($buildIdentity.Channel -eq 'Nightly') {
        Move-Item -LiteralPath $stagingNightlyMetadata -Destination $nightlyMetadata
        Move-Item -LiteralPath $stagingNightlyChecksum -Destination $nightlyChecksum
    }
}
finally {
    if (Test-Path -LiteralPath $stagingRoot) {
        Remove-ValidatedPublishPath -Path $stagingRoot -PermittedRoot $artifacts
    }
    if ($NativeRoles -and (Test-Path -LiteralPath $nativeWork)) { Remove-OpenBladePackageWork -Work $nativeWork -Artifacts $artifacts }
}

Write-Host "Production bundle created at $bundle"
Write-Host "Graphical production installer created at $installer"
if ($SkipStoreReadiness) {
    Write-Host 'Microsoft Store readiness authoring was skipped.'
}
else {
    Write-Host "Microsoft Store readiness report created at $storeReadiness"
}
Write-Host "Self-contained developer tools created at $developerTools"
if ($buildIdentity.Channel -eq 'Nightly') {
    Write-Host "Nightly build metadata created at $nightlyMetadata"
    Write-Host "Nightly installer checksum created at $nightlyChecksum"
}
if ($NativeRoles) {
    Write-Host "Native role notice, sources and provenance created at $nativeRecords"
    Write-OpenBladeReaderLimits -Verified $nativeVerified
}
