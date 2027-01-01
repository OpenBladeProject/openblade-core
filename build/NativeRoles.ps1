Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

# Builds the release images of the native roles listed in NativeRoleFeatures.json,
# with their provenance, notices and corresponding source. The last function runs
# the steps in order; docs/windows-native-role-build.md explains them.
. (Join-Path $PSScriptRoot 'BuildIdentity.ps1')
. (Join-Path $PSScriptRoot 'NativePayload.ps1')

$script:OpenBladeNativeRolePackage = 'tools/openblade-windows-host'
$script:OpenBladeNativeRoleTarget = 'x86_64-pc-windows-msvc'

function Get-OpenBladeLowerSha256 {
    param([Parameter(Mandatory)][string]$Path)

    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Read-OpenBladeNativeRoleList {
    param([Parameter(Mandatory)][string]$Path)

    $list = Get-Content -LiteralPath $Path -Raw | ConvertFrom-Json
    $roles = @($list.roles)
    if ($list.schemaVersion -ne 1 -or $roles.Count -eq 0) { throw 'The native role list is empty or has an unknown schema.' }
    foreach ($entry in $roles) {
        if ($entry.role -cnotmatch '\A[a-z]+\z' -or $entry.binary -cnotmatch '\Aopenblade-[a-z-]+\z') {
            throw 'A native role needs a plain role and binary name.'
        }
        $features = [string[]]@($entry.features)
        $sorted = [string[]]@($features | Select-Object -Unique)
        [Array]::Sort($sorted, [StringComparer]::Ordinal)
        if ($features.Count -eq 0 -or ($features -join ',') -cne ($sorted -join ',') -or
            @($features | Where-Object { $_ -cnotmatch '\A[a-z0-9-]+\z' }).Count -ne 0) {
            throw "The $($entry.role) features must be named once each, in ordinal order."
        }
        # The package readers accept fixture features by name, so they stop here.
        $testOnly = @($features | Where-Object { $_ -cmatch 'fixture|scratch|test-support' })
        if ($testOnly.Count -ne 0) { throw "The $($entry.role) image cannot be built with test support: $($testOnly -join ', ')" }
        if (@($entry.capabilities).Count -eq 0) { throw "The $($entry.role) capabilities are missing." }
    }
    foreach ($property in @('role', 'binary')) {
        if (@($roles | ForEach-Object { $_.$property } | Select-Object -Unique).Count -ne $roles.Count) {
            throw "Two native roles share one $property."
        }
    }
    return $roles
}

function Get-OpenBladeCleanRevision {
    param([Parameter(Mandatory)][string]$Repository)

    # The native crates include evidence, managed sources and test data from the
    # whole repository, so there must be no change and no untracked file. Git
    # does not see every difference; Assert-OpenBladeSourceArchive finds the rest.
    $revision = & git -C $Repository rev-parse --verify HEAD
    if ($LASTEXITCODE -ne 0 -or $revision -cnotmatch '\A[0-9a-f]{40}\z') { throw 'Native roles need an exact Git revision.' }
    $changes = @(& git -C $Repository status --porcelain --untracked-files=all)
    if ($LASTEXITCODE -ne 0) { throw 'The source state could not be read.' }
    if ($changes.Count -ne 0) { throw 'Commit or remove every change before building native roles.' }
    return $revision
}

function Assert-OpenBladePublicCheckout {
    param([Parameter(Mandatory)][string]$Repository)

    # The host package uses crates outside its Cargo workspace, and Cargo makes
    # their absolute path part of each crate's identity. Equal images therefore
    # need the same checkout path, which the provenance has to name.
    if (($Repository + '\').StartsWith($env:USERPROFILE.TrimEnd('\') + '\', [StringComparison]::OrdinalIgnoreCase)) {
        throw 'Build native roles from a checkout outside your user folder: the provenance names its path.'
    }
}

function Assert-OpenBladeSourceArchive {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Archive
    )

    # Git calls a file clean when an index flag hides its change or when only its
    # line endings differ. The compiler reads the file, so compare its bytes.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $zip = [IO.Compression.ZipFile]::OpenRead($Archive)
    $sha256 = [Security.Cryptography.SHA256]::Create()
    try {
        foreach ($entry in $zip.Entries) {
            if (-not $entry.Name) { continue }
            $archived = $entry.Open()
            try { $expected = [Convert]::ToBase64String($sha256.ComputeHash($archived)) }
            finally { $archived.Dispose() }
            $path = Join-Path $Repository $entry.FullName
            if (-not [IO.File]::Exists($path) -or
                [Convert]::ToBase64String($sha256.ComputeHash([IO.File]::ReadAllBytes($path))) -cne $expected) {
                throw "$($entry.FullName) differs from the source archive although Git reports it clean; check it out again."
            }
        }
    }
    finally {
        $sha256.Dispose()
        $zip.Dispose()
    }
}

function New-OpenBladeNativeBuildNonce {
    # Random for each package. A nonce derived from the source would give a
    # changed rebuild an artifact ID that the epoch store has already bound.
    $bytes = [byte[]]::new(32)
    $generator = [Security.Cryptography.RandomNumberGenerator]::Create()
    try { $generator.GetBytes($bytes) }
    finally { $generator.Dispose() }
    return [BitConverter]::ToString($bytes).Replace('-', '').ToLowerInvariant()
}

function Get-OpenBladeLockedCrates {
    param([Parameter(Mandatory)][string]$LockPath)

    $text = [IO.File]::ReadAllText($LockPath).Replace("`r`n", "`n")
    foreach ($entry in @($text -split '(?m)^\[\[package\]\]\n' | Select-Object -Skip 1)) {
        # A crate without a source is local; the repository archive carries it.
        if ($entry -cnotmatch '(?m)^source = ') { continue }
        $match = [regex]::Match($entry, '\Aname = "(?<name>[A-Za-z0-9_-]+)"\nversion = "(?<version>[A-Za-z0-9.+-]+)"\n' +
            'source = "registry\+https://github\.com/rust-lang/crates\.io-index"\nchecksum = "(?<checksum>[0-9a-f]{64})"\n')
        if (-not $match.Success) { throw 'Every locked dependency must be a crates.io release with a checksum.' }
        [pscustomobject]@{
            Name = $match.Groups['name'].Value
            Version = $match.Groups['version'].Value
            Checksum = $match.Groups['checksum'].Value
        }
    }
}

function Copy-OpenBladeLockedCrates {
    param(
        [Parameter(Mandatory)][object[]]$Crates,
        [Parameter(Mandatory)][string]$CargoHome
    )

    # Cargo checks a downloaded crate only when it downloads it, not when it
    # reads it from the cache again. Hashing the copies, which are all that
    # Cargo then sees, leaves no time to change a file after its check.
    $registry = Join-Path (Get-OpenBladeCargoHome) 'registry'
    $copiedRegistry = Join-Path $CargoHome 'registry'
    $caches = @(Get-ChildItem -LiteralPath (Join-Path $registry 'cache') -Directory -ErrorAction SilentlyContinue)
    foreach ($cache in $caches) { [void][IO.Directory]::CreateDirectory((Join-Path $copiedRegistry "cache/$($cache.Name)")) }
    foreach ($crate in $Crates) {
        $file = "$($crate.Name)-$($crate.Version).crate"
        $found = $false
        foreach ($cache in $caches) {
            $cached = Join-Path $cache.FullName $file
            if (-not (Test-Path -LiteralPath $cached -PathType Leaf)) { continue }
            $copy = Join-Path $copiedRegistry "cache/$($cache.Name)/$file"
            Copy-Item -LiteralPath $cached -Destination $copy
            if ((Get-OpenBladeLowerSha256 -Path $copy) -cne $crate.Checksum) { throw "$cached is not the crate that Cargo.lock names." }
            $found = $true
        }
        if (-not $found) { throw "$file is not available offline; run cargo fetch --locked first." }
    }
    # Offline, Cargo also needs the index entries. It checks them against Cargo.lock.
    [void][IO.Directory]::CreateDirectory((Join-Path $copiedRegistry 'index'))
    Copy-Item -Path (Join-Path $registry 'index/index.crates.io-*') -Destination (Join-Path $copiedRegistry 'index') -Recurse
}

function Export-OpenBladeLockedCrates {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Pin,
        [Parameter(Mandatory)][object[]]$Crates,
        [Parameter(Mandatory)][string]$CargoHome,
        [Parameter(Mandatory)][string]$Destination,
        [Parameter(Mandatory)][string]$Configuration
    )

    # The images are compiled from this directory and it is what the crate
    # archive holds. Cargo unpacks it from the verified copies alone.
    Copy-OpenBladeLockedCrates -Crates $Crates -CargoHome $CargoHome
    $savedEnvironment = Get-OpenBladeProcessEnvironment
    try {
        $env:CARGO_HOME = $CargoHome
        & cargo "+$Pin" vendor --frozen --quiet --versioned-dirs `
            --manifest-path (Join-Path $Repository "$script:OpenBladeNativeRolePackage/Cargo.toml") $Destination | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'The locked crates could not be unpacked; run cargo fetch --locked first.' }
    }
    finally { Restore-OpenBladeProcessEnvironment -Saved $savedEnvironment }
    [IO.File]::WriteAllText($Configuration, @"
[source.crates-io]
replace-with = "openblade-locked"

[source.openblade-locked]
directory = '$Destination'
"@, [Text.UTF8Encoding]::new($false))
}

function Get-OpenBladeNativeRoleCrates {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Pin,
        [Parameter(Mandatory)][string]$CrateConfiguration,
        [Parameter(Mandatory)][psobject]$Role
    )

    # The crates a role is built from, procedural macros and build scripts
    # included; development dependencies and other platforms are not.
    $lines = @(& cargo "+$Pin" tree --frozen --quiet --config $CrateConfiguration `
        --manifest-path (Join-Path $Repository "$script:OpenBladeNativeRolePackage/Cargo.toml") `
        --target $script:OpenBladeNativeRoleTarget --no-default-features --features ($Role.features -join ',') `
        --edges no-dev --prefix none --no-dedupe --format '{p}')
    if ($LASTEXITCODE -ne 0 -or $lines.Count -eq 0) { throw "The $($Role.role) dependencies could not be listed." }
    return @($lines | ForEach-Object {
            if ($_ -cnotmatch '\A(?<name>\S+) v(?<version>\S+)') { throw 'Unexpected dependency listing.' }
            "$($Matches.name) $($Matches.version)"
        } | Sort-Object -Unique)
}

