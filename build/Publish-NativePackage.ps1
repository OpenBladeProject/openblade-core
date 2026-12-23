[CmdletBinding()]
param(
    # A new folder on the checkout's volume. It appears only when every check has passed.
    [Parameter(Mandatory)][string]$Output,
    # A reserved 65535.x.y.z version. The default is the next one of this user.
    [string]$LocalDevVersion,
    # Pinned prerequisites. Without a path, each one comes from the build cache or its download page.
    [string]$VcRedistPath,
    [string]$DotNetRuntimePath,
    [string]$PawnIoInstallerPath,
    # Signs the program files. Without a thumbprint, the package stays unsigned.
    [string]$ImageSignerThumbprint,
    [string]$SignTool,
    [string]$TimestampUrl = 'http://timestamp.digicert.com',
    # Signs the release manifest that a deployment reads.
    [ValidateSet('None', 'LocalDev', 'Stable')][string]$ManifestSigner = 'None',
    [string]$TpmKeyName
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'NativePackage.ps1')

if ($env:OS -ne 'Windows_NT') { throw 'A native package needs Windows x64 and the MSVC tools.' }
New-OpenBladeNativePackage -Repository (Split-Path -Parent $PSScriptRoot) @PSBoundParameters
