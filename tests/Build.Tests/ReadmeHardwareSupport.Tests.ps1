[CmdletBinding()]
param()

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$readme = Get-Content -LiteralPath (Join-Path $repository 'README.md')
$agents = Get-Content -LiteralPath (Join-Path $repository 'AGENTS.md')

function Assert-ModelNumber {
    param(
        [Parameter(Mandatory)][string]$Model,
        [Parameter(Mandatory)][string]$Expected
    )

    $row = @($readme | Where-Object { $_ -match "^\| .*``$Model``.*\|$" })
    if ($row.Count -ne 1) {
        throw "Expected exactly one README hardware-support row for $Model."
    }

    $cells = $row[0].Split('|')
    if ($cells.Length -ne 4) {
        throw "README hardware-support row for $Model must contain only laptop and model number."
    }

    if ($cells[1] -match '\bexperimental\b') {
        throw "README must not classify supported model $Model as experimental."
    }

    $actual = $cells[2].Trim()
    if ($actual -cne $Expected) {
        throw "README model number for $Model must be '$Expected'; received '$actual'."
    }
}

function Assert-UsbIdentity {
    param(
        [Parameter(Mandatory)][string]$Model,
        [Parameter(Mandatory)][string]$Expected
    )

    $line = @($agents | Where-Object { $_ -cmatch "$Model \(``$Expected``\)" })
    if ($line.Count -lt 1) {
        throw "AGENTS.md must record the admitted USB identity '$Expected' for $Model."
    }
}

$header = @($readme | Where-Object { $_ -eq '| Laptop | Model number |' })
if ($header.Count -ne 1) {
    throw 'README hardware support must use the brief laptop and model number table.'
}

Assert-ModelNumber -Model 'RZ09-0581' -Expected '`RZ09-0581`'
Assert-ModelNumber -Model 'RZ09-0528' -Expected '`RZ09-0528`'
Assert-ModelNumber -Model 'RZ09-0529' -Expected '`RZ09-0529`'
Assert-ModelNumber -Model 'RZ09-0508' -Expected '`RZ09-0508`'
Assert-ModelNumber -Model 'RZ09-0510' -Expected '`RZ09-0510`'
Assert-ModelNumber -Model 'RZ09-0509' -Expected '`RZ09-0509`'
Assert-ModelNumber -Model 'RZ09-0483' -Expected '`RZ09-0483`'
Assert-ModelNumber -Model 'RZ09-0482' -Expected '`RZ09-0482`'
Assert-ModelNumber -Model 'RZ09-0530' -Expected '`RZ09-0530`'
Assert-ModelNumber -Model 'RZ09-0301' -Expected '`RZ09-0301`'
Assert-ModelNumber -Model 'RZ09-0313' -Expected '`RZ09-0313`'
Assert-ModelNumber -Model 'RZ09-0300' -Expected '`RZ09-0300`'
Assert-ModelNumber -Model 'RZ09-0330' -Expected '`RZ09-0330`'
Assert-ModelNumber -Model 'RZ09-0351' -Expected '`RZ09-0351`'
Assert-ModelNumber -Model 'RZ09-0369' -Expected '`RZ09-0369`'
Assert-ModelNumber -Model 'RZ09-0328' -Expected '`RZ09-0328`'
Assert-ModelNumber -Model 'RZ09-0370' -Expected '`RZ09-0370`'
Assert-ModelNumber -Model 'RZ09-0427' -Expected '`RZ09-0427`'
Assert-ModelNumber -Model 'RZ09-0421' -Expected '`RZ09-0421`'
Assert-ModelNumber -Model 'RZ09-0423' -Expected '`RZ09-0423`'
Assert-ModelNumber -Model 'RZ09-0484' -Expected '`RZ09-0484`'
Assert-ModelNumber -Model 'RZ09-0406' -Expected '`RZ09-0406`'
Assert-ModelNumber -Model 'RZ09-0409' -Expected '`RZ09-0409`'
Assert-ModelNumber -Model 'RZ09-0287' -Expected '`RZ09-0287`'
Assert-ModelNumber -Model 'RZ09-0314' -Expected '`RZ09-0314`'
Assert-ModelNumber -Model 'RZ09-0582' -Expected '`RZ09-0582`'
Assert-ModelNumber -Model 'RZ09-0485' -Expected '`RZ09-0485`'
Assert-ModelNumber -Model 'RZ09-0410' -Expected '`RZ09-0410`'
Assert-ModelNumber -Model 'RZ09-0368' -Expected '`RZ09-0368`'
Assert-ModelNumber -Model 'RZ09-0367' -Expected '`RZ09-0367`'
Assert-ModelNumber -Model 'RZ09-0329' -Expected '`RZ09-0329`'
Assert-ModelNumber -Model 'RZ09-0327' -Expected '`RZ09-0327`'
Assert-ModelNumber -Model 'RZ09-03102' -Expected '`RZ09-03102`'
Assert-ModelNumber -Model 'RZ09-0310' -Expected '`RZ09-0310`'
Assert-ModelNumber -Model 'RZ09-03135' -Expected '`RZ09-03135`'
Assert-ModelNumber -Model 'RZ09-0288' -Expected '`RZ09-0288`'
Assert-ModelNumber -Model 'RZ09-0281' -Expected '`RZ09-0281`'
Assert-ModelNumber -Model 'RZ09-0238' -Expected '`RZ09-0238`'
Assert-ModelNumber -Model 'RZ09-0270' -Expected '`RZ09-0270`'