function New-OpenBladeNativeRoleNotice {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Revision,
        [Parameter(Mandatory)][object[]]$Crates,
        [Parameter(Mandatory)][string]$CrateDirectory,
        [Parameter(Mandatory)][string]$RustLibraryNotice
    )

    $notice = [Text.StringBuilder]::new()
    [void]$notice.Append(@"
OpenBlade native Service and Session Agent - GPL-3.0-or-later
Source: https://github.com/OpenBladeProject/openblade-core/tree/$Revision
OpenBlade.NativeRoles.source.zip and OpenBlade.NativeRoles.crates.zip hold the
complete corresponding source; docs/windows-native-role-build.md in the first
explains how to build it.

Third-party crates used to build the images:

"@.Replace("`r`n", "`n"))
    # Most crates carry the same texts, so each text appears once with its users.
    $texts = [Collections.Specialized.OrderedDictionary]::new([StringComparer]::Ordinal)
    foreach ($crate in $Crates) {
        $label = "$($crate.Name) $($crate.Version)"
        $directory = Join-Path $CrateDirectory "$($crate.Name)-$($crate.Version)"
        $license = [regex]::Match([IO.File]::ReadAllText((Join-Path $directory 'Cargo.toml')), '(?m)^license = "([^"]+)"').Groups[1].Value
        $files = @(Get-ChildItem -LiteralPath $directory -File |
            Where-Object { $_.Name -match '\A(licen[cs]e|unlicense|copying|copyright|notice)' } | Sort-Object Name)
        if (-not $license -or $files.Count -eq 0) { throw "The $label crate has no licence text to reproduce." }
        [void]$notice.Append("$label - $license - https://crates.io/crates/$($crate.Name)/$($crate.Version)`n")
        foreach ($file in $files) {
            $text = [IO.File]::ReadAllText($file.FullName).Replace("`r`n", "`n").Trim()
            if (-not $texts.Contains($text)) { $texts.Add($text, [Collections.Generic.List[string]]::new()) }
            $texts[$text].Add("$label $($file.Name)")
        }
    }
    foreach ($text in $texts.Keys) {
        [void]$notice.Append("`n`n--- $($texts[$text] -join ', ') ---`n$text")
    }
    [void]$notice.Append($RustLibraryNotice)
    [void]$notice.Append("`n`n--- OpenBlade GPL-3.0-or-later ---`n" + [IO.File]::ReadAllText((Join-Path $Repository 'LICENSE')))
    return $notice.ToString()
}

