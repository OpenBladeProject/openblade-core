#Requires -Version 7.0
<#
  Builds the unsigned "parked GPU" driver package. Needs Visual Studio 2022 and WDK 10.0.26100.
  The GitHub workflow gpu-park-driver.yml runs it. The reviewed result is committed in package/, so that
  building OpenBlade does not need the WDK. provenance.json ties that result to the source.

    -Output        an empty folder for the package
    -TestHardware  also writes a package for a dummy device, for the workflow's tests only
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Output,
    [string]$TestHardware
)
Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

$name = 'OpenBladeGpuPark'
$kitVersion = '10.0.26100.0'
$kit = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10'
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$visualStudio = & $vswhere -latest -version '[17.0,18.0)' -property installationPath
if (-not $visualStudio) { throw 'Visual Studio 2022 was not found.' }

function Invoke-Tool([string]$Path, [string[]]$Arguments) {
    & $Path @Arguments | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$(Split-Path -Leaf $Path) failed with exit code $LASTEXITCODE" }
}
function New-Catalog([string]$Package) {
    Invoke-Tool (Join-Path $kit "bin\$kitVersion\x86\inf2cat.exe") @("/driver:$Package", '/os:10_CO_X64,10_NI_X64,10_GE_X64', '/verbose')
    # Inf2Cat writes the name in lower case.
    $catalog = Get-ChildItem -LiteralPath $Package -Filter '*.cat' | Select-Object -First 1
    Rename-Item -LiteralPath $catalog.FullName -NewName "$name.tmp"
    Rename-Item -LiteralPath (Join-Path $Package "$name.tmp") -NewName "$name.cat"
}

Invoke-Tool (Join-Path $visualStudio 'MSBuild\Current\Bin\amd64\MSBuild.exe') @(
    (Join-Path $PSScriptRoot "$name.vcxproj"), '/t:Rebuild', '/p:Configuration=Release', '/p:Platform=x64', '/m', '/v:minimal')

New-Item -ItemType Directory -Path $Output -Force | Out-Null
$Output = (Resolve-Path -LiteralPath $Output).Path
if (Get-ChildItem -LiteralPath $Output -Force) { throw 'The output folder must be empty.' }
foreach ($file in "$name.dll", "$name.inf") {
    $built = @(Get-ChildItem -LiteralPath (Join-Path $PSScriptRoot 'x64') -Recurse -File -Filter $file)
    if ($built.Count -eq 0) { throw "The build did not produce $file." }
    Copy-Item -LiteralPath $built[0].FullName -Destination $Output
}

# Windows has no Visual C++ runtime of its own: a dependency on it would stop the driver from loading.
$dumpbin = (Get-ChildItem (Join-Path $visualStudio 'VC\Tools\MSVC\*\bin\Hostx64\x64\dumpbin.exe') | Select-Object -Last 1).FullName
$dependencies = & $dumpbin /nologo /dependents (Join-Path $Output "$name.dll")
$dependencies | Out-Host
if ($dependencies -match 'VCRUNTIME|MSVCP|ucrtbased') { throw 'The driver depends on the Visual C++ runtime.' }

# The INF borrows this section from Windows. A wrong name would be ignored without an error.
if (-not (Select-String -Path "$env:windir\INF\machine.inf" -Pattern '^\[PciD3ColdSupported\.HW\]' -Quiet)) {
    throw 'machine.inf has no [PciD3ColdSupported.HW] section.'
}
Invoke-Tool (Join-Path $kit "Tools\$kitVersion\x64\infverif.exe") @('/v', '/w', (Join-Path $Output "$name.inf"))
New-Catalog $Output

if ($TestHardware) {
    # The same driver for a dummy device. The dummies carry these as compatible IDs, just as an NVIDIA GPU carries the real ones.
    New-Item -ItemType Directory -Path $TestHardware -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $Output "$name.dll") -Destination $TestHardware
    $inf = (Get-Content -LiteralPath (Join-Path $Output "$name.inf") -Raw).Replace('PCI\VEN_10DE', 'ROOT\OpenBladeParkTest')
    if (-not $inf.Contains('ROOT\OpenBladeParkTest&CC_0300')) { throw 'The INF no longer has the ID that the dummy devices use.' }
    [IO.File]::WriteAllText((Join-Path (Resolve-Path $TestHardware).Path "$name.inf"), $inf, [Text.Encoding]::ASCII)
    New-Catalog (Resolve-Path $TestHardware).Path
}

. (Join-Path $PSScriptRoot '..\..\build\GpuParkDriver.ps1')
$provenance = [ordered]@{
    schemaVersion = 1
    sourceSha256  = Get-GpuParkDriverSourceHash -Source $PSScriptRoot
    files         = [ordered]@{}
}
foreach ($file in "$name.cat", "$name.dll", "$name.inf") {
    $provenance.files[$file] = (Get-FileHash -LiteralPath (Join-Path $Output $file) -Algorithm SHA256).Hash.ToLowerInvariant()
}
[IO.File]::WriteAllText((Join-Path $Output 'provenance.json'), (($provenance | ConvertTo-Json) -replace "`r", '') + "`n")
