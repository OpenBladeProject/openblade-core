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
        $commands.Add(@('ffi', $Output))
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
        if ($args[0] -like '*\OpenBlade.NativeInventory.Tool.dll') { return Invoke-FixtureInventoryTool @args }
        $output = $args[[Array]::IndexOf($args, '--output') + 1]
        $name = [IO.Path]::GetFileNameWithoutExtension([string]$args[1])
        if ($name -ceq 'OpenBlade.Installer') {
            $bundle = @($args | Where-Object { $_ -like '--property:OpenBladeBundle=*' })[0].Split('=')[1]
            $installedFiles.Clear()
            $installedFiles.AddRange([string[]]@(Get-ChildItem -LiteralPath $bundle -Recurse -File | ForEach-Object { $_.FullName.Substring($bundle.Length + 1) }))
            Write-Fixture (Join-Path $output 'OpenBlade-Setup.exe') ''
            if ($fixture.ContainsKey('OnInstaller')) { & $fixture.OnInstaller $bundle }
            return
        }
        if ($name -ceq 'OpenBlade.Setup') { Write-Fixture (Join-Path $output 'OpenBlade.Setup.exe') ''; return }
        foreach ($extension in @('exe', 'dll', 'deps.json', 'runtimeconfig.json')) { Write-Fixture (Join-Path $output "$name.$extension") '' }
        if ($name -ceq 'OpenBlade.CpuTemperature') { Write-Fixture (Join-Path $output 'LibreHardwareMonitorLib.dll') '' }
        if ($name -ceq $extraFile.Program) { Write-Fixture (Join-Path $output $extraFile.Name) '' }
    }
}
# Publish.ps1 loads these only with -NativeRoles. The role build and the inventory tool have suites of their own.
$nativeStubs = {
    $fixture.Loaded++
    function Get-OpenBladePackageRevision { param([string]$Repository)
        if ($Repository -cne $repo) { throw "The revision comes from $Repository." }
        $commands.Add(@('revision', "$Repository"))
        $fixture.Revisions.Dequeue()
    }
    function New-OpenBladeNativeRolePackage { param([string]$Repository, [string]$Output, [string]$BuildChannel, [int]$BuildRevision)
        $commands.Add(@('roles', $Repository, '--channel', "$BuildChannel $BuildRevision", '--output', $Output))
        $roles = @(foreach ($role in @('service', 'agent')) {
                Write-Fixture (Join-Path $Output "$role.exe") "image of $role"
                [ordered]@{ role = $role; binary = $role; unsignedSha256 = Get-OpenBladeLowerSha256 (Join-Path $Output "$role.exe") }
            })
        foreach ($name in @('NOTICE.txt', 'source.zip', 'crates.zip')) { Write-Fixture (Join-Path $Output "OpenBlade.NativeRoles.$name") $name }
        Write-Fixture (Join-Path $Output 'OpenBlade.NativeRoles.provenance.json') (ConvertTo-Json -Depth 5 -InputObject ([ordered]@{ sourceRevision = $revision; roles = $roles }))
    }
    function Invoke-FixtureInventoryTool {
        $folder = Join-Path $args[3] 'payload\native'
        if ($args[1] -ceq 'write') {
            foreach ($image in @(Get-ChildItem -LiteralPath $args[2])) { Write-Fixture (Join-Path $folder $image.Name) ([IO.File]::ReadAllText($image.FullName)) }
            Write-Fixture (Join-Path $folder 'inventory.bin') 'inventory'
        }
        elseif ($fixture.ContainsKey('OnVerify')) { & $fixture.OnVerify $args[2] }
        $files = @(Get-ChildItem -LiteralPath $folder | ForEach-Object { [ordered]@{ path = "payload\native\$($_.Name)"; size = $_.Length; sha256 = Get-OpenBladeLowerSha256 $_.FullName } })
        if ($args[1] -ceq 'write') { return ConvertTo-Json -InputObject $files }
        ConvertTo-Json -Depth 5 -InputObject ([ordered]@{ sha256 = Get-OpenBladeLowerSha256 $args[2]; files = 7
                roles = @($files | Where-Object { $_.path -like '*.exe' }); limits = @([ordered]@{ name = 'cabinet bytes'; actual = 5; maximum = 9 }) })
    }
    function Get-OpenBladeProductVersion { param([string]$Path)
        if ($fixture.ContainsKey('OtherVersion')) { return $fixture.OtherVersion }
        if ($Path.EndsWith('openblade_ffi.dll')) { $fixture.LibraryText } else { $fixture.ProgramText }
    }
    function Get-AuthenticodeSignature { param([string]$LiteralPath) [pscustomobject]@{ Status = if ($fixture.ContainsKey('Signed')) { 'Valid' } else { 'NotSigned' } } }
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

$userProfile = $env:USERPROFILE
try {
    # The fixture lies below the real user folder, which a build with the native roles refuses.
    $env:USERPROFILE = Join-Path $testRoot 'user'
    foreach ($folder in @('build', 'build\development-deployment')) {
        [void][IO.Directory]::CreateDirectory((Join-Path $repo $folder))
        Copy-Item -Path (Join-Path $repository "$folder\*.ps1") -Destination (Join-Path $repo $folder)
    }
    $properties = [IO.File]::ReadAllText((Join-Path $repository 'Directory.Build.props'))
    Write-Fixture (Join-Path $repo 'Directory.Build.props') ($properties -replace '(?<=<OpenBladeVersion>)[^<]+', '1.2.3')
    Write-Fixture (Join-Path $repo 'build\Verify-Branding.ps1') "param([string]`$Repository)`nexit 0"
    Write-Fixture (Join-Path $repo 'rust\Compare-Shadow.ps1') "param([string]`$LibraryPath, [string]`$Configuration, [string]`$NativePayloadDirectory)`nexit 0"
    Write-Fixture (Join-Path $repo 'tests\Build.Tests\NativePayload.Tests.ps1') "param([string]`$Payload, [string]`$DeveloperTools)`nexit 0"
    # Publish.ps1 loads this file last, or the second one with -NativeRoles.
    [IO.File]::AppendAllText((Join-Path $repo 'build\NativePayload.ps1'), "`r`n$stubs`r`n")
    [IO.File]::AppendAllText((Join-Path $repo 'build\NativeBundle.ps1'), "`r`n$nativeStubs`r`n")

    $commands = [Collections.Generic.List[object]]::new()
    $bundleFiles = [Collections.Generic.List[string]]::new()
    $installedFiles = [Collections.Generic.List[string]]::new()
    $fixture = @{ Loaded = 0 }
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

    if ($fixture.Loaded -ne 0) { throw 'Without -NativeRoles, Publish.ps1 must not load the native build steps.' }

    # -NativeRoles repeats that build and adds to it. The random folder names are the only other difference.
    $release = Join-Path $repo 'artifacts\win-x64'
    $extraFile = @{ Program = ''; Name = '' }
    $snapshot = {
        [pscustomobject]@{
            Commands = @($commands | ForEach-Object { ($_ -join ' ') -replace '\\artifacts\\\.staging\\[0-9a-f]{32}', '\STAGING' -replace '\\artifacts\\np-[0-9a-f]{8}\b', '\NATIVE' })
            Bundle = @($installedFiles | Sort-Object)
            Release = @(Get-ChildItem -LiteralPath $release -Recurse -File | ForEach-Object { $_.FullName.Substring($release.Length + 1) } | Sort-Object)
        }
    }
    $prepare = { param([hashtable]$Changes = @{})
        $fixture.Clear()
        $fixture.Loaded = 0
        $fixture.ProgramText = "1.2.3+$revision"
        $fixture.LibraryText = '1.2.3'
        $fixture.Revisions = [Collections.Generic.Queue[string]]::new([string[]]@($revision, $revision))
        foreach ($key in $Changes.Keys) { $fixture[$key] = $Changes[$key] }
    }
    $assertNoWork = {
        Assert-Same @(Get-ChildItem -LiteralPath (Join-Path $repo 'artifacts') -Recurse -Directory | Where-Object { $_.Name -match '\A(np-|[0-9a-f]{32}\z)' }) @() 'A build must leave no work folder.'
    }
    foreach ($channel in @(
        @{ Name = 'Stable'; Arguments = @{}; Bundle = '1.2.3'; Number = 0; Changes = @{} },
        @{ Name = 'Nightly'; Arguments = @{ BuildChannel = 'Nightly'; BuildRevision = 7; SourceRevision = $revision }; Bundle = '1.2.3.7'; Number = 7
            Changes = @{ ProgramText = '1.2.3-nightly.7+12345678'; LibraryText = '1.2.3-nightly.7+12345678' } }
    )) {
        $arguments = $channel.Arguments + @{ SkipStoreReadiness = $true }
        & $prepare
        & $publish $arguments
        $off = & $snapshot
        & $prepare $channel.Changes
        & $publish ($arguments + @{ NativeRoles = $true })
        $on = & $snapshot
        & $assertNoWork

        $tool = "$repo\NATIVE\tool\OpenBlade.NativeInventory.Tool.dll"
        $staged = "$repo\STAGING\OpenBlade"
        $build = @('--configuration Release', '--property:NuGetAudit=false') + $script:OpenBladeManagedSwitchesOff + @(
            '--property:OpenBladePadlessHyperBoostLifecycleValidation=false', '--property:OpenBladeCpuVoltageValidation=false', '--property:OpenBladeThermalExternalDriftValidation=false',
            '--property:OpenBladeLocalDevDeployment=false', '--property:OpenBladeNativeStatusIntegration=false', '--property:SignOutput=false',
            '--property:OpenBladeSigningThumbprint=', '--property:OpenBladeSignTool=', '--property:OpenBladeTimestampUrl=') -join ' '
        $installer = @(0..($off.Commands.Count - 1) | Where-Object { $off.Commands[$_] -like 'build *OpenBlade.Installer.wixproj *' })
        Assert-Same $on.Commands (@("revision $repo") + $off.Commands[0..($installer[0] - 1)] + @(
                "roles $repo --channel $($channel.Name) $($channel.Number) --output $repo\NATIVE\roles"
                "build $repo\build\tools\OpenBlade.NativeInventory.Tool\OpenBlade.NativeInventory.Tool.csproj $build --property:DebugType=None --property:DebugSymbols=false --output $repo\NATIVE\tool"
                "$tool write $repo\NATIVE\images $staged $revision $($channel.Bundle)") + @($off.Commands[$installer[0]]) +
            @("$tool verify $repo\STAGING\installer\OpenBlade-Setup.exe $staged $revision $($channel.Bundle)") +
            $off.Commands[($installer[0] + 1)..($off.Commands.Count - 1)] + @("revision $repo")) "The native roles change another step of the $($channel.Name) build."
        $added = @('agent.exe', 'inventory.bin', 'service.exe' | ForEach-Object { "payload\native\$_" })
        Assert-Same $on.Bundle @($off.Bundle + $added | Sort-Object) "The $($channel.Name) installer may get only the native folder."
        Assert-Same $on.Release @($off.Release + @($added | ForEach-Object { "OpenBlade\$_" }) + @('NativePackage.provenance.json', 'NativeRoles.crates.zip', 'NativeRoles.NOTICE.txt',
                    'NativeRoles.provenance.json', 'NativeRoles.source.zip' | ForEach-Object { "OpenBlade.NativeRoles\OpenBlade.$_" }) | Sort-Object) "The $($channel.Name) build may add only native files."
        $record = [IO.File]::ReadAllText((Join-Path $release 'OpenBlade.NativeRoles\OpenBlade.NativePackage.provenance.json')) | ConvertFrom-Json
        Assert-Same @($record.channel, $record.sourceRevision, "$($record.imageSigner)", $record.manifestSigner, $record.readerLimits[0].name) @($channel.Name, $revision, '', 'None', 'cabinet bytes') `
            "The $($channel.Name) record is incomplete."
        Assert-Same @($record.files | ForEach-Object { $_.name } | Sort-Object) @(@('OpenBlade-Setup.exe') + @($on.Release | Where-Object { $_ -like 'OpenBlade.NativeRoles\*' -and $_ -notlike '*NativePackage*' } |
                    ForEach-Object { Split-Path -Leaf $_ }) | Sort-Object) 'The record must name the installer and every file beside it.'

        # An ordinary build afterwards leaves what it leaves today.
        & $prepare
        & $publish $arguments
        Assert-Same (& $snapshot).Release $off.Release 'The records of an earlier build must not stay beside another installer.'
    }

    # Refused before anything is built.
    $request = @{ NativeRoles = $true; SkipStoreReadiness = $true }
    foreach ($refusal in @(
        @{ Expected = 'Use Publish-NativePackage.ps1*'; Arguments = $request + @{ BuildChannel = 'LocalDev'; LocalDevVersion = '65535.4.5.6'; SourceRevision = $revision } },
        @{ Expected = '*offline installer with the native roles*'; Arguments = $request + @{ OfflineInstaller = $true } },
        @{ Expected = 'The Store package cannot have the native roles yet.*'; Arguments = @{ NativeRoles = $true } },
        @{ Expected = '*cannot be signed yet*'; Arguments = $request + @{ SigningThumbprint = 'AB' * 20 } },
        @{ Expected = '*outside your user folder*'; Arguments = $request; Profile = $testRoot },
        @{ Expected = 'Queue empty.'; Arguments = $request; Changes = @{ Revisions = [Collections.Generic.Queue[string]]::new() } }
    )) {
        if ($refusal.ContainsKey('Changes')) { & $prepare $refusal.Changes } else { & $prepare }
        if ($refusal.ContainsKey('Profile')) { $env:USERPROFILE = $refusal.Profile }
        $caught = ''
        try { & $publish $refusal.Arguments } catch { $caught = $_.Exception.GetBaseException().Message }
        $env:USERPROFILE = Join-Path $testRoot 'user'
        if ($caught -notlike $refusal.Expected) { throw "Expected '$($refusal.Expected)', not '$caught'." }
        if (@($commands | Where-Object { $_[0] -cne 'revision' }).Count -ne 0) { throw "'$($refusal.Expected)' must be refused before the build." }
    }

    # Each of these stops a build without replacing the finished files of the one before it.
    Write-Fixture (Join-Path $release 'OpenBlade\kept.txt') ''
    foreach ($refusal in @(
        @{ Expected = "*has version 'other' instead of*"; Changes = @{ OtherVersion = 'other' } },
        @{ Expected = 'A packaged file changed after its last step: payload\native\agent.exe'; Changes = @{ OnInstaller = { param($bundle) Write-Fixture (Join-Path $bundle 'payload\native\agent.exe') 'other' } } },
        @{ Expected = "*refused the package while running 'verify'*"; Changes = @{ OnVerify = { $global:LASTEXITCODE = 1 } } },
        @{ Expected = 'The installer is signed, but no image signer was given.'; Changes = @{ Signed = $true } },
        @{ Expected = 'The source changed during the build.'; Changes = @{ Revisions = [Collections.Generic.Queue[string]]::new([string[]]@($revision, ('e' * 40))) } }
    )) {
        & $prepare $refusal.Changes
        $caught = ''
        try { & $publish $request } catch { $caught = $_.Exception.GetBaseException().Message }
        if ($caught -notlike $refusal.Expected) { throw "Expected '$($refusal.Expected)', not '$caught'." }
        if (-not (Test-Path -LiteralPath (Join-Path $release 'OpenBlade\kept.txt'))) { throw "'$($refusal.Expected)' must stop the build before it replaces anything." }
        & $assertNoWork
    }

    # Another program reads a record of the earlier build. The managed build stops, and all of that build is still there.
    & $prepare
    & $publish $request
    Write-Fixture (Join-Path $release 'OpenBlade\kept.txt') ''
    $earlier = (& $snapshot).Release
    & $prepare
    $reader = [IO.File]::Open((Join-Path $release 'OpenBlade.NativeRoles\OpenBlade.NativeRoles.source.zip'), 'Open', 'Read', 'Read')
    try {
        $caught = ''
        try { & $publish @{ SkipStoreReadiness = $true } } catch { $caught = $_.Exception.GetBaseException().GetType().Name }
        if ($caught -notin @('IOException', 'UnauthorizedAccessException')) { throw "A record in use must stop the build, not '$caught'." }
        Assert-Same (& $snapshot).Release $earlier 'A record in use must stop the build before it replaces anything.'
        & $assertNoWork
    }
    finally { $reader.Dispose() }

    # A release with the native roles is a step of its own. Until then no workflow asks for them.
    foreach ($workflow in @(Get-ChildItem -LiteralPath (Join-Path $repository '.github\workflows') -File)) {
        if ([IO.File]::ReadAllText($workflow.FullName) -match '(?<!Build)-NativeRoles\b') { throw "$($workflow.Name) must not build an installer with the native roles." }
    }

    # CI: the shared file selects every suite that reads or runs it.
    foreach ($path in @('build/ManagedBuild.ps1', 'build/Publish.ps1', 'build/NativeBundle.ps1', 'build/NativeRoles.ps1', 'build/BuildIdentity.ps1')) {
        $plan = Get-OpenBladeCiPlan -Repository $repository -ChangedPath @($path)
        if ($plan.ContractTests -cnotcontains 'tests/Build.Tests/ManagedBuild.Tests.ps1') { throw "$path must select this suite." }
    }
    $plan = Get-OpenBladeCiPlan -Repository $repository -ChangedPath @('build/ManagedBuild.ps1')
    foreach ($suite in @('CpuVoltageValidationBuild', 'LocalizationResources', 'NativePackage', 'NativeRoles')) {
        if ($plan.ContractTests -cnotcontains "tests/Build.Tests/$suite.Tests.ps1") { throw "build/ManagedBuild.ps1 must select $suite." }
    }
    if ($plan.TestProjects -cnotcontains 'tests/OpenBlade.Tray.Tests/OpenBlade.Tray.Tests.csproj') { throw 'build/ManagedBuild.ps1 must select the Tray contracts that read it.' }

    Write-Host 'Managed build contracts passed (Publish.ps1 options, versions, payload, assets and refusals in each channel, native roles, CI paths).'
}
finally {
    $env:USERPROFILE = $userProfile
    # This exact test-owned folder is always under the OS temporary root.
    if (Test-Path -LiteralPath $testRoot) { Remove-Item -LiteralPath $testRoot -Recurse -Force }
}
