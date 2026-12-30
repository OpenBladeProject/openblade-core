[CmdletBinding()]
param()

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. (Join-Path $repository 'build/BuildIdentity.ps1')
. (Join-Path $repository 'build/ManagedBuild.ps1')
. (Join-Path $repository 'build/CiBuildScope.ps1')

function Assert-Same([object[]]$Actual, [object[]]$Expected, [string]$Message) {
    if (($Actual -join "`n") -cne ($Expected -join "`n")) { throw "$Message`nExpected:`n$($Expected -join "`n")`nActual:`n$($Actual -join "`n")" }
}

function Write-Fixture([string]$Path, [string]$Text) {
    [void][IO.Directory]::CreateDirectory((Split-Path -Parent $Path))
    [IO.File]::WriteAllText($Path, $Text)
}

# Runs Publish.ps1 itself in a copy of the build folder. What it builds, downloads or
# inspects is replaced by the functions below, so only its own steps are left.
$revision = '1234567890123456789012345678901234567890'
$testRoot = Join-Path ([IO.Path]::GetTempPath()) ('openblade-managed-build-' + [guid]::NewGuid().ToString('N'))
$repo = Join-Path $testRoot 'repository'
$stubs = {
    function Build-OpenBladeNativePayload { param([string]$Repository, [string]$Output, [psobject]$BuildIdentity)
        foreach ($name in @('openblade_ffi.dll', 'OpenBlade.Native.provenance.json', 'OpenBlade.Native.NOTICE.txt')) { Write-Fixture (Join-Path $Output $name) $name }
    }
    function Assert-OpenBladeNativePayload { param([string]$Payload, [string]$Repository, [psobject]$BuildIdentity, [string]$ExpectedUnsignedSha256, [switch]$RequireSignature) }
    function Copy-OpenBladeVcRedist { param([string]$SourcePath, [string]$DestinationDirectory) }
    function Copy-OpenBladeDotNetRuntime { param([string]$SourcePath, [string]$DestinationDirectory) }
    function Copy-OpenBladePawnIoPrerequisite { param([string]$SourcePath, [string]$DestinationDirectory) Write-Fixture (Join-Path $DestinationDirectory 'PawnIO_setup.exe') $SourcePath }
    function Add-CpuTemperatureLicensePayload { param([string]$Repository, [string]$Payload) Write-Fixture (Join-Path $Payload 'licenses\source.zip') '' }
    function Get-WindowsAppRuntimeVersionFromAssets { param([string]$AssetsPath)
        if ($AssetsPath -cne (Join-Path $repo 'src\OpenBlade.Tray\obj\project.assets.json')) { throw "The Tray assets come from $AssetsPath." }
        '2.0'
    }
    function Add-WindowsAppRuntimeNotificationResource { param([string]$Payload, [string]$RuntimeVersion) Write-Fixture (Join-Path $Payload 'Microsoft.WindowsAppRuntime.Insights.Resource.dll') $RuntimeVersion }
    function Assert-LightingValidationProtocolPair { param([string]$ServicePayload, [string]$DeveloperTools) }
    function Assert-ServicePublishPayload { param([string]$Payload) }
    function Assert-ProductionBundleFootprint { param([string]$Bundle)
        $bundleFiles.AddRange([string[]]@(Get-ChildItem -LiteralPath $Bundle -Recurse -File | ForEach-Object { $_.FullName.Substring($Bundle.Length + 1) }))
    }
    function Assert-OpenBladeInstallerBundle { }
    function Write-OpenBladeStoreReadinessReport { param([string]$ReportPath, [Parameter(ValueFromRemainingArguments)]$Rest) Write-Fixture $ReportPath '' }
    function dotnet {
        $global:LASTEXITCODE = 0
        $commands.Add(@($args))
        if ($args[0] -ceq 'test') { return }
        $output = $args[[Array]::IndexOf($args, '--output') + 1]
        $name = [IO.Path]::GetFileNameWithoutExtension([string]$args[1])
        if ($name -ceq 'OpenBlade.Installer') { Write-Fixture (Join-Path $output 'OpenBlade-Setup.exe') ''; return }
        if ($name -ceq 'OpenBlade.Setup') { Write-Fixture (Join-Path $output 'OpenBlade.Setup.exe') ''; return }
        foreach ($extension in @('exe', 'dll', 'deps.json', 'runtimeconfig.json')) { Write-Fixture (Join-Path $output "$name.$extension") '' }
        if ($name -ceq 'OpenBlade.CpuTemperature') { Write-Fixture (Join-Path $output 'LibreHardwareMonitorLib.dll') '' }
        if ($name -ceq $extraFile.Program) { Write-Fixture (Join-Path $output $extraFile.Name) '' }
    }
}
# An option and its value are one entry, and their order does not matter to a build.
$optionsOf = {
    param([object[]]$Command)
    $options = [Collections.Generic.List[string]]::new()
    for ($index = 2; $index -lt $Command.Count; $index++) {
        if ($Command[$index] -like '--property:*') { $options.Add($Command[$index]) }
        else { $options.Add("$($Command[$index]) $($Command[$index + 1])"); $index++ }
    }
    @($options | Sort-Object)
}

