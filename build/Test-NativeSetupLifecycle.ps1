# Runs the Setup and Service tests that compile only with the native package
# fixtures, such as the lifecycle rehearsal. The solution's test run leaves them
# out, and the filter keeps most other tests from running a second time.
# The tests are offline: Windows is scripted and packages are private folders.
[CmdletBinding()]
param(
    [ValidateSet('Setup', 'Service')][string[]]$Suite = @('Setup', 'Service'),
    [ValidateSet('Debug', 'Release')][string]$Configuration = 'Debug')

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

# The fewest tests each suite may run. The selected Service classes hold 33
# tests and all but five also compile without the fixtures, so only the whole
# count shows that those five ran. Setup's classes hold 552.
$minimumTests = @{ Setup = 550; Service = 33 }

# These properties select an output folder of their own. A build without the
# first one succeeds and leaves these tests out, so every command takes both.
$properties = @('-p:OpenBladeNativePackageTests=true', '-p:NuGetAudit=false')

$results = Join-Path ([IO.Path]::GetTempPath()) ('openblade-native-tests-' + [Guid]::NewGuid().ToString('N'))
foreach ($name in $Suite) {
    $projectDirectory = Join-Path (Split-Path -Parent $PSScriptRoot) "tests/OpenBlade.$name.Tests"
    $project = Join-Path $projectDirectory "OpenBlade.$name.Tests.csproj"

    # Test files are named after their class.
    $fixtureTests = @(Get-ChildItem -LiteralPath $projectDirectory -Filter '*Tests.cs' -File |
            Where-Object { Select-String -LiteralPath $_.FullName -Pattern '#if OPENBLADE_NATIVE_PACKAGE_TESTS' -SimpleMatch -Quiet } |
            ForEach-Object { "FullyQualifiedName~.$($_.BaseName)." })
    if ($fixtureTests.Count -eq 0) { throw "No native $name package tests were found." }

    & dotnet restore $project @properties
    if ($LASTEXITCODE -ne 0) { throw "Native $name package restore failed with exit code $LASTEXITCODE." }
    & dotnet build $project --configuration $Configuration @properties --no-restore -m:1 --verbosity minimal
    if ($LASTEXITCODE -ne 0) { throw "Native $name package build failed with exit code $LASTEXITCODE." }
    & dotnet test $project --configuration $Configuration @properties --no-build --no-restore --verbosity minimal `
        --filter ($fixtureTests -join '|') --logger "trx;LogFileName=$name.trx" --results-directory $results `
        '--' 'RunConfiguration.TreatNoTestsAsError=true'
    if ($LASTEXITCODE -ne 0) { throw "Native $name package tests failed with exit code $LASTEXITCODE." }

    # Skipped tests do not count as executed.
    [xml]$report = Get-Content -LiteralPath (Join-Path $results "$name.trx") -Raw
    $executed = [int]$report.TestRun.ResultSummary.Counters.executed
    Remove-Item -LiteralPath $results -Recurse -Force
    if ($executed -lt $minimumTests[$name]) {
        throw "Native $name package tests ran $executed tests; at least $($minimumTests[$name]) must run."
    }
    Write-Host "Native $name package tests ran $executed tests."
}
