[CmdletBinding()]
param(
    # A new directory. The builds run in a sibling work directory on its volume.
    [Parameter(Mandatory)][string]$Output,
    # The package channel whose version the images state, with a Nightly's number.
    [ValidateSet('Stable', 'Nightly', 'LocalDev')][string]$BuildChannel = 'LocalDev',
    [ValidateRange(0, 65535)][int]$BuildRevision = 0
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'NativeRoles.ps1')

if ($env:OS -ne 'Windows_NT') { throw 'Native role images need Windows x64 and the MSVC tools.' }
New-OpenBladeNativeRolePackage -Repository (Split-Path -Parent $PSScriptRoot) -Output $Output -BuildChannel $BuildChannel -BuildRevision $BuildRevision
