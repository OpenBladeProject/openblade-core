Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

# The production component uses this stricter committed-input release recipe.
$script:OpenBladeNativeFileName = 'openblade_ffi.dll'
$script:OpenBladeNativeManifestName = 'OpenBlade.Native.provenance.json'

function Get-OpenBladeSharedCargoCache {
    param([Parameter(Mandatory)][string]$Repository)

    # Linked worktrees and short junction views retain the main repository name,
    # so build steps share both the artifact directory and its publication lease.
    $commonDirectory = & git -C $Repository rev-parse --path-format=absolute --git-common-dir
    if ($LASTEXITCODE -ne 0 -or -not $commonDirectory) { throw 'Cannot determine shared Cargo cache identity.' }
    $repositoryName = Split-Path -Leaf (Split-Path -Parent ([string]$commonDirectory).Trim())
    # Checkout names can be historical or task-specific. The origin repository
    # name keeps linked worktrees in the same canonical build cache.
    $origin = & git -C $Repository config --get remote.origin.url
    if ($LASTEXITCODE -eq 0 -and $origin) {
        $originPath = ([string]$origin).Trim()
        [uri]$originUri = $null
        if ([uri]::TryCreate($originPath, [UriKind]::Absolute, [ref]$originUri) -and
            $originUri.Scheme -in @('http', 'https', 'ssh', 'git', 'file')) {
            $originPath = [uri]::UnescapeDataString($originUri.AbsolutePath)
        }
        $originPath = $originPath.TrimEnd('/', '\')
        # A local clone may name the Git directory rather than the worktree.
        if ($originPath -match '(?i)[/\\]\.git$') { $originPath = $originPath.Substring(0, $originPath.Length - 5) }
        if ($originPath -eq '.git') { $originPath = Split-Path -Parent ([string]$commonDirectory).Trim() }
        $repositoryName = ($originPath.TrimEnd('/', '\') -split '[/\\:]')[-1] -replace '(?i)\.git$', ''
        if ([string]::IsNullOrWhiteSpace($repositoryName) -or
            $repositoryName.IndexOfAny([IO.Path]::GetInvalidFileNameChars()) -ge 0 -or
            $repositoryName -in @('.', '..') -or
            ($env:OS -eq 'Windows_NT' -and ($repositoryName.EndsWith('.') -or $repositoryName.EndsWith(' ')))) {
            throw 'Cannot determine a safe repository name for the shared Cargo cache.'
        }
    }
    elseif ($LASTEXITCODE -ne 1) { throw 'Cannot read the repository identity for the shared Cargo cache.' }
    if (-not $repositoryName) { throw 'Cannot determine shared Cargo cache repository name.' }
    # Windows directory lookup ignores case, but named mutex lookup does not.
    # Both names must identify the same cache even when origin casing differs.
    if ($env:OS -eq 'Windows_NT') { $repositoryName = $repositoryName.ToLowerInvariant() }
    $cacheRoot = if ($env:OS -eq 'Windows_NT') { 'C:\build-cache\cargo' }
        else { Join-Path ([IO.Path]::GetTempPath()) 'openblade-cargo-cache' }
    $mutexPrefix = if ($env:OS -eq 'Windows_NT') { 'Global\' } else { '' }
    [pscustomobject]@{
        TargetDirectory = Join-Path $cacheRoot $repositoryName
        MutexName = $mutexPrefix + 'OpenBlade.CargoCache.' + $repositoryName
    }
}

function Get-OpenBladeNativeWorkingInputs {
    param([Parameter(Mandatory)][string]$Repository)

    $root = [IO.Path]::GetFullPath($Repository).TrimEnd('\', '/')
    $paths = [string[]]@(Get-ChildItem -LiteralPath (Join-Path $root 'rust') -Recurse -File |
        Where-Object { $_.FullName -notmatch '[/\\]target[/\\]' } |
        ForEach-Object { $_.FullName.Substring($root.Length + 1).Replace('\', '/') })
    [Array]::Sort($paths, [StringComparer]::Ordinal)
    foreach ($path in $paths) {
        # Windows PowerShell may inherit pwsh's PSModulePath from MSBuild;
        # use framework hashing rather than depending on Utility autoload.
        $algorithm = [Security.Cryptography.SHA256]::Create()
        try {
            $stream = [IO.File]::OpenRead((Join-Path $root $path))
            try { $hash = ([BitConverter]::ToString($algorithm.ComputeHash($stream))).Replace('-', '').ToLowerInvariant() }
            finally { $stream.Dispose() }
        }
        finally { $algorithm.Dispose() }
        [ordered]@{ path = $path; sha256 = $hash }
    }
}

function Get-OpenBladeNativeSourceFingerprint {
    param([Parameter(Mandatory)][string]$Repository)

    # Cargo's shared path-dependency freshness check can accept older files from
    # another worktree. A content-derived compiler flag invalidates every crate,
    # including dependencies, without allocating a second target directory.
    $inputs = @(Get-OpenBladeNativeWorkingInputs -Repository $Repository)
    if ($inputs.Count -eq 0) { throw 'Cannot fingerprint empty native source inputs.' }
    $canonical = ($inputs | ForEach-Object { $_.path + [char]0 + $_.sha256 }) -join "`n"
    $algorithm = [Security.Cryptography.SHA256]::Create()
    try { return ([BitConverter]::ToString($algorithm.ComputeHash([Text.Encoding]::UTF8.GetBytes($canonical)))).Replace('-', '').ToLowerInvariant() }
    finally { $algorithm.Dispose() }
}

function Get-OpenBladeNativeInputs {
    param([Parameter(Mandatory)][string]$Repository)

    # Git blob identities describe canonical source bytes, independently of a
    # Windows checkout's CRLF conversion. DLL/notice artifact hashes use SHA-256.
    $entries = @(& git -C $Repository -c core.quotepath=false ls-tree -r HEAD -- rust build/NativePayload.ps1 Directory.Build.props LICENSE)
    if ($LASTEXITCODE -ne 0 -or $entries.Count -lt 10) { throw 'Cannot enumerate native source inputs.' }
    $inputs = @()
    foreach ($entry in $entries) {
        if ($entry -notmatch '\A[0-7]{6} blob (?<blob>[0-9a-f]{40})\t(?<path>[A-Za-z0-9_./-]+)\z') { throw 'Invalid native source entry.' }
        $path = $Matches.path
        $blob = $Matches.blob
        if ($path.Contains('..')) { throw 'Invalid native source path.' }
        $inputs += [ordered]@{
            path = $path
            gitBlobId = $blob
        }
    }
    $paths = @($inputs | ForEach-Object { $_.path })
    & git -C $Repository diff --quiet HEAD -- @paths
    if ($LASTEXITCODE -ne 0) { throw 'Commit native build inputs before release packaging.' }
    $untracked = @(& git -C $Repository ls-files --others --exclude-standard -- rust build/NativePayload.ps1)
    if ($LASTEXITCODE -ne 0 -or $untracked.Count -ne 0) { throw 'Untracked native inputs cannot enter release packaging.' }
    return $inputs
}

function Get-OpenBladeNativePeInfo {
    param([Parameter(Mandatory)][string]$Path)

    # Inspect bytes without loading native code. Offsets are checked before reads.
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 256 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0x5A4D) { throw 'Invalid native PE image.' }
    $pe = [BitConverter]::ToInt32($bytes, 60)
    if ($pe -lt 64 -or $pe -gt $bytes.Length - 256 -or [BitConverter]::ToUInt32($bytes, $pe) -ne 0x4550) {
        throw 'Invalid native PE header.'
    }
    $machine = [BitConverter]::ToUInt16($bytes, $pe + 4)
    $sectionCount = [BitConverter]::ToUInt16($bytes, $pe + 6)
    $optionalSize = [BitConverter]::ToUInt16($bytes, $pe + 20)
    $optional = $pe + 24
    if ($machine -ne 0x8664 -or [BitConverter]::ToUInt16($bytes, $optional) -ne 0x20B -or
        ([BitConverter]::ToUInt16($bytes, $pe + 22) -band 0x2000) -eq 0 -or
        $optionalSize -lt 224 -or $sectionCount -lt 1 -or $sectionCount -gt 96 -or
        $optional + $optionalSize + 40 * $sectionCount -gt $bytes.Length) {
        throw 'Native payload must be a Windows x64 PE32+ DLL.'
    }
    # PE32+ starts its data-directory array at 112. Both declared bounds must
    # cover entry 13 before inspecting delay imports (Microsoft PE format).
    $directoryCount = [BitConverter]::ToUInt32($bytes, $optional + 108)
    if ($directoryCount -lt 14 -or 112 + [uint64]$directoryCount * 8 -gt $optionalSize) {
        throw 'Native PE data directories exceed their declared header bounds.'
    }
    $sections = @()
    for ($index = 0; $index -lt $sectionCount; $index++) {
        $offset = $optional + $optionalSize + 40 * $index
        $sections += [pscustomobject]@{
            VirtualAddress = [uint64][BitConverter]::ToUInt32($bytes, $offset + 12)
            RawSize = [uint64][BitConverter]::ToUInt32($bytes, $offset + 16)
            RawOffset = [uint64][BitConverter]::ToUInt32($bytes, $offset + 20)
        }
    }
    function Resolve-NativeRva([uint64]$Rva, [int]$Length) {
        foreach ($section in $sections) {
            if ($Rva -ge $section.VirtualAddress -and $Rva - $section.VirtualAddress + $Length -le $section.RawSize) {
                $fileOffset = $section.RawOffset + $Rva - $section.VirtualAddress
                if ($fileOffset + $Length -le $bytes.Length) { return [int]$fileOffset }
            }
        }
        throw 'Invalid native PE RVA.'
    }
    $importRva = [BitConverter]::ToUInt32($bytes, $optional + 120)
    $importSize = [BitConverter]::ToUInt32($bytes, $optional + 124)
    if ($importSize -lt 20 -or $importSize -gt 65536) { throw 'Invalid native import table.' }
    $imports = @()
    $terminated = $false
    for ($index = 0; $index -lt [Math]::Floor($importSize / 20); $index++) {
        $offset = Resolve-NativeRva ($importRva + 20 * $index) 20
        $nameRva = [BitConverter]::ToUInt32($bytes, $offset + 12)
        if ($nameRva -eq 0) { $terminated = $true; break }
        $name = ''
        for ($character = 0; $character -lt 128; $character++) {
            $position = Resolve-NativeRva ($nameRva + $character) 1
            if ($bytes[$position] -eq 0) { break }
            $name += [char]$bytes[$position]
        }
        # This API-set contract is supplied by Windows (since 10.0.10240),
        # not a redistributable CRT: learn.microsoft.com/uwp/win32-and-com/win32-apis.
        if ($character -eq 128 -or $name -notmatch '\A(?i:kernel32|ntdll|api-ms-win-core-synch-l1-2-0)\.dll\z') {
            throw "Native DLL has an unreviewed runtime dependency: $name"
        }
        $imports += $name.ToLowerInvariant()
    }
    if (-not $terminated -or $imports.Count -eq 0) { throw 'Invalid native import termination.' }
    # Delay-load dependencies are not part of the reviewed standalone contract.
    if ([BitConverter]::ToUInt32($bytes, $optional + 216) -ne 0) { throw 'Native delay imports are not admitted.' }
    return [pscustomobject]@{ Machine = 'x64'; Imports = @($imports | Sort-Object -Unique) }
}

function Assert-OpenBladeNativePayload {
    param(
        [Parameter(Mandatory)][string]$Payload,
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][psobject]$BuildIdentity,
        [string]$ExpectedUnsignedSha256,
        [switch]$RequireSignature
    )

    $library = Join-Path $Payload $script:OpenBladeNativeFileName
    $manifest = Get-Content -LiteralPath (Join-Path $Payload $script:OpenBladeNativeManifestName) -Raw | ConvertFrom-Json
    $pe = Get-OpenBladeNativePeInfo -Path $library
    $version = [Diagnostics.FileVersionInfo]::GetVersionInfo($library)
    $head = & git -C $Repository rev-parse HEAD
    if ($LASTEXITCODE -ne 0) { throw 'Cannot verify native source revision.' }
    $inputs = @(Get-OpenBladeNativeInputs -Repository $Repository)
    $sourceFingerprint = Get-OpenBladeNativeSourceFingerprint -Repository $Repository
    $pin = [regex]::Match((Get-Content (Join-Path $Repository 'rust/rust-toolchain.toml') -Raw), '(?m)^channel = "([0-9.]+)"$').Groups[1].Value
    if ($manifest.schemaVersion -ne 1 -or $manifest.abiVersion -ne '0x00010000' -or
        $manifest.fileName -cne $script:OpenBladeNativeFileName -or $manifest.target -cne 'x86_64-pc-windows-msvc' -or
        $manifest.sourceRevision -cne $head -or $manifest.productVersion -cne $BuildIdentity.Version -or
        $manifest.fileVersion -cne $BuildIdentity.FileVersion -or $version.FileVersion -cne $BuildIdentity.FileVersion -or
        $manifest.sha256 -cne (Get-FileHash -LiteralPath $library -Algorithm SHA256).Hash.ToLowerInvariant() -or
        $manifest.unsignedSha256 -cnotmatch '\A[0-9a-f]{64}\z' -or
        ($ExpectedUnsignedSha256 -and $manifest.unsignedSha256 -cne $ExpectedUnsignedSha256) -or
        $manifest.staticCrt -ne $true -or $manifest.panic -cne 'unwind' -or
        $manifest.sourceFingerprint -cne $sourceFingerprint -or
        "--cfg=openblade_source_fingerprint_$sourceFingerprint" -cnotin @($manifest.flags) -or
        $manifest.resourceSha256 -cnotmatch '\A[0-9a-f]{64}\z' -or
        "--cfg=openblade_resource_fingerprint_$($manifest.resourceSha256)" -cnotin @($manifest.flags) -or
        $manifest.compiler[0] -notlike "rustc $pin *" -or
        ($manifest.imports -join ',') -cne ($pe.Imports -join ',') -or
        (ConvertTo-Json -InputObject @($manifest.inputs) -Compress) -cne (ConvertTo-Json -InputObject $inputs -Compress)) {
        throw 'Native payload hash, identity, dependencies or source provenance does not match.'
    }
    $notice = Join-Path $Payload 'OpenBlade.Native.NOTICE.txt'
    if ($manifest.noticeSha256 -cne (Get-FileHash -LiteralPath $notice -Algorithm SHA256).Hash.ToLowerInvariant()) {
        throw 'Native payload notice hash does not match.'
    }
    $signature = Get-AuthenticodeSignature -LiteralPath $library
    if ($signature.Status -eq 'NotSigned' -and $manifest.unsignedSha256 -cne $manifest.sha256) {
        throw 'Native unsigned build hash does not match the unsigned artifact.'
    }
    if ($RequireSignature) {
        if ($signature.Status -ne 'Valid') { throw 'Native payload requires valid Authenticode signing.' }
    } elseif ($signature.Status -notin @('Valid', 'NotSigned')) { throw 'Native payload signature is invalid.' }
}

function Update-OpenBladeNativePayloadHash {
    param([Parameter(Mandatory)][string]$Payload)

    $manifestPath = Join-Path $Payload $script:OpenBladeNativeManifestName
    $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    $manifest.sha256 = (Get-FileHash -LiteralPath (Join-Path $Payload $script:OpenBladeNativeFileName) -Algorithm SHA256).Hash.ToLowerInvariant()
    [IO.File]::WriteAllText($manifestPath, ($manifest | ConvertTo-Json -Depth 8), [Text.UTF8Encoding]::new($false))
}

# Shared by every release build of native code: the codec DLL below and the
# native role images (NativeRoles.ps1).
function Get-OpenBladeProcessEnvironment {
    $saved = @{}
    foreach ($entry in [Environment]::GetEnvironmentVariables('Process').GetEnumerator()) { $saved[$entry.Key] = $entry.Value }
    return $saved
}

function Restore-OpenBladeProcessEnvironment {
    param([Parameter(Mandatory)][hashtable]$Saved)

    foreach ($key in @([Environment]::GetEnvironmentVariables('Process').Keys)) {
        if (-not $Saved.ContainsKey($key)) { [Environment]::SetEnvironmentVariable($key, $null, 'Process') }
    }
    foreach ($key in $Saved.Keys) { [Environment]::SetEnvironmentVariable($key, $Saved[$key], 'Process') }
}

function Get-OpenBladeCargoHome {
    if ($env:CARGO_HOME) { return $env:CARGO_HOME }
    return Join-Path $env:USERPROFILE '.cargo'
}

function Assert-OpenBladeCargoConfigurationAbsent {
    param([Parameter(Mandatory)][string]$Directory)

    # Cargo config/wrappers can change source replacement and native tools.
    # Release provenance admits only the checked-in recipe and pinned tools.
    $configDirectory = [IO.DirectoryInfo]$Directory
    while ($null -ne $configDirectory) {
        foreach ($configName in @('.cargo/config', '.cargo/config.toml')) {
            if (Test-Path -LiteralPath (Join-Path $configDirectory.FullName $configName)) { throw 'External Cargo configuration is not admitted for release packaging.' }
        }
        $configDirectory = $configDirectory.Parent
    }
    $cargoHomePath = Get-OpenBladeCargoHome
    foreach ($configName in @('config', 'config.toml')) {
        if (Test-Path -LiteralPath (Join-Path $cargoHomePath $configName)) { throw 'External Cargo configuration is not admitted for release packaging.' }
    }
}

function Enter-OpenBladeNativeToolchain {
    param([Parameter(Mandatory)][string]$Repository)

    # Changes the process environment: the caller saves it first and restores it.
    $vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
    $installation = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
    if ($LASTEXITCODE -ne 0 -or -not $installation) { throw 'MSVC Build Tools with Windows SDK are required.' }
    $devcmd = Join-Path $installation 'Common7/Tools/VsDevCmd.bat'
    $environment = & $env:ComSpec /d /c "call `"$devcmd`" -no_logo -arch=x64 -host_arch=x64 >nul && set"
    if ($LASTEXITCODE -ne 0) { throw 'MSVC environment initialization failed.' }
    foreach ($line in $environment) {
        if ($line -match '^([^=]+)=(.*)$') { [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2], 'Process') }
    }
    $pin = [regex]::Match((Get-Content (Join-Path $Repository 'rust/rust-toolchain.toml') -Raw), '(?m)^channel = "([0-9.]+)"$').Groups[1].Value
    $compiler = & rustc "+$pin" -vV
    if ($LASTEXITCODE -ne 0 -or $compiler[0] -notlike "rustc $pin *") { throw 'Pinned Rust compiler is unavailable.' }
    $linker = (Get-Command link.exe -ErrorAction Stop).Source
    $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $linker
    $env:RUSTC = $null
    $env:RUSTC_WRAPPER = $null
    $env:RUSTC_WORKSPACE_WRAPPER = $null
    $env:CARGO_BUILD_RUSTC = $null
    $env:CARGO_BUILD_RUSTC_WRAPPER = $null
    $env:CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER = $null
    foreach ($key in @([Environment]::GetEnvironmentVariables('Process').Keys)) {
        if ($key -like 'CARGO_PROFILE_*') { [Environment]::SetEnvironmentVariable($key, $null, 'Process') }
    }
    $env:CARGO_PROFILE_RELEASE_PANIC = 'unwind'
    $linkerHash = (Get-FileHash -LiteralPath $linker -Algorithm SHA256).Hash.ToLowerInvariant()
    return [pscustomobject]@{
        Pin = $pin
        Compiler = @($compiler)
        LinkerVersion = [Diagnostics.FileVersionInfo]::GetVersionInfo($linker).FileVersion
        LinkerSha256 = $linkerHash
        MsvcVersion = $env:VCToolsVersion.TrimEnd('\')
        WindowsSdkVersion = $env:WindowsSDKVersion.TrimEnd('\')
    }
}

function Get-OpenBladeRustLibraryNotice {
    param([Parameter(Mandatory)][string]$Pin)

    $notice = ''
    $sysroot = & rustc "+$pin" --print sysroot
    if ($LASTEXITCODE -ne 0) { throw 'Cannot locate pinned Rust license notices.' }
    $rustNotices = Join-Path $sysroot 'share/doc/rust'
    $notice += "`n`n--- Rust standard library copyright ---`n" + [IO.File]::ReadAllText((Join-Path $rustNotices 'COPYRIGHT-library.html'))
    foreach ($license in @(Get-ChildItem -LiteralPath (Join-Path $rustNotices 'licenses') -Filter '*.txt' | Sort-Object Name)) {
        $notice += "`n`n--- Rust $($license.Name) ---`n" + [IO.File]::ReadAllText($license.FullName)
    }
    return $notice
}

function Build-OpenBladeNativePayload {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Output,
        [Parameter(Mandatory)][psobject]$BuildIdentity
    )

    if ($env:OS -ne 'Windows_NT') { throw 'Release native packaging requires Windows x64 MSVC tools.' }
    $head = & git -C $Repository rev-parse HEAD
    if ($LASTEXITCODE -ne 0 -or $head -notmatch '^[0-9a-f]{40}$') { throw 'Native packaging requires exact Git provenance.' }
    if ($BuildIdentity.SourceRevision -and $BuildIdentity.SourceRevision -cne $head) { throw 'Native source revision differs from build identity.' }
    $inputs = @(Get-OpenBladeNativeInputs -Repository $Repository)
    $outputPath = [IO.Path]::GetFullPath($Output)
    $artifactRoot = Join-Path $Repository 'artifacts'
    Assert-StrictPublishDescendant -PermittedRoot $artifactRoot -Candidate $outputPath -Context 'native build output'
    New-Item -ItemType Directory -Path $outputPath -Force | Out-Null

    # Restore the entire process environment, including VsDevCmd's changes.
    $savedEnvironment = Get-OpenBladeProcessEnvironment
    # Keep the shared Cargo output bound to this build through copy and admission.
    $cargoCache = Get-OpenBladeSharedCargoCache -Repository $Repository
    $cacheMutex = [Threading.Mutex]::new($false, $cargoCache.MutexName)
    $cacheMutexHeld = $false
    Push-Location (Join-Path $Repository 'rust')
    try {
        try { $cacheMutexHeld = $cacheMutex.WaitOne([TimeSpan]::FromMinutes(10)) }
        catch [Threading.AbandonedMutexException] { $cacheMutexHeld = $true }
        if (-not $cacheMutexHeld) { throw 'Shared native build cache is busy.' }
        Assert-OpenBladeCargoConfigurationAbsent -Directory (Get-Location).Path
        $toolchain = Enter-OpenBladeNativeToolchain -Repository $Repository
        $resourceCompiler = (Get-Command rc.exe -ErrorAction Stop).Source
        $nativeBuild = Join-Path $outputPath 'build'
        New-Item -ItemType Directory -Path $nativeBuild -Force | Out-Null
        $resource = Join-Path $nativeBuild 'version.rc'
        $resourceObject = Join-Path $nativeBuild 'version.res'
        $numericVersion = $BuildIdentity.FileVersion.Replace('.', ',')
        $resourceText = @"
1 VERSIONINFO
FILEVERSION $numericVersion
PRODUCTVERSION $numericVersion
FILEFLAGSMASK 0x3fL
FILEFLAGS 0
FILEOS 0x40004L
FILETYPE 0x2L
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904b0"
  BEGIN
   VALUE "FileDescription", "OpenBlade native core\0"
   VALUE "FileVersion", "$($BuildIdentity.FileVersion)\0"
   VALUE "ProductVersion", "$($BuildIdentity.InformationalVersion)\0"
   VALUE "OriginalFilename", "openblade_ffi.dll\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"@
        [IO.File]::WriteAllText($resource, $resourceText, [Text.Encoding]::ASCII)
        & $resourceCompiler /nologo "/fo$resourceObject" $resource
        if ($LASTEXITCODE -ne 0) { throw 'Native version resource compilation failed.' }
        # Cargo does not track the bytes behind a trailing linker-argument path.
        # Bind this generated resource to the root crate without rebuilding its
        # dependencies when only release identity changes.
        $resourceHash = (Get-FileHash -LiteralPath $resourceObject -Algorithm SHA256).Hash.ToLowerInvariant()
        $resourceFingerprintFlag = "--cfg=openblade_resource_fingerprint_$resourceHash"
        $env:CARGO_TARGET_DIR = $cargoCache.TargetDirectory
        $sourceFingerprint = Get-OpenBladeNativeSourceFingerprint -Repository $Repository
        $fingerprintFlag = "--cfg=openblade_source_fingerprint_$sourceFingerprint"
        $flags = @('-C', 'target-feature=+crt-static', '-C', 'link-arg=/Brepro', "--remap-path-prefix=$Repository=/openblade", $fingerprintFlag)
        $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
        $env:RUSTFLAGS = $null
        $env:CARGO_INCREMENTAL = '0'
        & cargo "+$($toolchain.Pin)" rustc --frozen --release -p openblade-ffi --lib --target x86_64-pc-windows-msvc -- $resourceFingerprintFlag -C "link-arg=$resourceObject"
        if ($LASTEXITCODE -ne 0) { throw 'Native release build failed.' }
        $library = Join-Path $outputPath $script:OpenBladeNativeFileName
        Copy-Item -LiteralPath (Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc/release/openblade_ffi.dll') -Destination $library
        $pe = Get-OpenBladeNativePeInfo -Path $library
        $notice = @"
OpenBlade native codec - GPL-3.0-or-later
Source: https://github.com/OpenBladeProject/openblade-core/tree/$head/rust
The complete corresponding source and build instructions are in that revision.
Production crates use only local OpenBlade dependencies and the Rust standard library.
Rust standard library: MIT OR Apache-2.0; notices follow (from the pinned toolchain).
"@
        $notice += Get-OpenBladeRustLibraryNotice -Pin $toolchain.Pin
        $notice += "`n`n--- OpenBlade GPL-3.0-or-later ---`n" + [IO.File]::ReadAllText((Join-Path $Repository 'LICENSE'))
        [IO.File]::WriteAllText((Join-Path $outputPath 'OpenBlade.Native.NOTICE.txt'), $notice, [Text.UTF8Encoding]::new($false))
        $after = @(Get-OpenBladeNativeInputs -Repository $Repository)
        if ((ConvertTo-Json -InputObject $after -Compress) -cne (ConvertTo-Json -InputObject $inputs -Compress) -or
            (Get-OpenBladeNativeSourceFingerprint -Repository $Repository) -cne $sourceFingerprint) { throw 'Native inputs changed during build.' }
        $unsignedHash = (Get-FileHash -LiteralPath $library -Algorithm SHA256).Hash.ToLowerInvariant()
        $manifest = [ordered]@{
            schemaVersion = 1; abiVersion = '0x00010000'; fileName = $script:OpenBladeNativeFileName
            target = 'x86_64-pc-windows-msvc'; productVersion = $BuildIdentity.Version; fileVersion = $BuildIdentity.FileVersion
            sourceRevision = $head; compiler = $toolchain.Compiler; linkerVersion = $toolchain.LinkerVersion
            linkerSha256 = $toolchain.LinkerSha256; resourceCompilerSha256 = (Get-FileHash $resourceCompiler -Algorithm SHA256).Hash.ToLowerInvariant()
            msvcVersion = $toolchain.MsvcVersion; windowsSdkVersion = $toolchain.WindowsSdkVersion
            staticCrt = $true; panic = 'unwind'
            # Record reproducible arguments without a developer's absolute paths.
            flags = @('-C target-feature=+crt-static', '-C link-arg=/Brepro', '--remap-path-prefix=<repository>=/openblade', '-C link-arg=<generated-version-resource>', $fingerprintFlag, $resourceFingerprintFlag)
            sourceFingerprint = $sourceFingerprint
            resourceSha256 = $resourceHash
            inputs = $inputs; imports = $pe.Imports
            unsignedSha256 = $unsignedHash
            sha256 = $unsignedHash
            noticeSha256 = (Get-FileHash (Join-Path $outputPath 'OpenBlade.Native.NOTICE.txt') -Algorithm SHA256).Hash.ToLowerInvariant()
        }
        [IO.File]::WriteAllText((Join-Path $outputPath $script:OpenBladeNativeManifestName), ($manifest | ConvertTo-Json -Depth 8), [Text.UTF8Encoding]::new($false))
        Assert-OpenBladeNativePayload -Payload $outputPath -Repository $Repository -BuildIdentity $BuildIdentity
    }
    finally {
        if ($cacheMutexHeld) { $cacheMutex.ReleaseMutex() }
        $cacheMutex.Dispose()
        Pop-Location
        Restore-OpenBladeProcessEnvironment -Saved $savedEnvironment
    }
}
