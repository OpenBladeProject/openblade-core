[CmdletBinding()]
param()

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$runner = Join-Path $repository 'build\Run-AffectedCi.ps1'

function Assert-ThrowsLike {
    param(
        [Parameter(Mandatory)][scriptblock]$Action,
        [Parameter(Mandatory)][string]$Pattern,
        [Parameter(Mandatory)][string]$Message
    )

    try {
        & $Action
    }
    catch {
        if ($_.Exception.Message -like $Pattern) { return }
        throw "$Message Unexpected error: $($_.Exception.Message)"
    }

    throw $Message
}

function Assert-Equal {
    param(
        [Parameter(Mandatory)]$Expected,
        [Parameter(Mandatory)]$Actual,
        [Parameter(Mandatory)][string]$Message
    )

    if ($Expected -ne $Actual) {
        throw "$Message Expected '$Expected', got '$Actual'."
    }
}

$tokens = $null
$parseErrors = $null
[void][Management.Automation.Language.Parser]::ParseFile(
    $runner,
    [ref]$tokens,
    [ref]$parseErrors)
if ($parseErrors.Count -ne 0) {
    throw "Affected CI runner contains a parser error: $($parseErrors[0].Message)"
}

$source = Get-Content -LiteralPath $runner -Raw
foreach ($requiredContract in @(
        "[ValidateSet('Quality', 'Contracts', 'Publish')]",
        'Get-ValidatedPlanPaths',
        "'--no-build'",
        "'--no-restore'",
        "-AllowedPrefix @('tests/Build.Tests/')",
        "'--self-contained', `$selfContained",
        'produced different Protocol assemblies')) {
    if (-not $source.Contains($requiredContract)) {
        throw "Affected CI runner is missing '$requiredContract'."
    }
}

$global:OpenBladeMockDotNetCalls = [Collections.Generic.List[object]]::new()
$global:OpenBladeMockDotNetFailure = ''
$global:OpenBladeMockExecutedTests = 550
function global:dotnet {
    $global:OpenBladeMockDotNetCalls.Add([string[]]$args)
    $global:LASTEXITCODE = if ($args[0] -eq $global:OpenBladeMockDotNetFailure) { 5 } else { 0 }
    # A test run that asks for a report gets one with the executed count.
    $results = [Array]::IndexOf($args, '--results-directory')
    if ($results -ge 0) {
        $report = ([string]$args[[Array]::IndexOf($args, '--logger') + 1]) -replace '^trx;LogFileName=', ''
        [IO.Directory]::CreateDirectory($args[$results + 1]) | Out-Null
        Set-Content -LiteralPath (Join-Path $args[$results + 1] $report) -Value (
            '<TestRun><ResultSummary><Counters executed="{0}" /></ResultSummary></TestRun>' -f $global:OpenBladeMockExecutedTests)
    }
}
$nativeCalls = [Collections.Generic.List[object]]::new()
$nativeExitCode = 0
function pwsh {
    $nativeCalls.Add([string[]]$args)
    $global:LASTEXITCODE = $nativeExitCode
}
$temporaryRoot = Join-Path ([IO.Path]::GetTempPath()) (
    'OpenBlade-AffectedCiRunner-' + [Guid]::NewGuid().ToString('N'))
$serviceProtocol = Join-Path $temporaryRoot `
    'OpenBlade.Service\OpenBlade.Protocol.dll'
$captureProtocol = Join-Path $temporaryRoot `
    'OpenBlade.Capture\OpenBlade.Protocol.dll'