function New-OpenBladeCrateArchive {
    param(
        [Parameter(Mandatory)][string]$Directory,
        [Parameter(Mandatory)][string]$Destination
    )

    Add-Type -AssemblyName System.IO.Compression
    $root = [IO.Path]::GetFullPath($Directory).TrimEnd('\') + '\'
    $files = [string[]]@([IO.Directory]::EnumerateFiles($root, '*', [IO.SearchOption]::AllDirectories))
    if ($files.Count -eq 0) { throw 'No locked crates to archive.' }
    [Array]::Sort($files, [StringComparer]::Ordinal)
    $stream = [IO.File]::Open($Destination, [IO.FileMode]::CreateNew)
    try {
        $archive = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Create)
        try {
            foreach ($file in $files) {
                $entry = $archive.CreateEntry('vendor/' + $file.Substring($root.Length).Replace('\', '/'))
                # A fixed time keeps the archive equal for equal crates.
                $entry.LastWriteTime = [DateTimeOffset]::new(1980, 1, 1, 0, 0, 0, [TimeSpan]::Zero)
                $target = $entry.Open()
                try {
                    $bytes = [IO.File]::ReadAllBytes($file)
                    $target.Write($bytes, 0, $bytes.Length)
                }
                finally { $target.Dispose() }
            }
        }
        finally { $archive.Dispose() }
    }
    finally { $stream.Dispose() }
}

function Get-OpenBladeNativeRoleVersion {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][ValidateSet('Stable', 'Nightly', 'LocalDev')][string]$BuildChannel,
        [Parameter(Mandatory)][int]$BuildRevision,
        [Parameter(Mandatory)][string]$Revision
    )

    # The version that the images state in the Service status, logs, crash
    # reports and exports. Only a Nightly adds its channel. A Stable package's
    # managed programs show the same text, because the SDK appends the revision
    # there. A local development package does not state its own 65535 version.
    [xml]$properties = Get-Content -LiteralPath (Join-Path $Repository 'Directory.Build.props') -Raw
    $base = $properties.SelectSingleNode('//OpenBladeVersion').InnerText
    if ($BuildChannel -eq 'Nightly') {
        return (Resolve-OpenBladeBuildIdentity -BaseVersion $base -Channel Nightly -BuildRevision $BuildRevision -SourceRevision $Revision).InformationalVersion
    }
    if ($BuildRevision -ne 0) { throw 'Only a Nightly build has a build revision.' }
    return "$base+$($Revision.Substring(0, 8))"
}