$supportedRows = @($readme | Where-Object { $_ -match '^\| .*`RZ09-\d{4,5}`.*\|$' })
# RZ09-0238 is one row for two laptops, so there are 39 rows for 40 profiles.
if ($supportedRows.Count -ne 39) {
    throw 'README must list all thirty-nine reviewed supported model numbers.'
}
$supportText = $readme -join "`n"
# Keep the introduction brief; detailed evidence and validation status belong
# in the linked support guide rather than a required README disclaimer.
if ($supportText -notmatch '\[[^\]]+\]\(docs/experimental-blade-support\.md\)') {
    throw 'README must link the source-reviewed model, recovery, and tester guide.'
}

$previousYear = [int]::MaxValue
foreach ($row in @($readme | Where-Object { $_ -match '^\| .*`RZ09-\d{4,5}`.*\|$' })) {
    $yearMatch = [regex]::Match($row.Split('|')[1], '20\d{2}')
    if (-not $yearMatch.Success) {
        throw 'README laptops must include their model year.'
    }
    $year = [int]$yearMatch.Value
    if ($year -gt $previousYear) {
        throw 'README laptops must be ordered by model year, newest first.'
    }
    $previousYear = $year
}

# The README is written for laptop owners, so USB identifiers stay out of it and
# are pinned where the admitted targets are declared instead.
$identifiers = @($readme | Where-Object { $_ -match '1532:[0-9A-Fa-f]{4}' })
if ($identifiers.Count -ne 0) {
    throw 'README must stay free of USB identifiers; they belong in AGENTS.md and the developer docs.'
}

Assert-UsbIdentity -Model 'RZ09-0581' -Expected '1532:02E0'
Assert-UsbIdentity -Model 'RZ09-0528' -Expected '1532:02C6'
Assert-UsbIdentity -Model 'RZ09-0529' -Expected '1532:02C7'
Assert-UsbIdentity -Model 'RZ09-0508' -Expected '1532:02B6'
Assert-UsbIdentity -Model 'RZ09-0510' -Expected '1532:02B7'
Assert-UsbIdentity -Model 'RZ09-0509' -Expected '1532:02B8'
Assert-UsbIdentity -Model 'RZ09-0483' -Expected '1532:029F'
Assert-UsbIdentity -Model 'RZ09-0482' -Expected '1532:029D'
Assert-UsbIdentity -Model 'RZ09-0530' -Expected '1532:02C5'
Assert-UsbIdentity -Model 'RZ09-0301' -Expected '1532:0245'
Assert-UsbIdentity -Model 'RZ09-0313' -Expected '1532:024B'
Assert-UsbIdentity -Model 'RZ09-0300' -Expected '1532:0246'
Assert-UsbIdentity -Model 'RZ09-0330' -Expected '1532:0253'
Assert-UsbIdentity -Model 'RZ09-0351' -Expected '1532:0268'
Assert-UsbIdentity -Model 'RZ09-0369' -Expected '1532:026F'
Assert-UsbIdentity -Model 'RZ09-0328' -Expected '1532:0255'
Assert-UsbIdentity -Model 'RZ09-0370' -Expected '1532:0270'
Assert-UsbIdentity -Model 'RZ09-0427' -Expected '1532:028C'
Assert-UsbIdentity -Model 'RZ09-0421' -Expected '1532:028A'
Assert-UsbIdentity -Model 'RZ09-0423' -Expected '1532:028B'
Assert-UsbIdentity -Model 'RZ09-0484' -Expected '1532:02A0'
Assert-UsbIdentity -Model 'RZ09-0406' -Expected '1532:0279'
Assert-UsbIdentity -Model 'RZ09-0409' -Expected '1532:0276'
Assert-UsbIdentity -Model 'RZ09-0287' -Expected '1532:0234'
Assert-UsbIdentity -Model 'RZ09-0314' -Expected '1532:024C'
Assert-UsbIdentity -Model 'RZ09-0582' -Expected '1532:02E1'
Assert-UsbIdentity -Model 'RZ09-0485' -Expected '1532:029E'
Assert-UsbIdentity -Model 'RZ09-0410' -Expected '1532:027A'
Assert-UsbIdentity -Model 'RZ09-0368' -Expected '1532:026E'
Assert-UsbIdentity -Model 'RZ09-0367' -Expected '1532:026D'
Assert-UsbIdentity -Model 'RZ09-0329' -Expected '1532:0256'
Assert-UsbIdentity -Model 'RZ09-0327' -Expected '1532:0259'
Assert-UsbIdentity -Model 'RZ09-03102' -Expected '1532:0252'
Assert-UsbIdentity -Model 'RZ09-0310' -Expected '1532:024A'
Assert-UsbIdentity -Model 'RZ09-03135' -Expected '1532:024D'
Assert-UsbIdentity -Model 'RZ09-0288' -Expected '1532:023A'
Assert-UsbIdentity -Model 'RZ09-0281' -Expected '1532:0239'
Assert-UsbIdentity -Model 'RZ09-0238' -Expected '1532:0233'
Assert-UsbIdentity -Model 'RZ09-0238' -Expected '1532:0240'
Assert-UsbIdentity -Model 'RZ09-0270' -Expected '1532:023B'

Write-Host 'README hardware-support tests passed.'
