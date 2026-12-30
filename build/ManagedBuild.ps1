Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

# The rules by which the managed app is built. Publish.ps1 and NativePackage.ps1 both
# take them from here, so a managed file is built in the same way for both.
. (Join-Path $PSScriptRoot 'PawnIoPrerequisite.ps1')
. (Join-Path $PSScriptRoot 'WindowsAppRuntimeNotificationResource.ps1')

# MSBuild takes a property from the environment when the command line does not give
# it. These belong to tests and to development, so no published program may have them.
$script:OpenBladeManagedSwitchesOff = @(
    '--property:OpenBladeNativePackageTests=false',
    '--property:OpenBladeCandidateReceiptFixture=false',
    '--property:OpenBladePackageProofFixture=false',
    '--property:OpenBladeScratchNativeReceiver=false',
    '--property:OpenBladeAlgorithmTestImport=false',
    '--property:OpenBladeDeveloperHarness=false',
    '--property:OpenBladeLocalizationPreview=false',
    # qps-ploc remains a development-only qualifier and satellite resource.
    '--property:OpenBladeIncludePseudoLocalization=false')

function Get-OpenBladeManagedVersionArguments {
    param([Parameter(Mandatory)][psobject]$BuildIdentity)

    # Stable gives no version, so the SDK writes X.Y.Z+<whole revision>. The broker accepts
    # native images only beside managed programs with that text.
    if ($BuildIdentity.Channel -eq 'Stable') { return @() }
    return @(
        "--property:Version=$($BuildIdentity.Version)",
        "--property:AssemblyVersion=$($BuildIdentity.AssemblyVersion)",
        "--property:FileVersion=$($BuildIdentity.FileVersion)",
        "--property:InformationalVersion=$($BuildIdentity.InformationalVersion)",
        '--property:IncludeSourceRevisionInInformationalVersion=false')
}

function Get-OpenBladeManagedProductVersion {
    param(
        [Parameter(Mandatory)][psobject]$BuildIdentity,
        [Parameter(Mandatory)][string]$Revision
    )

    # The text that a program built with the arguments above carries.
    if ($BuildIdentity.Channel -eq 'Stable') { return "$($BuildIdentity.Version)+$Revision" }
    return $BuildIdentity.InformationalVersion
}

function Get-OpenBladeManagedProgramArguments {
    param(
        [Parameter(Mandatory)][psobject]$BuildIdentity,
        [Parameter(Mandatory)][string]$NativePayload
    )

    # For every program below src. The programs share assemblies, which must have the
    # same bytes, so they also share these options.
    return @(
        '--runtime', 'win-x64',
        '--property:PublishTrimmed=false',
        '--property:DebugType=None',
        '--property:DebugSymbols=false',
        # Keep only the supported production cultures.
        '--property:SatelliteResourceLanguages=en-US%3Bzh-CN%3Bru-RU',
        "--property:OpenBladeNativePayloadDirectory=$NativePayload",
        '--property:OpenBladeNativeDevelopmentBuild=false'
    ) + @(Get-OpenBladeManagedVersionArguments -BuildIdentity $BuildIdentity)
}

function Get-OpenBladeSetupArguments {
    # Setup is one file that needs no installed .NET.
    return @(
        '--self-contained', 'true',
        '--property:PublishSingleFile=true',
        '--property:IncludeNativeLibrariesForSelfExtract=true',
        '--property:EnableCompressionInSingleFile=true')
}

function Get-OpenBladeInstallerUiArguments {
    # The installer window runs before .NET is installed, on the .NET Framework of Windows.
    return @(
        '--framework', 'net472',
        '--runtime', 'win-x64',
        '--self-contained', 'false',
        '--property:DebugType=None',
        '--property:DebugSymbols=false')
}

function Copy-OpenBladeNativeLibrary {
    param(
        [Parameter(Mandatory)][string]$NativePayload,
        [Parameter(Mandatory)][string]$Payload
    )

    foreach ($file in @('openblade_ffi.dll', 'OpenBlade.Native.provenance.json', 'OpenBlade.Native.NOTICE.txt')) {
        Copy-Item -LiteralPath (Join-Path $NativePayload $file) -Destination (Join-Path $Payload $file)
    }
}

function Complete-OpenBladeManagedPayload {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Payload,
        [Parameter(Mandatory)][string]$CpuTemperature,
        [Parameter(Mandatory)][string]$TrayAssets,
        [string]$PawnIoInstallerPath
    )

    # After the Service, the guardian, the Session Agent and the Tray are in the payload.
    Add-CpuTemperaturePublishPayload -Helper $CpuTemperature -Payload $Payload
    [void](Copy-OpenBladePawnIoPrerequisite -SourcePath $PawnIoInstallerPath -DestinationDirectory $Payload)
    Add-CpuTemperatureLicensePayload -Repository $Repository -Payload $Payload
    Add-WindowsAppRuntimeNotificationResource -Payload $Payload `
        -RuntimeVersion (Get-WindowsAppRuntimeVersionFromAssets -AssetsPath $TrayAssets)
}