function Get-OpenBladeNativeRoleFlags {
    param([Parameter(Mandatory)][string]$Repository)

    # The compiler flags as the provenance records them. The build fills in the
    # crate and target directories, which do not affect the images. The last
    # matching prefix wins, so the repository, which may enclose them, is first.
    # With several codegen units, the unit that keeps the one copy of a shared
    # item depends on timing, and two builds differ now and then.
    return @('-Ctarget-feature=+crt-static', '-Clink-arg=/Brepro', '-Ccodegen-units=1', "--remap-path-prefix=$Repository=/openblade",
        '--remap-path-prefix=<crates>=/crates', '--remap-path-prefix=<target>=/build')
}

function Build-OpenBladeNativeRoleImages {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][object[]]$Roles,
        [Parameter(Mandatory)][string]$Revision,
        [Parameter(Mandatory)][string]$Nonce,
        [Parameter(Mandatory)][string]$ProductVersion,
        [Parameter(Mandatory)][string[]]$Flags,
        [Parameter(Mandatory)][string]$CrateDirectory,
        [Parameter(Mandatory)][string]$CrateConfiguration,
        [Parameter(Mandatory)][string]$TargetDirectory,
        [Parameter(Mandatory)][string]$Destination
    )

    # Each role compiles in its own new directory, so nothing from another
    # role, feature set or revision can be reused.
    if (Test-Path -LiteralPath $TargetDirectory) { throw 'A native role build needs a new target directory.' }
    [void][IO.Directory]::CreateDirectory($Destination)
    $savedEnvironment = Get-OpenBladeProcessEnvironment
    # No Cargo configuration applies here; the package's own directory has one.
    Push-Location (Join-Path $Repository 'rust')
    try {
        $toolchain = Enter-OpenBladeNativeToolchain -Repository $Repository
        # The recipe alone chooses compiler and linker options.
        $kept = @('CARGO_HOME', 'CARGO_BUILD_JOBS', 'CARGO_PROFILE_RELEASE_PANIC',
            'CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER', 'RUSTUP_HOME')
        foreach ($key in @([Environment]::GetEnvironmentVariables('Process').Keys)) {
            if ($key -match '\A(_*CARGO|_*RUST|OPENBLADE_NATIVE_|_?LINK_?\z)' -and $key -notin $kept) {
                [Environment]::SetEnvironmentVariable($key, $null, 'Process')
            }
        }
        $env:CARGO_INCREMENTAL = '0'
        $env:CARGO_ENCODED_RUSTFLAGS = ($Flags -join [char]31).Replace('<crates>', $CrateDirectory).Replace('<target>', $TargetDirectory)
        $env:OPENBLADE_NATIVE_BUILD_NONCE = $Nonce
        $env:OPENBLADE_NATIVE_SOURCE = $Revision
        # build.rs refuses a version that is not one of this revision.
        $env:OPENBLADE_NATIVE_VERSION = $ProductVersion
        foreach ($role in $Roles) {
            $env:CARGO_TARGET_DIR = Join-Path $TargetDirectory $role.role
            $watch = [Diagnostics.Stopwatch]::StartNew()
            & cargo "+$($toolchain.Pin)" build --frozen --release --config $CrateConfiguration `
                --manifest-path (Join-Path $Repository "$script:OpenBladeNativeRolePackage/Cargo.toml") `
                --target $script:OpenBladeNativeRoleTarget --no-default-features --features ($role.features -join ',') `
                --bin $role.binary | Out-Host
            if ($LASTEXITCODE -ne 0) { throw "The $($role.role) release build failed." }
            Write-Host ("Built the {0} image in {1:n0} s." -f $role.role, $watch.Elapsed.TotalSeconds)
            Copy-Item -LiteralPath (Join-Path $env:CARGO_TARGET_DIR "$script:OpenBladeNativeRoleTarget/release/$($role.binary).exe") -Destination $Destination
        }
        return $toolchain
    }
    finally {
        Pop-Location
        Restore-OpenBladeProcessEnvironment -Saved $savedEnvironment
    }
}

function Invoke-OpenBladeNativeRoleReader {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Images,
        [Parameter(Mandatory)][string]$Revision,
        [Parameter(Mandatory)][string]$PackageSource
    )

    # The package reader itself decides which images it admits. Its test host
    # reads them as data and writes one canonical record beside each.
    $project = Join-Path $Repository 'tests/OpenBlade.Deployment.Tests/OpenBlade.Deployment.Tests.csproj'
    # An empty source keeps NuGet offline: it uses the packages it already has.
    [void][IO.Directory]::CreateDirectory($PackageSource)
    & dotnet restore $project --source $PackageSource -p:NuGetAudit=false | Out-Host
    if ($LASTEXITCODE -ne 0) { throw 'The reader test packages are not available offline; run dotnet restore on Deployment.Tests first.' }
    $savedEnvironment = Get-OpenBladeProcessEnvironment
    try {
        $env:OPENBLADE_NATIVE_ROLE_IMAGES = $Images
        $env:OPENBLADE_NATIVE_SOURCE = $Revision
        & dotnet test $project --no-restore --configuration Release -m:4 --filter 'FullyQualifiedName~NativeRoleBuildTests' | Out-Host
        if ($LASTEXITCODE -ne 0) { throw 'The package reader refused a native role image.' }
    }
    finally { Restore-OpenBladeProcessEnvironment -Saved $savedEnvironment }
}

function Get-OpenBladeNativeImageVersion {
    # One character for each byte of the image.
    param([Parameter(Mandatory)][string]$Image)

    # build.rs keeps the version in the section .obver. The entry of a section holds its
    # name, its size at 8 and its place in the file at 20.
    $entry = $Image.IndexOf(".obver`0`0", 0, [Math]::Min($Image.Length, 4096), [StringComparison]::Ordinal)
    if ($entry -lt 0 -or $entry + 24 -gt $Image.Length) { return '' }
    $number = { param([int]$Offset) [BitConverter]::ToUInt32([Text.Encoding]::GetEncoding(28591).GetBytes($Image.Substring($entry + $Offset, 4)), 0) }
    $size = & $number 8
    $start = & $number 20
    if ($size -gt 64 -or $start + $size -gt $Image.Length) { return '' }
    return $Image.Substring($start, $size)
}

function Assert-OpenBladeNativeRoleImage {
    param(
        [Parameter(Mandatory)][psobject]$Role,
        [Parameter(Mandatory)][string]$Images,
        [Parameter(Mandatory)][string]$Revision,
        [Parameter(Mandatory)][string]$Nonce,
        [Parameter(Mandatory)][string]$ProductVersion,
        [Parameter(Mandatory)][string]$Compiler,
        [Parameter(Mandatory)][string[]]$PrivatePath
    )

    $image = Join-Path $Images "$($Role.binary).exe"
    $recordPath = Join-Path $Images "$($Role.binary).record"
    if (-not (Test-Path -LiteralPath $recordPath -PathType Leaf)) { throw "The package reader wrote no $($Role.role) record." }
    $record = @([IO.File]::ReadAllText($recordPath) -split "`n")
    $size = (Get-Item -LiteralPath $image).Length
    $sha256 = Get-OpenBladeLowerSha256 -Path $image
    $imports = if ($record.Count -gt 10) { $record[10] } else { '' }
    $expected = @('OpenBlade.NativeArtifactRecord.v2', "$Nonce-$($Role.role)", $Role.role, $script:OpenBladeNativeRoleTarget,
        $Revision, ($Role.features -join ','), $Compiler, 'release', "$size", $sha256, $imports, ($Role.capabilities -join ','), '')
    for ($index = 0; $index -lt $expected.Count; $index++) {
        $actual = if ($index -lt $record.Count) { $record[$index] } else { '' }
        if ($actual -cne $expected[$index]) {
            throw "The $($Role.role) image differs from the reviewed recipe: expected '$($expected[$index])', got '$actual'."
        }
    }
    # Latin-1 turns each byte into one character, so text search finds bytes.
    $latin1 = [Text.Encoding]::GetEncoding(28591)
    $bytes = $latin1.GetString([IO.File]::ReadAllBytes($image))
    # The optimized image is the one that can lose the text, so it is checked here.
    $version = Get-OpenBladeNativeImageVersion -Image $bytes
    if ($version -cne $ProductVersion) { throw "The $($Role.role) image keeps the version '$version', not '$ProductVersion'." }
    foreach ($path in $PrivatePath) {
        foreach ($form in @($path.Replace('/', '\'), $path.Replace('\', '/'))) {
            foreach ($encoding in @([Text.Encoding]::UTF8, [Text.Encoding]::Unicode)) {
                if ($bytes.IndexOf($latin1.GetString($encoding.GetBytes($form)), [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                    throw "The $($Role.role) image contains a path of the build machine."
                }
            }
        }
    }
    return [ordered]@{
        role = $Role.role; binary = $Role.binary; features = @($Role.features); capabilities = @($Role.capabilities)
        imports = @($imports -split ','); size = $size; unsignedSha256 = $sha256
    }
}

function Assert-OpenBladeNativeRolesReproduce {
    param(
        [Parameter(Mandatory)][string]$ProvenancePath,
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$CrateDirectory,
        [Parameter(Mandatory)][string]$CrateConfiguration,
        [Parameter(Mandatory)][string]$TargetDirectory,
        [Parameter(Mandatory)][string]$Destination
    )

    # The revision, nonce, version, features and flags come from the record that ships, so
    # a wrong one there gives other images. Target and profile are fixed.
    $provenance = Get-Content -LiteralPath $ProvenancePath -Raw | ConvertFrom-Json
    if ((Get-OpenBladeCleanRevision -Repository $Repository) -cne $provenance.sourceRevision) { throw 'The recorded revision is not checked out.' }
    if ($Repository -cne $provenance.sourceDirectory) { throw 'The recorded checkout path differs.' }
    [void](Build-OpenBladeNativeRoleImages -Repository $Repository -Roles @($provenance.roles) `
        -Revision $provenance.sourceRevision -Nonce $provenance.buildNonce -ProductVersion $provenance.productVersion -Flags @($provenance.flags) `
        -CrateDirectory $CrateDirectory -CrateConfiguration $CrateConfiguration -TargetDirectory $TargetDirectory -Destination $Destination)
    foreach ($role in @($provenance.roles)) {
        $rebuilt = Get-OpenBladeLowerSha256 -Path (Join-Path $Destination "$($role.binary).exe")
        if ($rebuilt -cne $role.unsignedSha256) {
            throw "Two builds of the $($role.role) image differ: $($role.unsignedSha256) and $rebuilt."
        }
    }
}

function New-OpenBladeNativeRolePackage {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Output,
        [Parameter(Mandatory)][ValidateSet('Stable', 'Nightly', 'LocalDev')][string]$BuildChannel,
        [int]$BuildRevision = 0
    )

    if (-not [IO.Path]::IsPathRooted($Output)) { throw 'The output directory must be an absolute path.' }
    $outputPath = [IO.Path]::GetFullPath($Output).TrimEnd('\')
    if (Test-Path -LiteralPath $outputPath) { throw 'The output directory already exists.' }
    Assert-OpenBladePublicCheckout -Repository $Repository

    $roles = Read-OpenBladeNativeRoleList -Path (Join-Path $Repository 'build/NativeRoleFeatures.json')
    $revision = Get-OpenBladeCleanRevision -Repository $Repository
    $productVersion = Get-OpenBladeNativeRoleVersion -Repository $Repository -BuildChannel $BuildChannel -BuildRevision $BuildRevision -Revision $revision
    $pin = [regex]::Match((Get-Content -LiteralPath (Join-Path $Repository 'rust/rust-toolchain.toml') -Raw), '(?m)^channel = "([0-9.]+)"\r?$').Groups[1].Value
    if (-not $pin) { throw 'Missing exact Rust toolchain pin.' }
    Assert-OpenBladeCargoConfigurationAbsent -Directory (Join-Path $Repository 'rust')

    # A failed run leaves this directory for inspection and no output directory.
    $work = "$outputPath.work-" + [guid]::NewGuid().ToString('N').Substring(0, 8)
    $staged = Join-Path $work 'output'
    $images = Join-Path $work 'images'
    [void][IO.Directory]::CreateDirectory($staged)
    $crateDirectory = Join-Path $work 'vendor'
    $crateConfiguration = Join-Path $work 'crates.toml'
    # Cargo reads configuration from the current directory, so work where it was checked.
    Push-Location (Join-Path $Repository 'rust')
    try {
        $sourceArchive = Join-Path $staged 'OpenBlade.NativeRoles.source.zip'
        & git -C $Repository archive --format=zip "--output=$sourceArchive" $revision
        if ($LASTEXITCODE -ne 0) { throw 'The source archive could not be written.' }
        Assert-OpenBladeSourceArchive -Repository $Repository -Archive $sourceArchive

        $locked = @(Get-OpenBladeLockedCrates -LockPath (Join-Path $Repository "$script:OpenBladeNativeRolePackage/Cargo.lock"))
        Export-OpenBladeLockedCrates -Repository $Repository -Pin $pin -Crates $locked -CargoHome (Join-Path $work 'cargo-home') `
            -Destination $crateDirectory -Configuration $crateConfiguration
        $builtFrom = @{}
        foreach ($role in $roles) {
            $builtFrom[$role.role] = @(Get-OpenBladeNativeRoleCrates -Repository $Repository -Pin $pin -CrateConfiguration $crateConfiguration -Role $role)
        }

        $source = @{
            Repository = $Repository; CrateDirectory = $crateDirectory; CrateConfiguration = $crateConfiguration
        }
        $nonce = New-OpenBladeNativeBuildNonce
        $flags = @(Get-OpenBladeNativeRoleFlags -Repository $Repository)
        $toolchain = Build-OpenBladeNativeRoleImages @source -Roles $roles -Revision $revision -Nonce $nonce `
            -ProductVersion $productVersion -Flags $flags -TargetDirectory (Join-Path $work 'first') -Destination $images
        Invoke-OpenBladeNativeRoleReader -Repository $Repository -Images $images -Revision $revision `
            -PackageSource (Join-Path $work 'no-packages')
        $sysroot = & rustc "+$pin" --print sysroot
        if ($LASTEXITCODE -ne 0) { throw 'Cannot locate the pinned Rust toolchain.' }
        $roleRecords = @(foreach ($role in $roles) {
                Assert-OpenBladeNativeRoleImage -Role $role -Images $images -Revision $revision -Nonce $nonce `
                    -ProductVersion $productVersion -Compiler $toolchain.Compiler[0] -PrivatePath @($Repository, $work, $sysroot, $env:USERPROFILE)
                Copy-Item -LiteralPath (Join-Path $images "$($role.binary).exe") -Destination $staged
            })

        $crateRecords = @(foreach ($crate in $locked) {
                [ordered]@{
                    name = $crate.Name; version = $crate.Version; checksum = $crate.Checksum
                    roles = @($roles | ForEach-Object { $_.role } | Where-Object { $builtFrom[$_] -ccontains "$($crate.Name) $($crate.Version)" })
                }
            })
        $noticeCrates = @($locked | Where-Object {
                $label = "$($_.Name) $($_.Version)"
                @($builtFrom.Values | Where-Object { $_ -ccontains $label }).Count -ne 0
            })
        $notice = New-OpenBladeNativeRoleNotice -Repository $Repository -Revision $revision -Crates $noticeCrates `
            -CrateDirectory $crateDirectory -RustLibraryNotice (Get-OpenBladeRustLibraryNotice -Pin $pin)
        [IO.File]::WriteAllText((Join-Path $staged 'OpenBlade.NativeRoles.NOTICE.txt'), $notice, [Text.UTF8Encoding]::new($false))
        New-OpenBladeCrateArchive -Directory $crateDirectory -Destination (Join-Path $staged 'OpenBlade.NativeRoles.crates.zip')

        $provenancePath = Join-Path $staged 'OpenBlade.NativeRoles.provenance.json'
        $provenance = [ordered]@{
            schemaVersion = 1; productVersion = $productVersion; sourceRevision = $revision; sourceDirectory = $Repository; buildNonce = $nonce
            target = $script:OpenBladeNativeRoleTarget; profile = 'release'; panic = 'unwind'; staticCrt = $true
            compiler = $toolchain.Compiler; linkerVersion = $toolchain.LinkerVersion; linkerSha256 = $toolchain.LinkerSha256
            msvcVersion = $toolchain.MsvcVersion; windowsSdkVersion = $toolchain.WindowsSdkVersion
            flags = $flags
            roles = $roleRecords; crates = $crateRecords
            files = @(Get-ChildItem -LiteralPath $staged -File | Where-Object { $_.Extension -ne '.exe' } | Sort-Object Name | ForEach-Object {
                    [ordered]@{ name = $_.Name; size = $_.Length; sha256 = Get-OpenBladeLowerSha256 -Path $_.FullName }
                })
        }
        [IO.File]::WriteAllText($provenancePath, ($provenance | ConvertTo-Json -Depth 8), [Text.UTF8Encoding]::new($false))

        Assert-OpenBladeNativeRolesReproduce @source -ProvenancePath $provenancePath `
            -TargetDirectory (Join-Path $work 'second') -Destination (Join-Path $work 'rebuilt')
        if ((Get-OpenBladeCleanRevision -Repository $Repository) -cne $revision) { throw 'The source changed during the build.' }
        Assert-OpenBladeSourceArchive -Repository $Repository -Archive $sourceArchive
    }
    finally { Pop-Location }
    [IO.Directory]::Move($staged, $outputPath)
    Remove-Item -LiteralPath $work -Recurse -Force
    Write-Host "Native role images: $outputPath"
}