try {
    foreach ($protocolFile in @($serviceProtocol, $captureProtocol)) {
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($protocolFile)) | Out-Null
        [IO.File]::WriteAllBytes($protocolFile, [byte[]](1, 2, 3))
    }

    $qualityPlan = [ordered]@{
        mode = 'affected'
        qualityProjects = @(
            'tests/OpenBlade.Tray.Tests/OpenBlade.Tray.Tests.csproj',
            'src/OpenBlade.Tray/OpenBlade.Tray.csproj')
        testProjects = @('tests/OpenBlade.Tray.Tests/OpenBlade.Tray.Tests.csproj')
    } | ConvertTo-Json -Compress
    & $runner -Lane Quality -PlanJson $qualityPlan
    $qualityVerbs = @($global:OpenBladeMockDotNetCalls | ForEach-Object { $_[0] })
    Assert-Equal 'restore,restore,format,format,build,build,test' `
        ($qualityVerbs -join ',') `
        'Quality must restore the complete selection before formatting or building.'
    $testCall = @($global:OpenBladeMockDotNetCalls | Where-Object { $_[0] -eq 'test' })
    Assert-Equal 1 $testCall.Count 'Quality must test only declared test projects.'
    if (($testCall[0] -join '|') -notlike '*--no-build*--no-restore*') {
        throw 'Affected tests must reuse the selected build output.'
    }
    Assert-Equal 0 $nativeCalls.Count 'Unrelated projects must not run native interop.'

    $global:OpenBladeMockDotNetCalls.Clear()
    $nativeProject = 'tests/OpenBlade.Core.Native.Tests/OpenBlade.Core.Native.Tests.csproj'
    $nativePlan = [ordered]@{
        mode = 'affected'
        qualityProjects = @($nativeProject)
        testProjects = @($nativeProject)
    } | ConvertTo-Json -Compress
    & $runner -Lane Quality -PlanJson $nativePlan
    Assert-Equal 1 $nativeCalls.Count 'Quality must execute the fixture-provisioned native runner once.'
    $interopScript = Join-Path $repository 'rust/Test-NativeInterop.ps1'
    Assert-Equal "-NoProfile|-File|$interopScript" ($nativeCalls[0] -join '|') `
        'Quality must execute the existing native interop entry point in PowerShell 7.'
    $nativeVerbs = @($global:OpenBladeMockDotNetCalls | ForEach-Object { $_[0] })
    Assert-Equal 'restore,format,build' ($nativeVerbs -join ',') `
        'The native project must still be built and formatted, with tests run by the interop runner.'
    $nativeExitCode = 7
    Assert-ThrowsLike -Pattern '*Native interop tests failed with exit code 7*' -Message `
        'Quality must fail when the interop runner fails.' -Action {
        & $runner -Lane Quality -PlanJson $nativePlan
    }

    # Setup's own tests run first. The second run compiles the native package
    # fixtures and selects only the tests that need them.
    $global:OpenBladeMockDotNetCalls.Clear()
    $setupProject = 'tests/OpenBlade.Setup.Tests/OpenBlade.Setup.Tests.csproj'
    $setupPlan = [ordered]@{
        mode = 'affected'
        qualityProjects = @($setupProject)
        testProjects = @($setupProject)
    } | ConvertTo-Json -Compress
    & $runner -Lane Quality -PlanJson $setupPlan
    $setupVerbs = @($global:OpenBladeMockDotNetCalls | ForEach-Object { $_[0] })
    Assert-Equal 'restore,format,build,test,restore,build,test' ($setupVerbs -join ',') `
        'Quality must rehearse the native Setup lifecycle after Setup''s own tests.'
    foreach ($call in @($global:OpenBladeMockDotNetCalls | Select-Object -Last 3)) {
        if ($call -notcontains '-p:OpenBladeNativePackageTests=true') {
            throw "The native Setup lifecycle must $($call[0]) with the native package fixtures."
        }
    }
    $lifecycleTest = @($global:OpenBladeMockDotNetCalls)[-1]
    $lifecycleFilter = $lifecycleTest[[Array]::IndexOf($lifecycleTest, '--filter') + 1]
    Assert-Equal ('FullyQualifiedName~.BlockedServiceRehearsalTests.|FullyQualifiedName~.NativeEarlyRefusalDefaultsTests.|FullyQualifiedName~.NativeEarlyRefusalRehearsalTests.|FullyQualifiedName~.NativeGuardianRehearsalTests.|' +
        'FullyQualifiedName~.NativeLifecycleRehearsalTests.|FullyQualifiedName~.NativeStandingRehearsalTests.|' +
        'FullyQualifiedName~.SetupHistoryCompatibilityTests.|FullyQualifiedName~.SetupNativePackageTransactionTests.|FullyQualifiedName~.SetupReleasePackageTests.|FullyQualifiedName~.SetupRestorationRehearsalTests.|' +
        'FullyQualifiedName~.SetupUncleanEndTests.') $lifecycleFilter `
        'Only the tests that need the native package fixtures may run a second time.'
    # The script takes a class name from each file name. A name that no such
    # file declares would select nothing, and its tests would never run.
    $fixtureClasses = @(Get-ChildItem -LiteralPath (Join-Path $repository 'tests/OpenBlade.Setup.Tests') -Filter '*.cs' -File |
        ForEach-Object { Get-Content -LiteralPath $_.FullName -Raw } |
        Where-Object { $_.Contains('#if OPENBLADE_NATIVE_PACKAGE_TESTS') -and $_ -match '\[(Fact|Theory)\b' } |
        ForEach-Object { [Regex]::Matches($_, '(?m)^public [\w ]*class (\w+)') } | ForEach-Object { $_.Groups[1].Value })
    Assert-Equal (($fixtureClasses | Sort-Object -Unique) -join ',') `
        ((@($lifecycleFilter -split '\|' | ForEach-Object { $_ -replace '^FullyQualifiedName~\.|\.$' }) | Sort-Object) -join ',') `
        'The lifecycle filter must name exactly the test classes declared for the native package fixtures.'
    if ($lifecycleTest -notcontains 'RunConfiguration.TreatNoTestsAsError=true') {
        throw 'A lifecycle filter that selects nothing must fail.'
    }
    $lifecycleScript = Join-Path $repository 'build/Test-NativeSetupLifecycle.ps1'
    # Without a selection, as full quality calls it, the script runs both suites.
    $global:OpenBladeMockDotNetCalls.Clear()
    & $lifecycleScript
    $calls = @($global:OpenBladeMockDotNetCalls)
    Assert-Equal 'restore,build,test,restore,build,test' (@($calls | ForEach-Object { $_[0] }) -join ',') `
        'The native package tests must restore, build and test Setup and Service.'
    foreach ($call in $calls) {
        if ($call -notcontains '-p:OpenBladeNativePackageTests=true') {
            throw "The native package tests must $($call[0]) $($call[1]) with the native package fixtures."
        }
    }
    $serviceTest = $calls[-1]
    Assert-Equal 'FullyQualifiedName~.ServiceCustodyFenceTests.|FullyQualifiedName~.ServiceMailboxHandoffTests.' `
        $serviceTest[[Array]::IndexOf($serviceTest, '--filter') + 1] `
        'The Service run must select the classes with native package tests.'
    foreach ($floor in @(@{ Suite = 'Setup'; Minimum = 550 }, @{ Suite = 'Service'; Minimum = 33 })) {
        $global:OpenBladeMockExecutedTests = $floor.Minimum
        & $lifecycleScript -Suite $floor.Suite
        $global:OpenBladeMockExecutedTests = $floor.Minimum - 1
        Assert-ThrowsLike -Pattern "*ran $($floor.Minimum - 1) tests; at least $($floor.Minimum) must run*" `
            -Message "Too few native $($floor.Suite) package tests must fail." `
            -Action { & $lifecycleScript -Suite $floor.Suite }
    }
    $global:OpenBladeMockExecutedTests = 550
    foreach ($verb in @('restore', 'build', 'test')) {
        $global:OpenBladeMockDotNetFailure = $verb
        Assert-ThrowsLike -Pattern "*package $(if ($verb -eq 'test') { 'tests' } else { $verb }) failed with exit code 5*" -Message `
            "A failed native package $verb must fail the lane." -Action { & $lifecycleScript }
    }
    $global:OpenBladeMockDotNetFailure = ''

    $global:OpenBladeMockDotNetCalls.Clear()
    $contractPlan = [ordered]@{
        mode = 'affected'
        contractRestoreProjects = @(
            'src/OpenBlade.Tray/OpenBlade.Tray.csproj',
            'build/installer/OpenBlade.Installer.UI.Tests/OpenBlade.Installer.UI.Tests.csproj')
        contractTests = @()
    } | ConvertTo-Json -Compress
    & $runner -Lane Contracts -PlanJson $contractPlan
    $contractRestores = @($global:OpenBladeMockDotNetCalls | Where-Object {
            $_[0] -eq 'restore'
        })
    Assert-Equal 2 $contractRestores.Count `
        'Contracts must restore every declared renderer project.'
    $previewRestore = @($contractRestores | Where-Object {
            $_[1] -eq 'src/OpenBlade.Tray/OpenBlade.Tray.csproj'
        })[0]
    if (($previewRestore -join '|') -notlike '*OpenBladeLocalizationPreview=true*') {
        throw 'The Tray contract restore must select localization-preview assets.'
    }

    $global:OpenBladeMockDotNetCalls.Clear()
    $trayPublishPlan = [ordered]@{
        mode = 'affected'
        publishProjects = @('src/OpenBlade.Tray/OpenBlade.Tray.csproj')
    } | ConvertTo-Json -Compress
    & $runner `
        -Lane Publish `
        -PlanJson $trayPublishPlan `
        -ComponentOutputRoot $temporaryRoot
    $publishCall = @($global:OpenBladeMockDotNetCalls | Where-Object {
        $_[0] -eq 'publish'
    })
    Assert-Equal 1 $publishCall.Count 'Publish must execute once per selected component.'
    if (($publishCall[0] -join '|') -notlike '*--self-contained|false*--output*OpenBlade.Tray*') {
        throw 'Affected component publish is missing its production output arguments.'
    }

    $protocolPublishPlan = [ordered]@{
        mode = 'affected'
        publishProjects = @(
            'src/OpenBlade.Capture/OpenBlade.Capture.csproj',
            'src/OpenBlade.Service/OpenBlade.Service.csproj')
    } | ConvertTo-Json -Compress
    & $runner `
        -Lane Publish `
        -PlanJson $protocolPublishPlan `
        -ComponentOutputRoot $temporaryRoot
    $protocolCalls = @($global:OpenBladeMockDotNetCalls | Where-Object { $_[0] -eq 'publish' })
    foreach ($expectedPublish in @(
            @{ Project = 'OpenBlade.Capture'; SelfContained = 'true' },
            @{ Project = 'OpenBlade.Service'; SelfContained = 'false' })) {
        $matchingCall = @($protocolCalls | Where-Object { ($_[1] -split '/')[-1] -eq ($expectedPublish.Project + '.csproj') })
        if ($matchingCall.Count -ne 1 -or ($matchingCall[0] -join '|') -notlike "*--self-contained|$($expectedPublish.SelfContained)*") {
            throw "$($expectedPublish.Project) did not use its production runtime boundary."
        }
    }
    [IO.File]::WriteAllBytes($captureProtocol, [byte[]](3, 2, 1))
    Assert-ThrowsLike -Pattern '*different Protocol assemblies*' -Message `
        'Protocol consumers must reject inconsistent published assemblies.' -Action {
        & $runner `
            -Lane Publish `
            -PlanJson $protocolPublishPlan `
            -ComponentOutputRoot $temporaryRoot
    }
}
finally {
    Remove-Item Function:\dotnet
    Remove-Variable OpenBladeMockDotNetCalls, OpenBladeMockDotNetFailure, OpenBladeMockExecutedTests -Scope Global
    $resolvedTemporaryRoot = [IO.Path]::GetFullPath($temporaryRoot)
    $resolvedSystemTemporaryRoot = [IO.Path]::GetFullPath(
        [IO.Path]::GetTempPath()).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
    if (-not $resolvedTemporaryRoot.StartsWith(
            $resolvedSystemTemporaryRoot,
            [StringComparison]::OrdinalIgnoreCase)) {
        throw "Unexpected affected-CI test cleanup target: $resolvedTemporaryRoot"
    }
    if ([IO.Directory]::Exists($resolvedTemporaryRoot)) {
        [IO.Directory]::Delete($resolvedTemporaryRoot, $true)
    }
}

