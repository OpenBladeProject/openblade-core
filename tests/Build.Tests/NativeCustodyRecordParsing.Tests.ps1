[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)

function Assert-True {
    param(
        [Parameter(Mandatory)][bool]$Condition,
        [Parameter(Mandatory)][string]$Message
    )

    if (-not $Condition) {
        throw $Message
    }
}

# Custody admission fences an InvalidDataException but leaves a raw
# FormatException unclassified, so every custody record decodes base64 through
# NativeCanonical.Base64, which names the record and converts the failure.
$custodyRoot = Join-Path $repository 'src\OpenBlade.NativeCustody'
$canonical = Join-Path $custodyRoot 'NativeCanonical.cs'
$rawDecode = 'Convert.FromBase64String('
$sources = @(Get-ChildItem -LiteralPath $custodyRoot -Filter '*.cs' -File -Recurse | Where-Object {
        $relative = $_.FullName.Substring($custodyRoot.Length + 1)
        -not ($relative.StartsWith('bin\', [StringComparison]::OrdinalIgnoreCase) -or
            $relative.StartsWith('obj\', [StringComparison]::OrdinalIgnoreCase))
    })
Assert-True ($sources.Count -gt 0) 'The native custody sources were not found.'
$rawCallers = @($sources | Where-Object {
        $_.FullName -ne $canonical -and
        [IO.File]::ReadAllText($_.FullName).IndexOf($rawDecode, [StringComparison]::Ordinal) -ge 0
    } | ForEach-Object { $_.FullName.Substring($repository.Length + 1) })
Assert-True ($rawCallers.Count -eq 0) `
    "Native custody records must decode base64 through NativeCanonical.Base64: $($rawCallers -join ', ')"
$canonicalSource = [IO.File]::ReadAllText($canonical)
Assert-True ($canonicalSource.IndexOf('internal static byte[] Base64(string field, string record)', [StringComparison]::Ordinal) -ge 0 -and
    $canonicalSource.IndexOf('catch (FormatException error) { throw new InvalidDataException(', [StringComparison]::Ordinal) -ge 0) `
    'NativeCanonical.Base64 must convert a malformed field into InvalidDataException.'

Write-Host 'Native custody record parsing contract passed.'
