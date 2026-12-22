# Runs the Setup tests that compile only with the native package fixtures,
# such as the lifecycle rehearsal. The solution's test run leaves them out, and
# the filter keeps the rest of Setup's tests from running a second time.
# The tests are offline: Windows is scripted and packages are private folders.
[CmdletBinding()]
param([ValidateSet('Debug', 'Release')][string]$Configuration = 'Debug')

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
$projectDirectory = Join-Path (Split-Path -Parent $PSScriptRoot) 'tests/OpenBlade.Setup.Tests'
$project = Join-Path $projectDirectory 'OpenBlade.Setup.Tests.csproj'

# Test files are named after their class.
$fixtureTests = @(Get-ChildItem -LiteralPath $projectDirectory -Filter '*Tests.cs' -File |
        Where-Object { Select-String -LiteralPath $_.FullName -Pattern '#if OPENBLADE_NATIVE_PACKAGE_TESTS' -SimpleMatch -Quiet } |
        ForEach-Object { "FullyQualifiedName~.$($_.BaseName)." })
if ($fixtureTests.Count -eq 0) { throw 'No native Setup lifecycle tests were found.' }

# These properties select an output folder of their own.
$properties = @('-p:OpenBladeNativePackageTests=true', '-p:NuGetAudit=false')
& dotnet restore $project @properties
if ($LASTEXITCODE -ne 0) { throw "Native Setup lifecycle restore failed with exit code $LASTEXITCODE." }
& dotnet build $project --configuration $Configuration @properties --no-restore -m:1 --verbosity minimal
if ($LASTEXITCODE -ne 0) { throw "Native Setup lifecycle build failed with exit code $LASTEXITCODE." }
& dotnet test $project --configuration $Configuration @properties --no-build --no-restore --verbosity minimal `
    --filter ($fixtureTests -join '|') '--' 'RunConfiguration.TreatNoTestsAsError=true'
if ($LASTEXITCODE -ne 0) { throw "Native Setup lifecycle tests failed with exit code $LASTEXITCODE." }
