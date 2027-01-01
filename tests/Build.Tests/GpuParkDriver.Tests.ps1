[CmdletBinding()]
param()
$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. (Join-Path $repository 'build/GpuParkDriver.ps1')
$source = Join-Path $repository 'native/gpu-park-driver'
$root = Join-Path ([IO.Path]::GetTempPath()) ('OpenBlade.GpuParkDriver.' + [Guid]::NewGuid().ToString('N'))

function Assert-Refused([string]$Change, [scriptblock]$Action, [string]$Message) {
    $copy = Join-Path $root ([Guid]::NewGuid().ToString('N'))
    Copy-Item -LiteralPath $source -Destination $copy -Recurse
    & $Action $copy
    try { Assert-GpuParkDriverPackage -Source $copy }
    catch {
        if ($_.Exception.Message -like $Message) { return }
        throw
    }
    throw "The driver package was accepted with $Change."
}

try {
    [void][IO.Directory]::CreateDirectory($root)
    # The committed package was built from the committed source.
    Assert-GpuParkDriverPackage -Source $source
    if ((Get-Item (Join-Path $source 'package/OpenBladeGpuPark.cat')).Length -gt 4096 -or
        (Get-AuthenticodeSignature (Join-Path $source 'package/OpenBladeGpuPark.dll')).Status -ne 'NotSigned') {
        throw 'The driver package must be committed unsigned. Each PC signs its own copy.'
    }

    Assert-Refused 'newer source' { param($c) Add-Content (Join-Path $c 'OpenBladeGpuPark.c') '/* changed */' } '*not built from the current source*'
    Assert-Refused 'a changed driver' { param($c) Add-Content (Join-Path $c 'package/OpenBladeGpuPark.dll') 'x' } '*does not match its provenance*'
    Assert-Refused 'an extra file' { param($c) Set-Content (Join-Path $c 'package/extra.txt') 'x' } '*missing or unexpected files*'

    $payload = Join-Path $root 'payload'
    [void][IO.Directory]::CreateDirectory($payload)
    Add-GpuParkDriverPayload -Repository $repository -Payload $payload
    $names = @(Get-ChildItem (Join-Path $payload 'gpu-park-driver') | ForEach-Object { $_.Name })
    if (Compare-Object $names @('LICENSE.txt', 'OpenBladeGpuPark.cat', 'OpenBladeGpuPark.dll', 'OpenBladeGpuPark.inf')) {
        throw "Unexpected driver payload: $names"
    }
    Write-Output 'Parked GPU driver package tests passed.'
}
finally {
    $resolved = [IO.Path]::GetFullPath($root)
    $expected = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\') + '\OpenBlade.GpuParkDriver.'
    if (-not $resolved.StartsWith($expected, [StringComparison]::OrdinalIgnoreCase)) { throw 'Unexpected temporary test root.' }
    if (Test-Path -LiteralPath $resolved) { Remove-Item -LiteralPath $resolved -Recurse -Force }
}