try {
    foreach ($folder in @('build', 'build\development-deployment')) {
        [void][IO.Directory]::CreateDirectory((Join-Path $repo $folder))
        Copy-Item -Path (Join-Path $repository "$folder\*.ps1") -Destination (Join-Path $repo $folder)
    }
    $properties = [IO.File]::ReadAllText((Join-Path $repository 'Directory.Build.props'))
    Write-Fixture (Join-Path $repo 'Directory.Build.props') ($properties -replace '(?<=<OpenBladeVersion>)[^<]+', '1.2.3')
    Write-Fixture (Join-Path $repo 'build\Verify-Branding.ps1') "param([string]`$Repository)`nexit 0"
    Write-Fixture (Join-Path $repo 'rust\Compare-Shadow.ps1') "param([string]`$LibraryPath, [string]`$Configuration, [string]`$NativePayloadDirectory)`nexit 0"
    Write-Fixture (Join-Path $repo 'tests\Build.Tests\NativePayload.Tests.ps1') "param([string]`$Payload, [string]`$DeveloperTools)`nexit 0"
    # Publish.ps1 loads this file last.
    [IO.File]::AppendAllText((Join-Path $repo 'build\NativePayload.ps1'), "`r`n$stubs`r`n")

    $commands = [Collections.Generic.List[object]]::new()
    $bundleFiles = [Collections.Generic.List[string]]::new()
    $extraFile = @{ Program = ''; Name = '' }
    $publish = {
        param([hashtable]$Arguments)
        $commands.Clear()
        $bundleFiles.Clear()
        & (Join-Path $repo 'build\Publish.ps1') -PawnIoInstallerPath 'pawn' @Arguments 6>$null | Out-Null
    }

    # Every switch that a product project reads, by the program it can reach. The thermal
    # validation is a part of the Service, and the installer window shares no project.
    $switchesOf = { param([string[]]$Path)
        @($Path | ForEach-Object { & git -C $repository ls-files -- $_ } | ForEach-Object {
                [regex]::Matches([IO.File]::ReadAllText((Join-Path $repository $_)), "'\$\((?<name>OpenBlade[A-Za-z]+)\)' == 'true'") } | ForEach-Object { $_.Groups['name'].Value } | Sort-Object -Unique)
    }
    $all = & $switchesOf @('Directory.Build.props', 'src/*.csproj', 'src/*.props', 'src/*.targets')
    if ($all.Count -lt 10) { throw 'The product build switches were not found.' }
    $switches = @{ 'OpenBlade.Installer.UI' = & $switchesOf @('build/installer/OpenBlade.Installer.UI/*.csproj') }
    foreach ($program in @('Service', 'FanStop.Guardian', 'SessionAgent', 'Tray', 'CpuTemperature', 'Capture', 'Setup')) {
        $switches["OpenBlade.$program"] = @($all | Where-Object { $_ -cne 'OpenBladeThermalExternalDriftValidation' -or $program -in @('Service', 'FanStop.Guardian') })
    }

    $programs = @('Service', 'FanStop.Guardian', 'SessionAgent', 'Tray', 'CpuTemperature', 'Capture', 'Setup' | ForEach-Object { "OpenBlade.$_" })
    $versionOptions = { param([string]$Version, [string]$Binary, [string]$Text)
        "--property:Version=$Version"; "--property:AssemblyVersion=$Binary"; "--property:FileVersion=$Binary"
        "--property:InformationalVersion=$Text"; '--property:IncludeSourceRevisionInInformationalVersion=false'
    }
    foreach ($channel in @(
        # Without a version from the script, the SDK writes 1.2.3+<whole revision>.
        @{ Name = 'Stable'; Arguments = @{}; Version = @(); Bundle = '1.2.3'; Text = "1.2.3+$revision"; Extra = @('OpenBlade-Store-Readiness.json') },
        @{ Name = 'Nightly'; Arguments = @{ BuildRevision = 7; SourceRevision = $revision }; Bundle = '1.2.3.7'; Text = '1.2.3-nightly.7+12345678'
            Version = @(& $versionOptions '1.2.3-nightly.7' '1.2.3.7' '1.2.3-nightly.7+12345678')
            Extra = @('OpenBlade-Nightly.json', 'OpenBlade-Setup.exe.sha256', 'OpenBlade-Store-Readiness.json') },
        @{ Name = 'LocalDev'; Arguments = @{ LocalDevVersion = '65535.4.5.6'; SourceRevision = $revision }; Bundle = '65535.4.5.6'; Text = "65535.4.5.6+$revision"
            Version = @(& $versionOptions '65535.4.5.6' '65534.4.5.6' "65535.4.5.6+$revision"); Extra = @('OpenBlade-Store-Readiness.json') }
    )) {
        $arguments = $channel.Arguments
        $identity = Resolve-OpenBladeBuildIdentity -BaseVersion '1.2.3' -Channel $channel.Name @arguments
        Assert-Same @(Get-OpenBladeManagedProductVersion -BuildIdentity $identity -Revision $revision) @($channel.Text) "$($channel.Name) programs have another version."

        & $publish ($arguments + @{ BuildChannel = $channel.Name })

        $localDev = "--property:OpenBladeLocalDevDeployment=$(if ($channel.Name -ceq 'LocalDev') { 'true' } else { 'false' })"
        $published = @($commands | Where-Object { $_[0] -ceq 'publish' })
        Assert-Same @($published | ForEach-Object { [IO.Path]::GetFileNameWithoutExtension($_[1]) }) ($programs + 'OpenBlade.Installer.UI') "$($channel.Name) publishes other programs."
        $common = @('--configuration Release', '--property:DebugType=None', '--property:DebugSymbols=false', '--runtime win-x64',
            '--property:OpenBladeIncludePseudoLocalization=false', '--property:OpenBladeNativePackageTests=false', '--property:OpenBladeCandidateReceiptFixture=false',
            '--property:OpenBladePackageProofFixture=false', '--property:OpenBladeScratchNativeReceiver=false', '--property:OpenBladeAlgorithmTestImport=false',
            '--property:OpenBladeDeveloperHarness=false', '--property:OpenBladeLocalizationPreview=false')
        foreach ($command in $published) {
            $name = [IO.Path]::GetFileNameWithoutExtension($command[1])
            $output = $command[[Array]::IndexOf($command, '--output') + 1]
            $staging = $output.Substring(0, (Join-Path $repo 'artifacts\.staging\').Length + 32)
            $expected = $common + "--output $output" + $(if ($name -ceq 'OpenBlade.Installer.UI') {
                    '--framework net472', '--self-contained false', '--property:NuGetAudit=false'
                } else {
                    '--property:PublishTrimmed=false', '--property:SatelliteResourceLanguages=en-US%3Bzh-CN%3Bru-RU',
                    "--property:OpenBladeNativePayloadDirectory=$staging\native", '--property:OpenBladeNativeDevelopmentBuild=false',
                    '--property:OpenBladePadlessHyperBoostLifecycleValidation=false', '--property:OpenBladeCpuVoltageValidation=false', '--property:OpenBladeNativeStatusIntegration=false'
                    "--self-contained $(if ($name -in @('OpenBlade.Capture', 'OpenBlade.Setup')) { 'true' } else { 'false' })"
                    $channel.Version
                })
            if ($name -in @('OpenBlade.Service', 'OpenBlade.FanStop.Guardian')) { $expected += '--property:OpenBladeThermalExternalDriftValidation=false' }
            if ($name -ceq 'OpenBlade.Setup') { $expected += '--property:PublishSingleFile=true', '--property:IncludeNativeLibrariesForSelfExtract=true', '--property:EnableCompressionInSingleFile=true' }
            $expected += if ($name -in @('OpenBlade.Setup', 'OpenBlade.Installer.UI')) { $localDev } else { '--property:OpenBladeLocalDevDeployment=false' }
            Assert-Same (& $optionsOf $command) @($expected | Sort-Object) "The $($channel.Name) options of $name changed."
            # A switch that is not given comes from the environment.
            foreach ($switch in $switches[$name]) {
                if (@($command | Where-Object { $_ -like "--property:$switch=*" }).Count -ne 1) { throw "The $($channel.Name) build of $name must be given $switch." }
            }
        }

        # The managed payload has no role image, and no asset is added to a release.
        Assert-Same @($bundleFiles | Sort-Object) @(@('OpenBlade.Setup.exe') + @(@('LibreHardwareMonitorLib.dll', 'licenses\source.zip', 'Microsoft.WindowsAppRuntime.Insights.Resource.dll',
                    'openblade_ffi.dll', 'OpenBlade.Native.NOTICE.txt', 'OpenBlade.Native.provenance.json', 'PawnIO_setup.exe'
                    $programs[0..4] | ForEach-Object { "$_.deps.json"; "$_.dll"; "$_.exe"; "$_.runtimeconfig.json" }) | ForEach-Object { "payload\$_" }) | Sort-Object) "The $($channel.Name) payload changed."
        Assert-Same @(Get-ChildItem -LiteralPath (Join-Path $repo 'artifacts\win-x64') -File | ForEach-Object { $_.Name } | Sort-Object) @(@('OpenBlade-Setup.exe') + $channel.Extra | Sort-Object) `
            "The $($channel.Name) files beside the bundle changed."
        $installer = @($commands | Where-Object { $_[0] -ceq 'build' })
        Assert-Same @($installer[0] | Where-Object { $_ -like '--property:OpenBladeVersion=*' }) @("--property:OpenBladeVersion=$($channel.Bundle)") "The $($channel.Name) installer has another version."
    }

    # A release keeps refusing the files of a development deployment.
    foreach ($name in @('OpenBlade.Deployment.dll', 'OpenBlade.DeploymentBroker.dll')) {
        $extraFile = @{ Program = 'OpenBlade.Service'; Name = $name }
        $caught = ''
        try { & $publish @{} } catch { $caught = $_.Exception.Message }
        if ($caught -notlike "Release publishing contains local-development deployment artifact*$name'*") { throw "Publish.ps1 must refuse $name, not end with '$caught'." }
    }

    # CI: the shared file selects every suite that reads or runs it.
    foreach ($path in @('build/ManagedBuild.ps1', 'build/Publish.ps1', 'build/BuildIdentity.ps1')) {
        $plan = Get-OpenBladeCiPlan -Repository $repository -ChangedPath @($path)
        if ($plan.ContractTests -cnotcontains 'tests/Build.Tests/ManagedBuild.Tests.ps1') { throw "$path must select this suite." }
    }
    $plan = Get-OpenBladeCiPlan -Repository $repository -ChangedPath @('build/ManagedBuild.ps1')
    foreach ($suite in @('CpuVoltageValidationBuild', 'LocalizationResources', 'NativePackage', 'NativeRoles')) {
        if ($plan.ContractTests -cnotcontains "tests/Build.Tests/$suite.Tests.ps1") { throw "build/ManagedBuild.ps1 must select $suite." }
    }
    if ($plan.TestProjects -cnotcontains 'tests/OpenBlade.Tray.Tests/OpenBlade.Tray.Tests.csproj') { throw 'build/ManagedBuild.ps1 must select the Tray contracts that read it.' }

    Write-Host 'Managed build contracts passed (Publish.ps1 options, versions, payload, assets and refusals in each channel, CI paths).'
}
finally {
    # This exact test-owned folder is always under the OS temporary root.
    if (Test-Path -LiteralPath $testRoot) { Remove-Item -LiteralPath $testRoot -Recurse -Force }
}
