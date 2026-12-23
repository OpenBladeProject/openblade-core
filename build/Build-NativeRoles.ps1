[CmdletBinding()]
param(
    # A new directory. The builds run in a sibling work directory on its volume.
    [Parameter(Mandatory)][string]$Output
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'NativeRoles.ps1')

if ($env:OS -ne 'Windows_NT') { throw 'Native role images need Windows x64 and the MSVC tools.' }
New-OpenBladeNativeRolePackage -Repository (Split-Path -Parent $PSScriptRoot) -Output $Output
