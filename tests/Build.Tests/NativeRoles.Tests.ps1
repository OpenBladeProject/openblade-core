[CmdletBinding()]
param()

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. (Join-Path $repository 'build/ManagedBuild.ps1')
. (Join-Path $repository 'build/NativeRoles.ps1')
. (Join-Path $repository 'build/CiBuildScope.ps1')

function Assert-Throws([scriptblock]$Action, [string]$Pattern) {
    $caught = $null
    try { & $Action | Out-Null } catch { $caught = $_.Exception.Message }
    if (-not $caught -or $caught -notlike $Pattern) { throw "Expected '$Pattern', got '$caught'." }
}

# A file with one section entry, for the version, and other content after it.
function Get-RoleImageText([string]$Version, [string]$Content, [string]$Section = '.obver') {
    return $Section.PadRight(8, "`0") + [char]$Version.Length + ("`0" * 11) + [char]32 + ("`0" * 11) + $Version + $Content
}

function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

$testRoot = Join-Path ([IO.Path]::GetTempPath()) ('openblade-native-roles-' + [guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($testRoot)
try {
    # The reviewed list.
    $listPath = Join-Path $repository 'build/NativeRoleFeatures.json'
    $roles = @(Read-OpenBladeNativeRoleList -Path $listPath)
    Assert-True (($roles.role -join ',') -ceq 'service,agent') 'The release list must hold the Service and the Session Agent.'
    foreach ($case in @(
        @{ Edit = { param($list) $list.schemaVersion = 2 }; Expected = '*unknown schema*' },
        @{ Edit = { param($list) $list.roles = @() }; Expected = '*empty*' },
        @{ Edit = { param($list) $list.roles[0].role = 'Service' }; Expected = '*plain role*' },
        @{ Edit = { param($list) $list.roles[0].binary = '../service' }; Expected = '*plain role*' },
        @{ Edit = { param($list) $list.roles[1].role = 'service' }; Expected = '*share one role*' },
        @{ Edit = { param($list) $list.roles[1].binary = $list.roles[0].binary }; Expected = '*share one binary*' },
        @{ Edit = { param($list) $list.roles[0].features = @() }; Expected = '*ordinal order*' },
        @{ Edit = { param($list) [Array]::Reverse($list.roles[0].features) }; Expected = '*ordinal order*' },
        @{ Edit = { param($list) $list.roles[0].features += $list.roles[0].features[-1] }; Expected = '*ordinal order*' },
        @{ Edit = { param($list) $list.roles[0].features = @('a,b') }; Expected = '*ordinal order*' },
        @{ Edit = { param($list) $list.roles[0].features += 'vm-scm-fixture' }; Expected = '*test support: vm-scm-fixture*' },
        @{ Edit = { param($list) $list.roles[1].features = @('test-support') }; Expected = '*test support*' },
        @{ Edit = { param($list) $list.roles[1].capabilities = @() }; Expected = '*capabilities are missing*' }
    )) {
        $list = Get-Content -LiteralPath $listPath -Raw | ConvertFrom-Json
        & $case.Edit $list
        $changedPath = Join-Path $testRoot 'list.json'
        [IO.File]::WriteAllText($changedPath, ($list | ConvertTo-Json -Depth 5))
        Assert-Throws { Read-OpenBladeNativeRoleList -Path $changedPath } $case.Expected
    }

    # Only a committed tree has a source archive that matches the images.
    $fixture = Join-Path $testRoot 'repository'
    & git init --quiet $fixture
    [IO.File]::WriteAllText((Join-Path $fixture 'tracked.txt'), 'one')
    & git -C $fixture -c core.autocrlf=false add tracked.txt
    & git -C $fixture -c user.name=OpenBlade -c user.email=openblade@example.invalid -c commit.gpgsign=false commit --quiet -m 'test: fixture'
    if ($LASTEXITCODE -ne 0) { throw 'The fixture repository could not be committed.' }
    Assert-True ((Get-OpenBladeCleanRevision -Repository $fixture) -cmatch '\A[0-9a-f]{40}\z') 'A clean tree must give its revision.'
    [IO.File]::WriteAllText((Join-Path $fixture 'untracked.txt'), 'two')
    Assert-Throws { Get-OpenBladeCleanRevision -Repository $fixture } '*every change*'
    Remove-Item -LiteralPath (Join-Path $fixture 'untracked.txt')
    [IO.File]::WriteAllText((Join-Path $fixture 'tracked.txt'), 'three')
    Assert-Throws { Get-OpenBladeCleanRevision -Repository $fixture } '*every change*'

    # The provenance names the checkout path, so it must not name a user.
    Assert-OpenBladePublicCheckout -Repository 'C:\src\openblade-core'
    Assert-OpenBladePublicCheckout -Repository ($env:USERPROFILE + '-shared\openblade-core')
    foreach ($private in @($env:USERPROFILE, (Join-Path $env:USERPROFILE.ToUpperInvariant() 'source\openblade-core'))) {
        Assert-Throws { Assert-OpenBladePublicCheckout -Repository $private } '*outside your user folder*'
    }

    $first = New-OpenBladeNativeBuildNonce
    Assert-True ($first -cmatch '\A[0-9a-f]{64}\z' -and $first -cne (New-OpenBladeNativeBuildNonce)) 'Each package needs its own nonce.'

    # Locked crates.
    $lockPath = Join-Path $testRoot 'Cargo.lock'
    $locked = "[[package]]`nname = `"local`"`nversion = `"0.0.0`"`n`n[[package]]`nname = `"kept`"`nversion = `"1.2.3`"`n" +
        "source = `"registry+https://github.com/rust-lang/crates.io-index`"`nchecksum = `"$('a' * 64)`"`n"
    foreach ($newline in @("`n", "`r`n")) {
        [IO.File]::WriteAllText($lockPath, $locked.Replace("`n", $newline))
        $crates = @(Get-OpenBladeLockedCrates -LockPath $lockPath)
        Assert-True ($crates.Count -eq 1 -and $crates[0].Name -ceq 'kept' -and $crates[0].Checksum -ceq 'a' * 64) 'The locked crates were misread.'
    }
    [IO.File]::WriteAllText($lockPath, $locked.Replace('registry+https://github.com/rust-lang/crates.io-index', 'git+https://example.invalid/kept'))
    Assert-Throws { Get-OpenBladeLockedCrates -LockPath $lockPath } '*crates.io release*'
    Assert-True (@(Get-OpenBladeLockedCrates -LockPath (Join-Path $repository 'tools/openblade-windows-host/Cargo.lock')).Count -gt 0) 'The host lock must be readable.'

    # Notices and the crate archive.
    $vendor = Join-Path $testRoot 'vendor'
    $crateDirectory = Join-Path $vendor 'kept-1.2.3'
    [void][IO.Directory]::CreateDirectory($crateDirectory)
    [IO.File]::WriteAllText((Join-Path $crateDirectory 'Cargo.toml'), "[package]`nname = `"kept`"`nlicense = `"MIT`"`n")
    $noticeInput = @{ Repository = $repository; Revision = 'b' * 40; Crates = $crates; CrateDirectory = $vendor; RustLibraryNotice = "`nrust-notice" }
    Assert-Throws { New-OpenBladeNativeRoleNotice @noticeInput } '*kept 1.2.3 crate has no licence text*'
    [IO.File]::WriteAllText((Join-Path $crateDirectory 'LICENSE-MIT'), 'kept-licence-text')
    $notice = New-OpenBladeNativeRoleNotice @noticeInput
    foreach ($expected in @('kept 1.2.3 - MIT', 'kept-licence-text', 'rust-notice', ('tree/' + 'b' * 40), 'GNU GENERAL PUBLIC LICENSE')) {
        Assert-True ($notice.Contains($expected)) "The notice must contain '$expected'."
    }
    foreach ($name in @('one.zip', 'two.zip')) {
        New-OpenBladeCrateArchive -Directory $vendor -Destination (Join-Path $testRoot $name)
        (Get-Item -LiteralPath (Join-Path $crateDirectory 'Cargo.toml')).LastWriteTimeUtc = [DateTime]::UtcNow.AddDays(-9)
    }
    Assert-True ((Get-OpenBladeLowerSha256 (Join-Path $testRoot 'one.zip')) -ceq (Get-OpenBladeLowerSha256 (Join-Path $testRoot 'two.zip'))) 'Equal crates must give equal archives.'

    # The reader's record must say exactly what the list and the build say.
    $role = $roles[0]
    $image = Join-Path $testRoot "$($role.binary).exe"
    $recordPath = Join-Path $testRoot "$($role.binary).record"
    $check = @{
        Role = $role; Images = $testRoot; Revision = 'c' * 40; Nonce = 'd' * 64; ProductVersion = '1.2.3+cccccccc'; Compiler = 'rustc 1.0.0 (test)'
        PrivatePath = @('C:\Private Work', "C:\J$([char]0xFC)rgen", "C:\$([char]0x4F60)")
    }
    [IO.File]::WriteAllText($image, (Get-RoleImageText '1.2.3+cccccccc' 'image'))
    Assert-Throws { Assert-OpenBladeNativeRoleImage @check } '*wrote no service record*'
    $record = @('OpenBlade.NativeArtifactRecord.v2', ('d' * 64 + '-service'), 'service', 'x86_64-pc-windows-msvc', ('c' * 40),
        ($role.features -join ','), 'rustc 1.0.0 (test)', 'release', "$((Get-Item -LiteralPath $image).Length)", (Get-OpenBladeLowerSha256 $image), 'kernel32.dll,ntdll.dll',
        ($role.capabilities -join ','), '')
    [IO.File]::WriteAllText($recordPath, $record -join "`n")
    $accepted = Assert-OpenBladeNativeRoleImage @check
    Assert-True (($accepted.imports -join ' ') -ceq 'kernel32.dll ntdll.dll' -and $accepted.unsignedSha256 -ceq $record[9]) 'The accepted image was misrecorded.'
    # Every line but the imports has one expected value.
    foreach ($index in @(0..9) + 11, 12) {
        $changed = @($record)
        $changed[$index] = 'other'
        [IO.File]::WriteAllText($recordPath, $changed -join "`n")
        Assert-Throws { Assert-OpenBladeNativeRoleImage @check } '*differs from the reviewed recipe*'
    }
    [IO.File]::WriteAllText($recordPath, $record[0..5] -join "`n")
    Assert-Throws { Assert-OpenBladeNativeRoleImage @check } '*differs from the reviewed recipe*'
    # The version must be whole in its own section; the same text elsewhere does not count.
    foreach ($text in @('1.2.3+cccccccc', (Get-RoleImageText '1.2.3+cccccccc' 'image' '.rdata'), (Get-RoleImageText '1.2.3+cccccccd' '1.2.3+cccccccc'),
            (Get-RoleImageText '1.2.3+ccccccc' 'c'), '.obver', (Get-RoleImageText '1.2.3+cccccccc' '').Substring(0, 45))) {
        [IO.File]::WriteAllText($image, $text)
        $record[8] = "$($text.Length)"
        $record[9] = Get-OpenBladeLowerSha256 $image
        [IO.File]::WriteAllText($recordPath, $record -join "`n")
        Assert-Throws { Assert-OpenBladeNativeRoleImage @check } "*image keeps the version *, not '1.2.3+cccccccc'*"
    }
    foreach ($leak in @(
        [Text.Encoding]::ASCII.GetBytes('x C:\private work\src'),
        [Text.Encoding]::ASCII.GetBytes('x C:/Private Work/src'),
        [Text.Encoding]::Unicode.GetBytes('C:\Private Work\src'),
        [Text.Encoding]::UTF8.GetBytes("x C:\J$([char]0xFC)rgen\src"),
        [Text.Encoding]::Unicode.GetBytes("C:\$([char]0x4F60)\src")
    )) {
        $leak = [Text.Encoding]::ASCII.GetBytes((Get-RoleImageText '1.2.3+cccccccc' '')) + $leak
        [IO.File]::WriteAllBytes($image, $leak)
        $record[8] = "$($leak.Length)"
        $record[9] = Get-OpenBladeLowerSha256 $image
        [IO.File]::WriteAllText($recordPath, $record -join "`n")
        Assert-Throws { Assert-OpenBladeNativeRoleImage @check } '*path of the build machine*'
    }

    # The whole package, with only the tools and their output replaced.
    $savedEnvironment = Get-OpenBladeProcessEnvironment
    & {
        $repo = Join-Path $testRoot 'package'
        $outside = Join-Path $testRoot 'tools'
        $env:USERPROFILE = Join-Path $testRoot "J$([char]0xFC)rgen"
        $env:CARGO_HOME = Join-Path $testRoot 'cargo-home'
        $crateFile = Join-Path $env:CARGO_HOME 'registry/cache/index.crates.io-1/kept-1.2.3.crate'
        foreach ($directory in @('rust', 'build', 'tools/openblade-windows-host')) { [void][IO.Directory]::CreateDirectory((Join-Path $repo $directory)) }
        foreach ($directory in @((Split-Path -Parent $crateFile), (Join-Path $env:CARGO_HOME 'registry/index/index.crates.io-1'))) { [void][IO.Directory]::CreateDirectory($directory) }
        [IO.File]::WriteAllText($crateFile, 'kept crate')
        [IO.File]::WriteAllText((Join-Path $repo 'tools/openblade-windows-host/Cargo.lock'), $locked.Replace('a' * 64, (Get-OpenBladeLowerSha256 $crateFile)))
        [IO.File]::WriteAllText((Join-Path $repo 'rust/rust-toolchain.toml'), "channel = `"1.0.0`"`n")
        [IO.File]::WriteAllText((Join-Path $repo 'LICENSE'), 'GPL')
        [IO.File]::WriteAllText((Join-Path $repo 'Directory.Build.props'), '<Project><PropertyGroup><OpenBladeVersion>1.2.3</OpenBladeVersion></PropertyGroup></Project>')
        Copy-Item -LiteralPath $listPath -Destination (Join-Path $repo 'build')
        & git init --quiet $repo
        & git -C $repo config core.autocrlf false
        & git -C $repo add --all
        & git -C $repo -c user.name=OpenBlade -c user.email=openblade@example.invalid -c commit.gpgsign=false commit --quiet -m 'test: package'
        if ($LASTEXITCODE -ne 0) { throw 'The package repository could not be committed.' }

        $assertNoConfiguration = ${function:Assert-OpenBladeCargoConfigurationAbsent}
        function Assert-OpenBladeCargoConfigurationAbsent {
            param([string]$Directory)
            Assert-True ($Directory -ceq (Join-Path $repo 'rust')) 'The build directory must be checked for Cargo configuration.'
            # The folders above this fixture belong to whoever runs the test.
            & $assertNoConfiguration -Directory ([IO.Path]::GetPathRoot($Directory))
        }
        function Enter-OpenBladeNativeToolchain {
            param([string]$Repository)
            $env:OPENBLADE_TEST_TOOLCHAIN = 'entered'
            return [pscustomobject]@{ Pin = '1.0.0'; Compiler = @('rustc 1.0.0 (test)'); LinkerVersion = '1'; LinkerSha256 = '2'; MsvcVersion = '3'; WindowsSdkVersion = '4' }
        }
        function Get-OpenBladeRustLibraryNotice { param([string]$Pin) 'rust-notice' }
        function rustc { $global:LASTEXITCODE = 0; $outside }
        function cargo {
            $global:LASTEXITCODE = 0
            switch ($args[1]) {
                'vendor' {
                    Assert-True ($env:CARGO_HOME -cne (Join-Path $testRoot 'cargo-home') -and
                        [IO.File]::ReadAllText((Join-Path $env:CARGO_HOME 'registry/cache/index.crates.io-1/kept-1.2.3.crate')) -ceq 'kept crate' -and
                        (Test-Path -LiteralPath (Join-Path $env:CARGO_HOME 'registry/index/index.crates.io-1'))) 'Cargo must unpack the verified copies.'
                    Copy-Item -LiteralPath $vendor -Destination $args[-1] -Recurse
                }
                'tree' { 'openblade-windows-host v0.0.0 (local)'; 'kept v1.2.3' }
                'build' {
                    $binary = $args[[Array]::IndexOf($args, '--bin') + 1]
                    $builds.Add([pscustomobject]@{ Arguments = @($args); Environment = Get-OpenBladeProcessEnvironment })
                    $content = Get-RoleImageText $env:OPENBLADE_NATIVE_VERSION "$binary $env:OPENBLADE_NATIVE_BUILD_NONCE $env:OPENBLADE_NATIVE_SOURCE"
                    if ($case.ContainsKey('OnBuild')) { $content += & $case.OnBuild $builds.Count }
                    $release = Join-Path $env:CARGO_TARGET_DIR 'x86_64-pc-windows-msvc/release'
                    [void][IO.Directory]::CreateDirectory($release)
                    [IO.File]::WriteAllText((Join-Path $release "$binary.exe"), $content)
                }
            }
        }
        function dotnet {
            $global:LASTEXITCODE = 0
            if ($args[0] -ceq 'restore') {
                Assert-True (@(Get-ChildItem -LiteralPath $args[[Array]::IndexOf($args, '--source') + 1]).Count -eq 0) 'The reader restore must stay offline.'
                return
            }
            Assert-True ($args -ccontains '--no-restore') 'The reader test must not restore again.'
            foreach ($entry in $roles) {
                $built = Join-Path $env:OPENBLADE_NATIVE_ROLE_IMAGES $entry.binary
                [IO.File]::WriteAllText("$built.record", (@('OpenBlade.NativeArtifactRecord.v2',
                            "$($builds[0].Environment['OPENBLADE_NATIVE_BUILD_NONCE'])-$($entry.role)", $entry.role, 'x86_64-pc-windows-msvc',
                            $env:OPENBLADE_NATIVE_SOURCE, ($entry.features -join ','), 'rustc 1.0.0 (test)', 'release',
                            "$((Get-Item -LiteralPath "$built.exe").Length)", (Get-OpenBladeLowerSha256 "$built.exe"), 'kernel32.dll',
                            ($entry.capabilities -join ','), '') -join "`n"))
            }
            if ($case.ContainsKey('ReaderExit')) { $global:LASTEXITCODE = $case.ReaderExit }
        }

        # None of these may reach Cargo, and the caller gets all of them back.
        $hostile = @('LINK', '_LINK_', 'RUSTFLAGS', 'RUSTC_BOOTSTRAP', 'CARGO_BUILD_RUSTFLAGS', '__CARGO_DEFAULT_LIB_METADATA')
        foreach ($name in $hostile) { [Environment]::SetEnvironmentVariable($name, 'hostile', 'Process') }
        # Windows PowerShell cannot set an empty variable again, so skip those.
        $environmentText = { @([Environment]::GetEnvironmentVariables('Process').GetEnumerator() | Where-Object { $_.Value } | ForEach-Object { "$($_.Key)=$($_.Value)" } | Sort-Object) -join "`n" }
        $before = & $environmentText
        $case = @{}
        $builds = [Collections.Generic.List[object]]::new()
        $package = Join-Path $testRoot 'accepted'
        $short = (& git -C $repo rev-parse HEAD).Substring(0, 8)
        New-OpenBladeNativeRolePackage -Repository $repo -Output $package -BuildChannel LocalDev
        Assert-True ((& $environmentText) -ceq $before) 'The environment must be restored.'
        Assert-True (@(Get-ChildItem -LiteralPath $package).Count -eq 6 -and @(Get-ChildItem -LiteralPath $testRoot -Filter 'accepted.work-*').Count -eq 0) 'The package must hold its six files and leave no work directory.'
        $provenance = Get-Content -LiteralPath (Join-Path $package 'OpenBlade.NativeRoles.provenance.json') -Raw | ConvertFrom-Json
        Assert-True (($provenance.flags -join ' ') -ceq ("-Ctarget-feature=+crt-static -Clink-arg=/Brepro -Ccodegen-units=1 --remap-path-prefix=$repo=/openblade " +
                '--remap-path-prefix=<crates>=/crates --remap-path-prefix=<target>=/build')) 'The recorded flags changed.'
        Assert-True ($builds.Count -eq 4) 'Each role must be built twice.'
        Assert-True ($provenance.productVersion -ceq "1.2.3+$short") 'A local build states the product version and its revision.'
        for ($index = 0; $index -lt $builds.Count; $index++) {
            $build = $builds[$index]
            $expected = $roles[$index % 2]
            foreach ($name in $hostile) { Assert-True (-not $build.Environment.ContainsKey($name)) "$name must not reach Cargo." }
            Assert-True ($build.Environment['OPENBLADE_NATIVE_VERSION'] -ceq $provenance.productVersion) 'Both builds must state the recorded version.'
            $target = Split-Path -Parent $build.Environment['CARGO_TARGET_DIR']
            $crateRoot = Join-Path (Split-Path -Parent $target) 'vendor'
            Assert-True ($build.Environment['CARGO_ENCODED_RUSTFLAGS'] -ceq ($provenance.flags -join [char]31).Replace('<crates>', $crateRoot).Replace('<target>', $target)) 'The build must use the recorded flags.'
            Assert-True (($build.Arguments -join ' ') -ceq ("+1.0.0 build --frozen --release --config $(Split-Path -Parent $target)\crates.toml " +
                    "--manifest-path $repo\tools\openblade-windows-host\Cargo.toml --target x86_64-pc-windows-msvc " +
                    "--no-default-features --features $($expected.features -join ',') --bin $($expected.binary)")) 'The Cargo command changed; update the guide as well.'
        }

        # A release channel states the version of its managed programs, in both builds.
        foreach ($channel in @(
            @{ Name = 'Stable'; Number = 0; Version = "1.2.3+$short" },
            @{ Name = 'Nightly'; Number = 7; Version = "1.2.3-nightly.7+$short" },
            @{ Name = 'Nightly'; Number = 65535; Version = "1.2.3-nightly.65535+$short" }
        )) {
            $builds.Clear()
            $output = Join-Path $testRoot "$($channel.Name)-$($channel.Number)"
            New-OpenBladeNativeRolePackage -Repository $repo -Output $output -BuildChannel $channel.Name -BuildRevision $channel.Number
            $stated = @(@($builds | ForEach-Object { $_.Environment['OPENBLADE_NATIVE_VERSION'] }) +
                (Get-Content -LiteralPath (Join-Path $output 'OpenBlade.NativeRoles.provenance.json') -Raw | ConvertFrom-Json).productVersion)
            Assert-True ($stated.Count -eq 5 -and @($stated | Where-Object { $_ -cne $channel.Version }).Count -eq 0) "$($channel.Name) $($channel.Number) states '$($stated -join "', '")'."
        }
        $builds.Clear()
        foreach ($channel in @(
            @{ Name = 'Stable'; Number = 7; Expected = '*Only a Nightly build*' },
            @{ Name = 'Nightly'; Number = 0; Expected = '*non-zero build revision*' },
            @{ Name = 'nightly'; Number = 0; Expected = '*non-zero build revision*' },
            @{ Name = 'LocalDev'; Number = 7; Expected = '*Only a Nightly build*' },
            @{ Name = 'Preview'; Number = 0; Expected = '*BuildChannel*' }
        )) {
            Assert-Throws { New-OpenBladeNativeRolePackage -Repository $repo -Output (Join-Path $testRoot 'refused') -BuildChannel $channel.Name -BuildRevision $channel.Number } $channel.Expected
            Assert-True ($builds.Count -eq 0) "$($channel.Name) $($channel.Number) must be refused before a build."
        }

        # Each guard refuses the package and leaves no output directory.
        $licence = Join-Path $repo 'LICENSE'
        $configuration = Join-Path $env:CARGO_HOME 'config.toml'
        $otherCache = Join-Path $env:CARGO_HOME 'registry/cache/index.crates.io-2'
        foreach ($case in @(
            @{ Expected = '*External Cargo configuration*'; Builds = 0
                Before = { [IO.File]::WriteAllText($configuration, '') }; After = { Remove-Item -LiteralPath $configuration } },
            @{ Expected = '*kept-1.2.3.crate is not the crate that Cargo.lock names*'; Builds = 0
                Before = { [IO.File]::WriteAllText($crateFile, 'changed crate') }; After = { [IO.File]::WriteAllText($crateFile, 'kept crate') } },
            @{ Expected = '*index.crates.io-2\kept-1.2.3.crate is not the crate that Cargo.lock names*'; Builds = 0
                Before = { [void][IO.Directory]::CreateDirectory($otherCache); [IO.File]::WriteAllText((Join-Path $otherCache 'kept-1.2.3.crate'), 'changed crate') }
                After = { Remove-Item -LiteralPath $otherCache -Recurse } },
            @{ Expected = '*kept-1.2.3.crate is not available offline*'; Builds = 0
                Before = { Remove-Item -LiteralPath $crateFile }; After = { [IO.File]::WriteAllText($crateFile, 'kept crate') } },
            @{ Expected = 'LICENSE differs from the source archive*'; Builds = 0
                Before = { & git -C $repo update-index --skip-worktree LICENSE; [IO.File]::WriteAllText($licence, 'changed') }
                After = { [IO.File]::WriteAllText($licence, 'GPL'); & git -C $repo update-index --no-skip-worktree LICENSE } },
            @{ Expected = '*refused a native role image*'; Builds = 2; ReaderExit = 1 },
            @{ Expected = '*path of the build machine*'; Builds = 2; OnBuild = { " $env:USERPROFILE" } },
            @{ Expected = '*Two builds of the service image differ*'; Builds = 4; OnBuild = { param($count) if ($count -gt 2) { ' other' } } },
            @{ Expected = '*every change*'; Builds = 4
                OnBuild = { param($count) if ($count -eq 4) { [IO.File]::WriteAllText((Join-Path $repo 'late.txt'), '') } }; After = { Remove-Item -LiteralPath (Join-Path $repo 'late.txt') } },
            @{ Expected = 'LICENSE differs from the source archive*'; Builds = 4
                OnBuild = { param($count) if ($count -eq 4) { & git -C $repo update-index --assume-unchanged LICENSE; [IO.File]::WriteAllText($licence, 'late') } }
                After = { [IO.File]::WriteAllText($licence, 'GPL'); & git -C $repo update-index --no-assume-unchanged LICENSE } }
        )) {
            $builds.Clear()
            if ($case.ContainsKey('Before')) { & $case.Before }
            Assert-Throws { New-OpenBladeNativeRolePackage -Repository $repo -Output (Join-Path $testRoot 'refused') -BuildChannel LocalDev } $case.Expected
            Assert-True ($builds.Count -eq $case.Builds) "'$($case.Expected)' must stop the script after $($case.Builds) builds, not $($builds.Count)."
            Assert-True (-not (Test-Path -LiteralPath (Join-Path $testRoot 'refused'))) 'A refused package must leave no output directory.'
            if ($case.ContainsKey('After')) { & $case.After }
        }

        # A package is compared only at the revision and path that it records.
        $recordedPath = Join-Path $testRoot 'provenance.json'
        $case = @{}
        Assert-OpenBladeNativeRolesReproduce -ProvenancePath (Join-Path $package 'OpenBlade.NativeRoles.provenance.json') -Repository $repo `
            -CrateDirectory $vendor -CrateConfiguration $lockPath -TargetDirectory (Join-Path $testRoot 'same') -Destination $testRoot
        foreach ($change in @(
            @{ Property = 'sourceRevision'; Value = 'e' * 40; Expected = '*recorded revision is not checked out*' },
            @{ Property = 'sourceDirectory'; Value = 'C:\elsewhere'; Expected = '*recorded checkout path differs*' },
            # The fixture's images state the version they are given, as real ones do.
            @{ Property = 'productVersion'; Value = "1.2.4+$short"; Expected = '*Two builds of the service image differ*' }
        )) {
            $changed = $provenance | ConvertTo-Json -Depth 8 | ConvertFrom-Json
            $changed.($change.Property) = $change.Value
            [IO.File]::WriteAllText($recordedPath, ($changed | ConvertTo-Json -Depth 8))
            Assert-Throws {
                Assert-OpenBladeNativeRolesReproduce -ProvenancePath $recordedPath -Repository $repo -CrateDirectory $vendor `
                    -CrateConfiguration $lockPath -TargetDirectory (Join-Path $testRoot 'target') -Destination $testRoot
            } $change.Expected
        }
    }
    Restore-OpenBladeProcessEnvironment -Saved $savedEnvironment

    # The managed programs of each release channel, from what ManagedBuild.ps1 passes to the build and what
    # the build makes of it. BuildIdentity.ps1 alone does not say: Stable takes the SDK's own text.
    # Publish.ps1 and NativePackage.ps1 take the arguments from there and may not add to them.
    $rules = @('ManagedBuild', 'Publish', 'NativePackage', 'NativeBundle' | ForEach-Object { [IO.File]::ReadAllText((Join-Path $repository "build/$_.ps1")) })
    foreach ($property in @('InformationalVersion', '(IncludeSourceRevisionInInformationalVersion|SourceRevisionId)')) {
        $found = @($rules | ForEach-Object { [regex]::Matches($_, "\b$property=").Count })
        Assert-True (($found -join ' ') -ceq '1 0 0 0') "Only ManagedBuild.ps1 may set $property, and once; found $found."
    }
    $head = & git -C $repository rev-parse HEAD
    [xml]$properties = Get-Content -LiteralPath (Join-Path $repository 'Directory.Build.props') -Raw
    foreach ($channel in @(@{ Name = 'Stable'; Number = 0; Digits = 40 }, @{ Name = 'Nightly'; Number = 7; Digits = 8 })) {
        $buildIdentity = Resolve-OpenBladeBuildIdentity -BaseVersion $properties.SelectSingleNode('//OpenBladeVersion').InnerText -Channel $channel.Name -BuildRevision $channel.Number -SourceRevision $head
        $versionArguments = @(Get-OpenBladeManagedVersionArguments -BuildIdentity $buildIdentity)
        $managed = & dotnet msbuild (Join-Path $repository 'src/OpenBlade.Contracts/OpenBlade.Contracts.csproj') -target:AddSourceRevisionToInformationalVersion -getProperty:InformationalVersion @versionArguments
        Assert-True ($LASTEXITCODE -eq 0) "The managed $($channel.Name) version could not be read: $managed"
        $native = Get-OpenBladeNativeRoleVersion -Repository $repository -BuildChannel $channel.Name -BuildRevision $channel.Number -Revision $head
        # OpenBladeProductVersion.Read shows at most eight digits of the revision, which the images state.
        Assert-True ($managed -cmatch "\+[0-9a-f]{$($channel.Digits)}\z" -and $native -ceq ($managed -creplace '(?<=\+[0-9a-f]{8})[0-9a-f]+\z', '')) "$($channel.Name) images state '$native' and the managed programs '$managed'."
    }

    # CI: the list reaches the managed reader's tests, and this suite covers the recipe.
    $deployment = 'tests/OpenBlade.Deployment.Tests/OpenBlade.Deployment.Tests.csproj'
    foreach ($path in @('build/NativeRoleFeatures.json', 'build/NativeRoles.ps1', 'build/Build-NativeRoles.ps1', 'build/BuildIdentity.ps1', 'build/Publish.ps1', 'build/NativePackage.ps1', 'build/NativeBundle.ps1', 'build/ManagedBuild.ps1')) {
        $plan = Get-OpenBladeCiPlan -Repository $repository -ChangedPath @($path)
        Assert-True ($plan.Mode -cne 'full' -and $plan.ContractTests -ccontains 'tests/Build.Tests/NativeRoles.Tests.ps1') "$path must select this suite."
        Assert-True (($plan.TestProjects -ccontains $deployment) -eq ($path -like '*.json')) "$path selects the wrong managed tests."
    }

    # rust.yml starts for every file the native code or its tests compile in.
    $workflow = [IO.File]::ReadAllText((Join-Path $repository '.github/workflows/rust.yml'))
    $lists = @([regex]::Matches($workflow, "(?m)^    paths:\r?\n(?:^      - '[^']+'\r?\n)+") | ForEach-Object {
            , @([regex]::Matches($_.Value, "'([^']+)'") | ForEach-Object { $_.Groups[1].Value })
        })
    Assert-True ($lists.Count -eq 2 -and ($lists[0] -join "`n") -ceq ($lists[1] -join "`n")) 'Pushes and pull requests must watch the same paths.'
    $watched = $lists[0]
    # The managed package reader and writer and their custody also start the Rust reader's tests.
    foreach ($path in @('build/NativeRoles.ps1', 'build/Build-NativeRoles.ps1', 'build/NativeRoleFeatures.json', 'src/OpenBlade.NativeCustody/**',
            'src/OpenBlade.NativePackages/**')) {
        Assert-True ($watched -ccontains $path) "rust.yml must watch $path."
    }
    $sources = @(& git -C $repository ls-files -- 'rust/*.rs' 'tools/openblade-windows-host/*.rs' 'tools/openblade-discovery/*.rs')
    Assert-True ($LASTEXITCODE -eq 0 -and $sources.Count -ne 0) 'The native sources could not be listed.'
    foreach ($source in $sources) {
        $sourcePath = Join-Path $repository $source
        foreach ($match in [regex]::Matches([IO.File]::ReadAllText($sourcePath), 'include_(?:str|bytes)!\(\s*"([^"]+)"')) {
            $included = [IO.Path]::GetFullPath((Join-Path (Split-Path -Parent $sourcePath) $match.Groups[1].Value))
            $included = $included.Substring($repository.Length + 1).Replace('\', '/')
            $matched = @($watched | Where-Object { $included -clike $_.Replace('**', '*') }).Count -ne 0
            Assert-True $matched "rust.yml must watch $included, which $source includes."
        }
    }

    # The release images themselves are built by their own workflow, for main and for changes of what builds them.
    $release = [IO.File]::ReadAllText((Join-Path $repository '.github/workflows/native-roles.yml'))
    Assert-True ($release -cmatch '(?m)^  push:\r?\n    branches:\r?\n      - main\r?\n  pull_request:\r?$') 'Every push to main must build the release images.'
    foreach ($path in @('.github/workflows/native-roles.yml', 'build/Build-NativeRoles.ps1', 'build/BuildIdentity.ps1', 'build/NativePayload.ps1', 'build/NativeRoleFeatures.json',
            'build/NativeRoles.ps1', 'build/Prepare-NativeToolchain.ps1')) {
        Assert-True ($release.Contains("- '$path'")) "native-roles.yml must watch $path."
    }
    Assert-True ($release.Contains('./build/Build-NativeRoles.ps1 -Output')) 'native-roles.yml must run the role build.'
    # A run by hand chooses the channel. Its inputs reach the scripts as environment variables, never as script text.
    Assert-True ($release.Contains('-BuildChannel $env:CHANNEL -BuildRevision $env:REVISION')) 'native-roles.yml must build the chosen channel.'
    $inputLines = @($release -split '\r?\n' | Where-Object { $_.Contains('inputs.') })
    Assert-True ($inputLines.Count -ne 0 -and @($inputLines | Where-Object { $_ -cnotmatch '^          (CHANNEL|REVISION): \$\{\{ inputs\.(channel|revision) \|\| ''\w+'' \}\}$' }).Count -eq 0) 'native-roles.yml may use an input only as an environment variable.'

    Write-Host 'Native role build contracts passed (reviewed list, clean source, notices, image records, reproduction, CI paths).'
}
finally {
    if (Test-Path -LiteralPath Variable:savedEnvironment) { Restore-OpenBladeProcessEnvironment -Saved $savedEnvironment }
    # This exact test-owned directory is always under the OS temporary root.
    $resolvedTestRoot = [IO.Path]::GetFullPath($testRoot)
    $temporaryPrefix = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\') + '\'
    if (-not $resolvedTestRoot.StartsWith($temporaryPrefix, [StringComparison]::OrdinalIgnoreCase)) { throw 'Unsafe native role test cleanup path.' }
    Remove-Item -LiteralPath $testRoot -Recurse -Force
}
