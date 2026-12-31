# The unsigned "parked GPU" driver package that OpenBlade ships. It is built from native/gpu-park-driver by the
# gpu-park-driver.yml workflow and committed, because building it needs the Windows Driver Kit.
$script:GpuParkDriverSources = @('Build-Package.ps1', 'OpenBladeGpuPark.c', 'OpenBladeGpuPark.inx', 'OpenBladeGpuPark.vcxproj')
$script:GpuParkDriverFiles = @('OpenBladeGpuPark.cat', 'OpenBladeGpuPark.dll', 'OpenBladeGpuPark.inf')

function Get-GpuParkDriverSourceHash {
    param([Parameter(Mandatory)][string]$Source)

    # Line endings may differ between checkouts, so they do not count.
    $text = foreach ($name in $script:GpuParkDriverSources) {
        "$name`n" + ([IO.File]::ReadAllText((Join-Path $Source $name)) -replace "`r", '')
    }
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $hash = $sha.ComputeHash([Text.Encoding]::UTF8.GetBytes(($text -join "`n")))
        return ([BitConverter]::ToString($hash) -replace '-', '').ToLowerInvariant()
    }
    finally { $sha.Dispose() }
}

function Assert-GpuParkDriverPackage {
    param([Parameter(Mandatory)][string]$Source)

    $package = Join-Path $Source 'package'
    $provenance = Get-Content -LiteralPath (Join-Path $package 'provenance.json') -Raw | ConvertFrom-Json
    if ($provenance.schemaVersion -ne 1 -or
        $provenance.sourceSha256 -cne (Get-GpuParkDriverSourceHash -Source $Source)) {
        throw 'The parked GPU driver package was not built from the current source. Run the gpu-park-driver workflow and commit its package.'
    }
    $expected = @($script:GpuParkDriverFiles) + 'provenance.json'
    $actual = @(Get-ChildItem -LiteralPath $package -Force | ForEach-Object { $_.Name })
    if (Compare-Object -CaseSensitive $expected $actual) { throw 'The parked GPU driver package has missing or unexpected files.' }
    foreach ($name in $script:GpuParkDriverFiles) {
        $hash = (Get-FileHash -LiteralPath (Join-Path $package $name) -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($provenance.files.$name -cne $hash) { throw "The parked GPU driver file does not match its provenance: $name" }
    }
}

function Add-GpuParkDriverPayload {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Payload
    )

    $source = Join-Path $Repository 'native\gpu-park-driver'
    Assert-GpuParkDriverPackage -Source $source
    $destination = Join-Path $Payload 'gpu-park-driver'
    if (Test-Path -LiteralPath $destination) { throw 'The payload already has a parked GPU driver.' }
    New-Item -ItemType Directory -Path $destination | Out-Null
    foreach ($name in $script:GpuParkDriverFiles) {
        Copy-Item -LiteralPath (Join-Path $source "package\$name") -Destination $destination
    }
    Copy-Item -LiteralPath (Join-Path $source 'LICENSE.txt') -Destination $destination
}
