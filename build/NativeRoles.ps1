Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'

# Builds the release images of the native roles listed in NativeRoleFeatures.json,
# with their provenance, notices and corresponding source. Build-NativeRoles.ps1
# runs these steps in order; docs/windows-native-role-build.md explains them.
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
    # whole repository, so every tracked and untracked file must match HEAD.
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

function Export-OpenBladeLockedCrates {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][string]$Pin,
        [Parameter(Mandatory)][string]$Destination,
        [Parameter(Mandatory)][string]$Configuration
    )

    # The images are compiled from this copy and it is what the crate archive
    # holds. Cargo checks each file against the checksums in Cargo.lock.
    & cargo "+$Pin" vendor --frozen --quiet --versioned-dirs `
        --manifest-path (Join-Path $Repository "$script:OpenBladeNativeRolePackage/Cargo.toml") $Destination | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'The locked crates are not all available offline; run cargo fetch --locked first.' }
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

function Build-OpenBladeNativeRoleImages {
    param(
        [Parameter(Mandatory)][string]$Repository,
        [Parameter(Mandatory)][object[]]$Roles,
        [Parameter(Mandatory)][string]$Revision,
        [Parameter(Mandatory)][string]$Nonce,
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
            if ($key -match '\A(CARGO|RUST|OPENBLADE_NATIVE_|_?LINK_?\z)' -and $key -notin $kept) {
                [Environment]::SetEnvironmentVariable($key, $null, 'Process')
            }
        }
        $env:CARGO_INCREMENTAL = '0'
        # The last matching prefix wins, so the enclosing repository comes first.
        $env:CARGO_ENCODED_RUSTFLAGS = @('-C', 'target-feature=+crt-static', '-C', 'link-arg=/Brepro',
            "--remap-path-prefix=$Repository=/openblade", "--remap-path-prefix=$CrateDirectory=/crates",
            "--remap-path-prefix=$TargetDirectory=/build") -join [char]31
        $env:OPENBLADE_NATIVE_BUILD_NONCE = $Nonce
        $env:OPENBLADE_NATIVE_SOURCE = $Revision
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
        [Parameter(Mandatory)][string]$Revision
    )

    # The package reader itself decides which images it admits. Its test host
    # reads them as data and writes one canonical record beside each.
    $savedEnvironment = Get-OpenBladeProcessEnvironment
    try {
        $env:OPENBLADE_NATIVE_ROLE_IMAGES = $Images
        $env:OPENBLADE_NATIVE_SOURCE = $Revision
        & dotnet test (Join-Path $Repository 'tests/OpenBlade.Deployment.Tests/OpenBlade.Deployment.Tests.csproj') `
            --configuration Release -m:4 -p:NuGetAudit=false --filter 'FullyQualifiedName~NativeRoleBuildTests' | Out-Host
        if ($LASTEXITCODE -ne 0) { throw 'The package reader refused a native role image.' }
    }
    finally { Restore-OpenBladeProcessEnvironment -Saved $savedEnvironment }
}

function Assert-OpenBladeNativeRoleImage {
    param(
        [Parameter(Mandatory)][psobject]$Role,
        [Parameter(Mandatory)][string]$Images,
        [Parameter(Mandatory)][string]$Revision,
        [Parameter(Mandatory)][string]$Nonce,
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
    # Latin-1 keeps every byte as one character; UTF-16 text has a zero between.
    $bytes = [Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($image))
    foreach ($path in $PrivatePath) {
        foreach ($form in @($path.Replace('/', '\'), $path.Replace('\', '/'))) {
            if ($bytes.IndexOf($form, [StringComparison]::OrdinalIgnoreCase) -ge 0 -or
                $bytes.IndexOf($form.ToCharArray() -join [char]0, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw "The $($Role.role) image contains a path of the build machine."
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

    # Everything the second build uses comes from the record that ships.
    $provenance = Get-Content -LiteralPath $ProvenancePath -Raw | ConvertFrom-Json
    if ((Get-OpenBladeCleanRevision -Repository $Repository) -cne $provenance.sourceRevision) { throw 'The recorded revision is not checked out.' }
    if ($Repository -cne $provenance.sourceDirectory) { throw 'The recorded checkout path differs.' }
    [void](Build-OpenBladeNativeRoleImages -Repository $Repository -Roles @($provenance.roles) `
        -Revision $provenance.sourceRevision -Nonce $provenance.buildNonce -CrateDirectory $CrateDirectory `
        -CrateConfiguration $CrateConfiguration -TargetDirectory $TargetDirectory -Destination $Destination)
    foreach ($role in @($provenance.roles)) {
        $rebuilt = Get-OpenBladeLowerSha256 -Path (Join-Path $Destination "$($role.binary).exe")
        if ($rebuilt -cne $role.unsignedSha256) {
            throw "Two builds of the $($role.role) image differ: $($role.unsignedSha256) and $rebuilt."
        }
    }
}
