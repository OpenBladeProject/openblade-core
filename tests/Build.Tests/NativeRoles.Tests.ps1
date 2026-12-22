[CmdletBinding()]
param()

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. (Join-Path $repository 'build/NativeRoles.ps1')
. (Join-Path $repository 'build/CiBuildScope.ps1')

function Assert-Throws([scriptblock]$Action, [string]$Pattern) {
    $caught = $null
    try { & $Action | Out-Null } catch { $caught = $_.Exception.Message }
    if (-not $caught -or $caught -notlike $Pattern) { throw "Expected '$Pattern', got '$caught'." }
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
        Role = $role; Images = $testRoot; Revision = 'c' * 40; Nonce = 'd' * 64; Compiler = 'rustc 1.0.0 (test)'
        PrivatePath = @('C:\Private Work')
    }
    [IO.File]::WriteAllBytes($image, [Text.Encoding]::ASCII.GetBytes('image'))
    Assert-Throws { Assert-OpenBladeNativeRoleImage @check } '*wrote no service record*'
    $record = @('OpenBlade.NativeArtifactRecord.v2', ('d' * 64 + '-service'), 'service', 'x86_64-pc-windows-msvc', ('c' * 40),
        ($role.features -join ','), 'rustc 1.0.0 (test)', 'release', '5', (Get-OpenBladeLowerSha256 $image), 'kernel32.dll,ntdll.dll',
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
    foreach ($leak in @(
        [Text.Encoding]::ASCII.GetBytes('x C:\private work\src'),
        [Text.Encoding]::ASCII.GetBytes('x C:/Private Work/src'),
        [Text.Encoding]::Unicode.GetBytes('C:\Private Work\src')
    )) {
        [IO.File]::WriteAllBytes($image, $leak)
        $record[8] = "$($leak.Length)"
        $record[9] = Get-OpenBladeLowerSha256 $image
        [IO.File]::WriteAllText($recordPath, $record -join "`n")
        Assert-Throws { Assert-OpenBladeNativeRoleImage @check } '*path of the build machine*'
    }

    # The comparison rebuilds from the record and refuses any difference.
    & git -C $fixture checkout --quiet -- .
    $provenancePath = Join-Path $testRoot 'provenance.json'
    [IO.File]::WriteAllText($provenancePath, (@{
                sourceRevision = Get-OpenBladeCleanRevision -Repository $fixture; sourceDirectory = $fixture; buildNonce = 'd' * 64
                roles = @(@{ role = 'service'; binary = 'openblade-test'; features = @('a'); unsignedSha256 = '' })
            } | ConvertTo-Json -Depth 5))
    $rebuild = @{
        ProvenancePath = $provenancePath; Repository = $fixture; CrateDirectory = $vendor; CrateConfiguration = $lockPath
        TargetDirectory = Join-Path $testRoot 'target'; Destination = $testRoot
    }
    & {
        function Build-OpenBladeNativeRoleImages {
            param($Repository, $Roles, $Revision, $Nonce, $CrateDirectory, $CrateConfiguration, $TargetDirectory, $Destination)
            [IO.File]::WriteAllText((Join-Path $Destination 'openblade-test.exe'), "$Revision $Nonce $($Roles[0].features)")
        }
        Assert-Throws { Assert-OpenBladeNativeRolesReproduce @rebuild } '*Two builds of the service image differ*'
        $provenance = Get-Content -LiteralPath $provenancePath -Raw | ConvertFrom-Json
        $provenance.roles[0].unsignedSha256 = Get-OpenBladeLowerSha256 (Join-Path $testRoot 'openblade-test.exe')
        [IO.File]::WriteAllText($provenancePath, ($provenance | ConvertTo-Json -Depth 5))
        Assert-OpenBladeNativeRolesReproduce @rebuild
        $provenance.sourceDirectory = 'C:\elsewhere'
        [IO.File]::WriteAllText($provenancePath, ($provenance | ConvertTo-Json -Depth 5))
        Assert-Throws { Assert-OpenBladeNativeRolesReproduce @rebuild } '*recorded checkout path differs*'
        $provenance.sourceRevision = 'e' * 40
        [IO.File]::WriteAllText($provenancePath, ($provenance | ConvertTo-Json -Depth 5))
        Assert-Throws { Assert-OpenBladeNativeRolesReproduce @rebuild } '*recorded revision is not checked out*'
    }

    # CI: the list reaches the managed reader's tests, and this suite covers the recipe.
    $deployment = 'tests/OpenBlade.Deployment.Tests/OpenBlade.Deployment.Tests.csproj'
    foreach ($path in @('build/NativeRoleFeatures.json', 'build/NativeRoles.ps1', 'build/Build-NativeRoles.ps1')) {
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
    foreach ($path in @('build/NativeRoles.ps1', 'build/Build-NativeRoles.ps1', 'build/NativeRoleFeatures.json', 'src/OpenBlade.NativeCustody/**')) {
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

    Write-Host 'Native role build contracts passed (reviewed list, clean source, notices, image records, reproduction, CI paths).'
}
finally {
    # This exact test-owned directory is always under the OS temporary root.
    $resolvedTestRoot = [IO.Path]::GetFullPath($testRoot)
    $temporaryPrefix = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\') + '\'
    if (-not $resolvedTestRoot.StartsWith($temporaryPrefix, [StringComparison]::OrdinalIgnoreCase)) { throw 'Unsafe native role test cleanup path.' }
    Remove-Item -LiteralPath $testRoot -Recurse -Force
}