$wrongMode = [ordered]@{
    mode = 'full'
    contractRestoreProjects = @()
    contractTests = @()
} | ConvertTo-Json -Compress
Assert-ThrowsLike -Pattern "*requires mode 'affected'*" -Message `
    'The affected runner must reject a full plan.' -Action {
    & $runner -Lane Contracts -PlanJson $wrongMode
}

$unsafe = [ordered]@{
    mode = 'affected'
    contractRestoreProjects = @()
    contractTests = @('../outside.Tests.ps1')
} | ConvertTo-Json -Compress
Assert-ThrowsLike -Pattern '*unsafe path*' -Message `
    'The affected runner must reject traversal outside the repository.' -Action {
    & $runner -Lane Contracts -PlanJson $unsafe
}

$wrongLane = [ordered]@{
    mode = 'affected'
    contractRestoreProjects = @()
    contractTests = @('build/BuildIdentity.Tests.ps1')
} | ConvertTo-Json -Compress
Assert-ThrowsLike -Pattern '*outside its lane*' -Message `
    'The affected runner must reject scripts outside Build.Tests.' -Action {
    & $runner -Lane Contracts -PlanJson $wrongLane
}

if (Get-Command dotnet -CommandType Function -ErrorAction SilentlyContinue) {
    throw 'The affected runner tests must remove their global dotnet function.'
}
if (Get-Variable OpenBladeMockDotNetCalls -Scope Global -ErrorAction SilentlyContinue) {
    throw 'The affected runner tests must remove their global call collection.'
}

Write-Host 'Affected CI runner tests passed.'
