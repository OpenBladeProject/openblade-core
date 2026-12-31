[CmdletBinding()]
param()

Set-StrictMode -Version 3.0
$ErrorActionPreference = 'Stop'
$repository = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
. (Join-Path $repository 'build/NativePackage.ps1')
. (Join-Path $repository 'build/CiBuildScope.ps1')

function Assert-Throws([scriptblock]$Action, [string]$Pattern) {
    $caught = $null
    try { & $Action | Out-Null } catch { $caught = $_.Exception.Message }
    if (-not $caught -or $caught -notlike $Pattern) { throw "Expected '$Pattern', got '$caught'." }
}

function Assert-True([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

function Assert-Same([object[]]$Actual, [object[]]$Expected, [string]$Message) {
    if (($Actual -join "`n") -cne ($Expected -join "`n")) { throw "$Message`nExpected:`n$($Expected -join "`n")`nActual:`n$($Actual -join "`n")" }
}

function Write-Fixture([string]$Path, [string]$Text) {
    [void][IO.Directory]::CreateDirectory((Split-Path -Parent $Path))
    [IO.File]::WriteAllText($Path, $Text)
}

$testRoot = Join-Path ([IO.Path]::GetTempPath()) ('openblade-native-package-' + [guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($testRoot)
$savedEnvironment = Get-OpenBladeProcessEnvironment
try {
    & {
        $repo = Join-Path $testRoot 'repository'
        $parent = Join-Path $testRoot 'packages'
        [void][IO.Directory]::CreateDirectory($parent)
        # The fixture lies below the real user folder, which the script refuses.
        $env:USERPROFILE = Join-Path $testRoot 'user'
        Write-Fixture (Join-Path $repo '.gitignore') ([IO.File]::ReadAllText((Join-Path $repository '.gitignore')))
        Write-Fixture (Join-Path $repo 'src\OpenBlade.Tray\OpenBlade.Tray.csproj') ''
        Write-Fixture (Join-Path $repo 'build\installer\OpenBlade.Installer.wixproj') ''
        Write-Fixture (Join-Path $repo 'tools\firmware\.gitignore') "__pycache__/`n"
        Write-Fixture (Join-Path $repo 'Directory.Build.props') ('<Project><PropertyGroup><OpenBladeVersion>1.2.3</OpenBladeVersion>' +
            '<OpenBladeMinimumDotNetRuntimeVersion>10.0.12</OpenBladeMinimumDotNetRuntimeVersion></PropertyGroup></Project>')
        $commit = {
            & git -C $repo add --all
            & git -C $repo -c user.name=OpenBlade -c user.email=openblade@example.invalid -c commit.gpgsign=false commit --quiet -m 'test: fixture'
            if ($LASTEXITCODE -ne 0) { throw 'The fixture repository could not be committed.' }
        }
        & git init --quiet $repo
        & git -C $repo config core.autocrlf false
        Write-Fixture (Join-Path $repo '.git\info\exclude') ".trail/`n.claude/`n"
        & $commit
        $fixture = @{ Revision = & git -C $repo rev-parse HEAD }
        $version = '65535.1.2.3'
        $thumbprint = 'AB' * 20
        $signTool = Join-Path $testRoot 'signtool.cmd'
        Write-Fixture $signTool '@exit 1'
        $broker = 'OpenBlade.DeploymentBroker'

        # The builds below have suites of their own. Here they only leave inert files.
        function Copy-OpenBladeVcRedist {
            param([string]$SourcePath, [string]$DestinationDirectory)
            $steps.Add("prerequisite VC_redist '$SourcePath'")
            Write-Fixture (Join-Path $DestinationDirectory 'VC_redist.x64.exe') 'vc'
        }
        function Copy-OpenBladeDotNetRuntime {
            param([string]$SourcePath, [string]$DestinationDirectory)
            $steps.Add("prerequisite .NET '$SourcePath'")
        }
        function Copy-OpenBladePawnIoPrerequisite {
            param([string]$SourcePath, [string]$DestinationDirectory)
            $steps.Add("prerequisite PawnIO '$SourcePath'")
            Write-Fixture (Join-Path $DestinationDirectory 'PawnIO_setup.exe') 'pawnio'
        }
        function Add-CpuTemperatureLicensePayload {
            param([string]$Repository, [string]$Payload)
            Write-Fixture (Join-Path $Payload 'licenses\source.zip') 'licence'
        }
        function Get-WindowsAppRuntimeVersionFromAssets {
            param([string]$AssetsPath)
            Assert-True ($AssetsPath -ceq (Join-Path $repo 'src\OpenBlade.Tray\obj\fixtures.Fixtures.l\project.assets.json')) 'The Tray assets must be those of the LocalDev build.'
            '2.0'
        }
        function Add-WindowsAppRuntimeNotificationResource {
            param([string]$Payload, [string]$RuntimeVersion)
            Write-Fixture (Join-Path $Payload 'Microsoft.WindowsAppRuntime.Insights.Resource.dll') $RuntimeVersion
        }
        # The fixture files have no version resource.
        function Get-OpenBladeProductVersion {
            param([string]$Path)
            $checkedVersions.Add($Path.Substring($Path.IndexOf('\bundle\') + 8))
            if ($case.ContainsKey('OtherVersion') -and $Path.EndsWith($case.OtherVersion)) { '65535.1.2.4+other' }
            elseif ($Path.EndsWith('openblade_ffi.dll')) { $fixture.LibraryText } else { $fixture.ProgramText }
        }
        # The script always asks for LocalDev. A case may stand for the package of another channel.
        $resolveIdentity = ${function:Resolve-OpenBladeBuildIdentity}
        function Resolve-OpenBladeBuildIdentity {
            param([string]$BaseVersion, [string]$Channel, [string]$LocalDevVersion, [string]$SourceRevision)
            Assert-True ($Channel -ceq 'LocalDev') 'No other channel has a native package yet.'
            if (-not $case.ContainsKey('Channel')) { return & $resolveIdentity @PSBoundParameters }
            & $resolveIdentity -BaseVersion $BaseVersion -Channel $case.Channel -BuildRevision $case.Number -SourceRevision $SourceRevision
        }
        $removeWork = ${function:Remove-ValidatedPublishPath}
        function Remove-ValidatedPublishPath {
            param([string]$Path, [string]$PermittedRoot)
            $removed.Add("$Path in $PermittedRoot")
            & $removeWork @PSBoundParameters
        }
        function Assert-ServicePublishPayload { param([string]$Payload) $steps.Add('check payload') }
        function Assert-ProductionBundleFootprint { param([string]$Bundle) $steps.Add('check footprint') }
        function Build-OpenBladeNativePayload {
            param([string]$Repository, [string]$Output, [psobject]$BuildIdentity)
            $steps.Add("build openblade_ffi.dll $($BuildIdentity.Version)")
            foreach ($name in @('openblade_ffi.dll', 'OpenBlade.Native.provenance.json', 'OpenBlade.Native.NOTICE.txt')) { Write-Fixture (Join-Path $Output $name) $name }
            if ($case.ContainsKey('OnLibrary')) { & $case.OnLibrary }
        }
        function Update-OpenBladeNativePayloadHash {
            param([string]$Payload)
            Assert-True ([IO.File]::ReadAllText((Join-Path $Payload 'openblade_ffi.dll')).EndsWith($thumbprint)) 'The library hash must be taken after signing.'
            $steps.Add('record openblade_ffi.dll')
        }
        function Assert-OpenBladeNativePayload {
            param([string]$Payload, [string]$Repository, [psobject]$BuildIdentity, [string]$ExpectedUnsignedSha256, [switch]$RequireSignature)
            Assert-True ($ExpectedUnsignedSha256 -ceq (Get-OpenBladeLowerSha256 $unsignedLibrary)) 'The unsigned library hash must come from the build.'
            $steps.Add("check openblade_ffi.dll signed=$RequireSignature")
        }
        function New-OpenBladeNativeRolePackage {
            param([string]$Repository, [string]$Output, [string]$BuildChannel, [int]$BuildRevision)
            $expected = if ($case.ContainsKey('Channel')) { "$($case.Channel) $($case.Number)" } else { 'LocalDev 0' }
            Assert-True ("$BuildChannel $BuildRevision" -ceq $expected) 'The roles must be built for the channel of the package.'
            $steps.Add('build roles')
            # A role build that fails leaves its work folder beside the output.
            Write-Fixture "$Output.work-12345678\left.txt" ''
            $roles = @(foreach ($role in $case.Roles) {
                    Write-Fixture (Join-Path $Output "$role.exe") "image of $role"
                    [ordered]@{ role = $role; binary = $role; features = @('one'); capabilities = @('two'); unsignedSha256 = Get-OpenBladeLowerSha256 (Join-Path $Output "$role.exe") }
                })
            foreach ($name in @('NOTICE.txt', 'source.zip', 'crates.zip')) { Write-Fixture (Join-Path $Output "OpenBlade.NativeRoles.$name") $name }
            Write-Fixture (Join-Path $Output 'OpenBlade.NativeRoles.provenance.json') (ConvertTo-Json -Depth 5 -InputObject ([ordered]@{
                        productVersion = 'stated'; sourceRevision = & git -C $Repository rev-parse HEAD; buildNonce = 'nonce'; compiler = @('rustc'); roles = $roles }))
            if ($case.ContainsKey('OnRoles')) { & $case.OnRoles $Output }
        }
        function Invoke-OpenBladeNativeRoleReader {
            param([string]$Repository, [string]$Images, [string]$Revision, [string]$PackageSource)
            $steps.Add('read signed roles')
            foreach ($role in $case.Roles) { Write-Fixture (Join-Path $Images "$role.record") 'record' }
        }
        function Assert-OpenBladeNativeRoleImage {
            param([psobject]$Role, [string]$Images, [string]$Revision, [string]$Nonce, [string]$ProductVersion, [string]$Compiler, [string[]]$PrivatePath)
            Assert-True ($Revision -ceq $fixture.Revision -and $Nonce -ceq 'nonce' -and $ProductVersion -ceq 'stated' -and $Compiler -ceq 'rustc' -and
                ($PrivatePath -join '|') -ceq "$repo|$env:USERPROFILE") 'A signed role must be checked against its own provenance.'
            $steps.Add("check signed $($Role.role)")
        }
        function Get-AuthenticodeSignature {
            param([string]$LiteralPath)
            $text = [IO.File]::ReadAllText($LiteralPath)
            $found = [regex]::Match($text, ' signed by (?<signer>[0-9A-F]{40})\z')
            [pscustomobject]@{
                Status = if ($found.Success -and -not $case.ContainsKey('BadSignature')) { 'Valid' } else { 'NotSigned' }
                SignerCertificate = [pscustomobject]@{ Thumbprint = if ($case.ContainsKey('OtherSigner')) { 'CD' * 20 } else { $found.Groups['signer'].Value } }
            }
        }
        function Invoke-FixtureSignTool {
            $global:LASTEXITCODE = if ($case.ContainsKey('SignExit')) { $case.SignExit } else { 0 }
            Assert-Same $args[0..8] @('sign', '/sha1', $thumbprint, '/fd', 'SHA256', '/tr', 'http://timestamp.digicert.com', '/td', 'SHA256') 'The signing command changed.'
            $file = $args[9]
            Assert-True (-not [IO.File]::ReadAllText($file).Contains(' signed by ')) "$file must be signed once."
            $steps.Add('sign ' + $file.Substring($file.IndexOf('\np-') + 13))
            [IO.File]::AppendAllText($file, " signed by $thumbprint")
        }
        # Every external command arrives here: the publishes, WiX, the inventory tool and the manifest signer.
        function dotnet {
            $global:LASTEXITCODE = 0
            $line = $args -join ' '
            if ($args -ccontains '--configuration') { $commands.Add(@($args)) }
            $output = if ($args -ccontains '--output') { $args[[Array]::IndexOf($args, '--output') + 1] } else { $null }
            $name = [IO.Path]::GetFileNameWithoutExtension([string]$args[1])
            switch -Regex ($line) {
                '^publish ' {
                    $localDev = $args -ccontains '--property:OpenBladeLocalDevDeployment=true'
                    $steps.Add("publish $name localDev=$localDev")
                    $publishes.Add([pscustomobject]@{ Name = $name; Project = $args[1]; Arguments = @($args) })
                    # Assemblies of the ordinary and the LocalDev build differ, as the real ones do.
                    Write-Fixture (Join-Path $output 'OpenBlade.Contracts.dll') "contracts localDev=$localDev"
                    foreach ($extension in @('exe', 'dll', 'deps.json', 'runtimeconfig.json')) { Write-Fixture (Join-Path $output "$name.$extension") "$name $extension" }
                    switch ($name) {
                        { $_ -in @('OpenBlade.Service', 'OpenBlade.FanStop.Guardian') } {
                            # The package readers are in every build of the Service.
                            Write-Fixture (Join-Path $output 'OpenBlade.NativePackages.dll') "readers localDev=$localDev"
                        }
                        { $_ -in @('OpenBlade.Service', 'OpenBlade.FanStop.Guardian') -and $localDev } {
                            foreach ($file in @('OpenBlade.Deployment.dll', "$broker.dll", "$broker.exe", "$broker.deps.json", "$broker.runtimeconfig.json")) { Write-Fixture (Join-Path $output $file) $file }
                        }
                        'OpenBlade.Tray' { Write-Fixture (Join-Path $output 'zh-CN\OpenBlade.Tray.Core.resources.dll') 'chinese' }
                        'OpenBlade.CpuTemperature' { Write-Fixture (Join-Path $output 'LibreHardwareMonitorLib.dll') 'sensor' }
                        'OpenBlade.Setup' {
                            Assert-True ($args -ccontains '--property:OpenBladeNativeStatusIntegration=true') 'Setup must be able to install a native epoch.'
                            Get-ChildItem -LiteralPath $output | Where-Object { $_.Name -cne 'OpenBlade.Setup.exe' } | Remove-Item
                            Write-Fixture (Join-Path $output "$broker.runtimeconfig.json") ''
                        }
                    }
                    if ($case.ContainsKey('OnPublish')) { & $case.OnPublish $name $localDev $output }
                }
                '^build .*Installer\.wixproj ' {
                    $steps.Add('build installer')
                    $installerArguments.AddRange([string[]]$args)
                    $signed = if (($args -ccontains '--property:SignOutput=true') -ne $case.ContainsKey('OtherInstallerSignature')) { " signed by $thumbprint" }
                    if (-not $case.ContainsKey('NoInstaller')) { Write-Fixture (Join-Path $output 'OpenBlade-Setup.exe') "installer$signed" }
                    if ($case.ContainsKey('OnInstaller')) { & $case.OnInstaller (Join-Path (Split-Path -Parent $output) 'bundle') }
                }
                '^build .*NativeInventory\.Tool\.csproj ' { $steps.Add('build tool') }
                'NativeInventory\.Tool\.dll write ' {
                    Assert-Same $args[4..5] @($fixture.Revision, $fixture.Version) 'The inventory must name this build.'
                    $steps.Add("write inventory for $(@(Get-ChildItem -LiteralPath $args[2]).Name -join ' ')")
                    foreach ($image in @(Get-ChildItem -LiteralPath $args[2])) { Write-Fixture (Join-Path $args[3] "payload\native\$($image.Name)") ([IO.File]::ReadAllText($image.FullName)) }
                    Write-Fixture (Join-Path $args[3] 'payload\native\inventory.bin') 'inventory'
                    if (-not $case.ContainsKey('WriteExit')) {
                        ConvertTo-Json -InputObject @(Get-ChildItem -LiteralPath (Join-Path $args[3] 'payload\native') | ForEach-Object {
                                [ordered]@{ path = "payload\native\$($_.Name)"; size = $_.Length; sha256 = Get-OpenBladeLowerSha256 $_.FullName } })
                    }
                }
                'NativeInventory\.Tool\.dll verify ' {
                    Assert-Same $args[4..5] @($fixture.Revision, $fixture.Version) 'The check must name this build.'
                    $steps.Add('verify installer')
                    $result = [ordered]@{
                        size = (Get-Item -LiteralPath $args[2]).Length; sha256 = Get-OpenBladeLowerSha256 $args[2]; files = 7
                        roles = @(Get-ChildItem -LiteralPath (Join-Path $args[3] 'payload\native') -Filter '*.exe' | ForEach-Object {
                                [ordered]@{ path = "payload\native\$($_.Name)"; size = $_.Length; sha256 = Get-OpenBladeLowerSha256 $_.FullName } })
                        limits = @([ordered]@{ name = 'cabinet bytes'; actual = 5; maximum = 9 })
                    }
                    if ($case.ContainsKey('OnVerify')) { & $case.OnVerify $result }
                    ConvertTo-Json -InputObject $result -Depth 5
                }
                '^run ' {
                    $separator = [Array]::IndexOf($args, '--')
                    Assert-Same $args[0..2] @('run', '--project', "$repo\build\tools\OpenBlade.LocalDevDeployment.Tool\OpenBlade.LocalDevDeployment.Tool.csproj") 'Another tool stages the package.'
                    foreach ($option in @('--property:DebugType=None', '--property:DebugSymbols=false')) {
                        if ($args[0..$separator] -cnotcontains $option) { throw "The staging tool must build the shared assemblies as a release does, with $option." }
                    }
                    Assert-Same $args[($separator + 1)..($args.Count - 1)] @('stage', '--installer', $fixture.Installer, '--version', $version,
                        '--source-revision', $fixture.Revision, '--key-name', 'fixture-key') 'The staging command changed.'
                    Assert-Same (& $packageFiles (Split-Path -Leaf (Split-Path -Parent $fixture.Installer))) $expectedFiles 'Only a complete package may be staged.'
                    $steps.Add('sign and stage manifest')
                    if ($case.ContainsKey('OnStage')) { & $case.OnStage }
                }
            }
            if ($case.ContainsKey('Exit') -and $line -like $case.Exit) { $global:LASTEXITCODE = 7 }
        }

        $environmentText = { @([Environment]::GetEnvironmentVariables('Process').GetEnumerator() | ForEach-Object { "$($_.Key)=$($_.Value)" } | Sort-Object) -join "`n" }
        $before = & $environmentText
        $location = (Get-Location).Path
        $artifacts = Join-Path $repo 'artifacts'
        $unsignedLibrary = Join-Path $testRoot 'openblade_ffi.dll'
        Write-Fixture $unsignedLibrary 'openblade_ffi.dll'
        $steps = [Collections.Generic.List[string]]::new()
        $publishes = [Collections.Generic.List[object]]::new()
        $installerArguments = [Collections.Generic.List[string]]::new()
        $commands = [Collections.Generic.List[object]]::new()
        $checkedVersions = [Collections.Generic.List[string]]::new()
        $removed = [Collections.Generic.List[string]]::new()
        $build = {
            param([string]$Name, [hashtable]$Extra = @{})
            foreach ($list in @($steps, $publishes, $installerArguments, $commands, $checkedVersions, $removed)) { $list.Clear() }
            $fixture.Version = if ($case.ContainsKey('Version')) { $case.Version } else { $version }
            foreach ($text in @('ProgramText', 'LibraryText')) { $fixture[$text] = if ($case.ContainsKey($text)) { $case[$text] } else { "$version+$($fixture.Revision)" } }
            $fixture.Installer = Join-Path $parent "$Name\OpenBlade-Setup.exe"
            $request = @{ Repository = $repo; Output = (Join-Path $parent $Name); LocalDevVersion = $version }
            foreach ($key in $Extra.Keys) { $request[$key] = $Extra[$key] }
            New-OpenBladeNativePackage @request
        }
        $assertClean = {
            Assert-True (@(Get-ChildItem -LiteralPath $artifacts -Force -ErrorAction SilentlyContinue).Count -eq 0) 'The work folder must be removed.'
            Assert-True ((& $environmentText) -ceq $before) 'The environment must be restored.'
            Assert-True ((Get-Location).Path -ceq $location) 'The location must be restored.'
        }
        $packageFiles = { param([string]$Name) @(Get-ChildItem -LiteralPath (Join-Path $parent $Name) | ForEach-Object { $_.Name } | Sort-Object) }
        $expectedFiles = @('OpenBlade.NativePackage.provenance.json', 'OpenBlade.NativeRoles.crates.zip', 'OpenBlade.NativeRoles.NOTICE.txt',
            'OpenBlade.NativeRoles.provenance.json', 'OpenBlade.NativeRoles.source.zip', 'OpenBlade-Setup.exe') | Sort-Object

        # An unsigned package runs these steps, in this order, and no signer.
        $case = @{ Roles = @('service', 'agent') }
        & $build 'unsigned' @{ VcRedistPath = 'vc'; DotNetRuntimePath = 'net'; PawnIoInstallerPath = 'pawn' }
        $managed = @('publish OpenBlade.Service localDev=True', 'publish OpenBlade.FanStop.Guardian localDev=True',
            'publish OpenBlade.SessionAgent localDev=True', 'publish OpenBlade.Tray localDev=True', 'publish OpenBlade.CpuTemperature localDev=True',
            'publish OpenBlade.Service localDev=False', "prerequisite PawnIO 'pawn'", 'publish OpenBlade.Setup localDev=True',
            'publish OpenBlade.Installer.UI localDev=True', 'check payload', 'check footprint')
        Assert-Same $steps (@("prerequisite VC_redist 'vc'", "prerequisite .NET 'net'", "build openblade_ffi.dll $version") + $managed + @(
                'check openblade_ffi.dll signed=False', 'build roles', 'build tool', 'write inventory for agent.exe service.exe',
                'build installer', 'verify installer')) 'The unsigned steps changed.'
        & $assertClean
        Assert-True ($removed.Count -eq 1 -and $removed[0] -clike "$artifacts\np-???????? in $artifacts") 'Only the work folder may be removed, by the function that checks its path.'
        Assert-Same @($checkedVersions | Sort-Object) @(@(@('CpuTemperature', 'FanStop.Guardian', 'Service', 'SessionAgent', 'Tray') | ForEach-Object { "payload\OpenBlade.$_.dll"; "payload\OpenBlade.$_.exe" }
            @('Contracts', 'Deployment', 'DeploymentBroker', 'NativePackages') | ForEach-Object { "payload\OpenBlade.$_.dll" }
            'OpenBlade.Setup.exe', 'payload\openblade_ffi.dll', 'payload\zh-CN\OpenBlade.Tray.Core.resources.dll') | Sort-Object) 'The version of every OpenBlade program file must be checked.'
        Assert-Same (& $packageFiles 'unsigned') $expectedFiles 'The package files changed.'
        Assert-Same @(Get-ChildItem -LiteralPath $parent | ForEach-Object { $_.Name }) @('unsigned') 'Only the package may appear beside other packages.'
        $provenance = Get-Content -LiteralPath (Join-Path $parent 'unsigned\OpenBlade.NativePackage.provenance.json') -Raw | ConvertFrom-Json
        Assert-True ($provenance.version -ceq $version -and $provenance.sourceRevision -ceq $fixture.Revision -and $provenance.channel -ceq 'LocalDev' -and
            $null -eq $provenance.imageSigner -and $provenance.manifestSigner -ceq 'None' -and $provenance.comparedFiles -eq 7 -and
            $provenance.readerLimits[0].name -ceq 'cabinet bytes' -and $provenance.readerLimits[0].actual -eq 5) 'The package provenance is incomplete.'
        Assert-Same @($provenance.roles | ForEach-Object { "$($_.role) $($_.sha256 -ceq $_.unsignedSha256)" }) @('service True', 'agent True') 'The unsigned role hashes must match.'
        Assert-Same @($provenance.files | ForEach-Object { "$($_.name) $($_.sha256)" }) @($expectedFiles | Where-Object { $_ -cne 'OpenBlade.NativePackage.provenance.json' } | ForEach-Object {
                "$_ $(Get-OpenBladeLowerSha256 (Join-Path $parent "unsigned\$_"))" }) 'The package provenance must name every other file.'

        # The options are those of Publish.ps1, so the managed app is the one that ships. ManagedBuild.Tests.ps1
        # has the common ones; here are those that only one of the two scripts gives. The debug options are
        # those of ManagedBuild.ps1, for the tools that build the same assemblies.
        $publishSource = [IO.File]::ReadAllText((Join-Path $repository 'build/Publish.ps1'))
        $packageSource = @('NativePackage', 'NativeBundle' | ForEach-Object { [IO.File]::ReadAllText((Join-Path $repository "build/$_.ps1")) }) -join "`n"
        $propertiesOf = { param([string]$Source) @([regex]::Matches($Source.ToLowerInvariant(), '--property:[a-z]+=[^''"\s]+') | ForEach-Object { $_.Value.Replace('$($signer.', '$(') } | Sort-Object -Unique) }
        $published = & $propertiesOf $publishSource
        $packaged = & $propertiesOf $packageSource
        Assert-Same @($packaged | Where-Object { $_ -cnotin $published }) @(
            '--property:debugsymbols=false', '--property:debugtype=none',
            '--property:openbladebundle=$bundle', '--property:openbladeembeddotnetruntime=no', '--property:openbladeinstallerui=$installerui',
            '--property:openbladenativestatusintegration=true', '--property:openbladeprerequisites=$prerequisites',
            '--property:openbladesigningthumbprint=$(thumbprint)', '--property:openbladesigntool=$(signtool)', '--property:openbladetimestampurl=$(timestampurl)',
            '--property:openbladeversion=$version', '--property:signoutput=false'
        ) 'The package uses an option that Publish.ps1 does not.'
        Assert-Same @($published | Where-Object { $_ -cnotin $packaged }) @(
            '--property:baseintermediateoutputpath=$stagingupgradeprobeobj', '--property:msbuildprojectextensionspath=$stagingupgradeprobeobj',
            '--property:openbladebundle=$stagingbundle', '--property:openbladecpuvoltagevalidation=true', '--property:openbladeembeddotnetruntime=$embeddotnetruntime',
            '--property:openbladeinstallerui=$staginginstallerui',
            '--property:openbladeprerequisites=$stagingprerequisites', '--property:openbladesigningthumbprint=$signingthumbprint',
            '--property:openbladesigntool=$resolvedsigntool', '--property:openbladethermalexternaldriftvalidation=true',
            '--property:openbladetimestampurl=$timestampurl', '--property:openbladeversion=$($buildidentity.bundleversion)',
            '--property:openbladeversion=$upgradeprobeversion', '--property:sourcerevision=$sourcerevision'
        ) 'Publish.ps1 has an option that the package does not use.'
        $projects = @([regex]::Matches($publishSource, "Invoke-CheckedPublish \(Join-Path .repository '(?<project>[^']+)'\)") | ForEach-Object { $_.Groups['project'].Value })
        Assert-Same @($publishes.Project | ForEach-Object { $_.Substring($repo.Length + 1) } | Where-Object { $_ -notlike 'build\installer\*' } | Sort-Object -Unique) `
            @($projects | Where-Object { $_ -notlike '*Capture*' } | Sort-Object -Unique) 'Publish.ps1 builds other programs.'
        Assert-True ($publishSource -match '(?s)sign `\s+/sha1 \$SigningThumbprint `\s+/fd SHA256 `\s+/tr \$TimestampUrl `\s+/td SHA256 `\s+\$Path') 'Publish.ps1 signs with other options.'
        foreach ($publish in $publishes | Where-Object { $_.Name -cne 'OpenBlade.Installer.UI' }) {
            $selfContained = if ($publish.Name -ceq 'OpenBlade.Setup') { 'true' } else { 'false' }
            Assert-True ($publish.Arguments[[Array]::IndexOf($publish.Arguments, '--self-contained') + 1] -ceq $selfContained) "$($publish.Name) has the wrong runtime."
        }
        foreach ($property in @('OpenBladeEmbedDotNetRuntime=no', "OpenBladeVersion=$version")) {
            Assert-True ($installerArguments.Contains("--property:$property")) "The installer needs $property."
        }
        $signingOff = @('SignOutput=false', 'OpenBladeSigningThumbprint=', 'OpenBladeSignTool=', 'OpenBladeTimestampUrl=')
        # Every switch of the product build is given in every command, so that none comes from the environment.
        $switches = @(@('Directory.Build.props') + @('src', 'build\installer', 'build\tools' | ForEach-Object { & git -C $repository ls-files -- "$_/*.csproj" "$_/*.props" "$_/*.targets" "$_/*.wixproj" }) | ForEach-Object {
                [regex]::Matches([IO.File]::ReadAllText((Join-Path $repository $_)), "'\$\((?<name>OpenBlade[A-Za-z]+)\)' == 'true'") } | ForEach-Object { $_.Groups['name'].Value } | Sort-Object -Unique)
        # The library build sets this one where the package has a native library at all.
        $switches = @($switches | Where-Object { $_ -cne 'OpenBladeNativeDevelopmentBuild' })
        Assert-True ($switches.Count -gt 5) 'The product build switches were not found.'
        $assertPinned = {
            param([int]$Count, [string[]]$Signing)
            Assert-True ($commands.Count -eq $Count) "Every build must be checked, but $($commands.Count) were."
            foreach ($command in $commands) {
                $name = [IO.Path]::GetFileNameWithoutExtension([string]($command | Where-Object { $_ -like '*proj' }))
                foreach ($switch in $switches) {
                    $on = ($switch -ceq 'OpenBladeLocalDevDeployment' -and $command -ccontains '--property:OpenBladeLocalDevDeployment=true') -or
                        ($switch -ceq 'OpenBladeNativeStatusIntegration' -and $name -ceq 'OpenBlade.Setup')
                    Assert-Same @($command | Where-Object { $_ -like "--property:$switch=*" }) @("--property:$switch=$(if ($on) { 'true' } else { 'false' })") "$name must be given $switch."
                }
                $expected = if ($name -ceq 'OpenBlade.Installer') { $Signing } else { $signingOff }
                Assert-Same @($command | Where-Object { $_ -match '\A--property:(SignOutput|OpenBladeSign|OpenBladeTimestamp)' }) @($expected | ForEach-Object { "--property:$_" }) "$name must be given its signing properties."
            }
        }
        & $assertPinned 10 $signingOff

        # The managed programs have the version that Publish.ps1 gives them in each channel, and the inventory
        # tool gets one that it can read. The package itself stays LocalDev only: no parameter selects a channel.
        Assert-True (-not (Get-Command New-OpenBladeNativePackage).Parameters.ContainsKey('BuildChannel')) 'A release package needs the release signer first.'
        $short = $fixture.Revision.Substring(0, 8)
        foreach ($channel in @(
            @{ Channel = 'Stable'; Number = 0; Version = '1.2.3'; ProgramText = "1.2.3+$($fixture.Revision)"; LibraryText = '1.2.3' },
            @{ Channel = 'Nightly'; Number = 7; Version = '1.2.3.7'; ProgramText = "1.2.3-nightly.7+$short"; LibraryText = "1.2.3-nightly.7+$short" }
        )) {
            $case = $channel + @{ Roles = @('service', 'agent') }
            & $build $channel.Channel
            $identity = & $resolveIdentity -BaseVersion '1.2.3' -Channel $channel.Channel -BuildRevision $channel.Number -SourceRevision $fixture.Revision
            foreach ($publish in $publishes | Where-Object { $_.Name -cne 'OpenBlade.Installer.UI' }) {
                $library = @($publish.Arguments | Where-Object { $_ -like '--property:OpenBladeNativePayloadDirectory=*' })[0].Split('=')[1]
                $common = @(Get-OpenBladeManagedProgramArguments -BuildIdentity $identity -NativePayload $library)
                Assert-Same @($publish.Arguments | Where-Object { $_ -in $common }) $common "The $($channel.Channel) $($publish.Name) differs from the one of Publish.ps1."
                Assert-True (@($publish.Arguments | Where-Object { $_ -match 'Version=' }).Count -eq @($common | Where-Object { $_ -match 'Version=' }).Count) "The $($channel.Channel) $($publish.Name) gets another version."
            }
            Assert-True ($installerArguments.Contains("--property:OpenBladeVersion=$($channel.Version)")) "The $($channel.Channel) installer needs its numeric version."
            $provenance = Get-Content -LiteralPath (Join-Path $parent "$($channel.Channel)\OpenBlade.NativePackage.provenance.json") -Raw | ConvertFrom-Json
            Assert-True ($provenance.channel -ceq $channel.Channel -and $provenance.sourceRevision -ceq $fixture.Revision) "The $($channel.Channel) provenance must name its source."
            foreach ($wrong in @(@{ ProgramText = '1.2.3' }, @{ LibraryText = "1.2.3+$($fixture.Revision)" })) {
                $case = $channel + @{ Roles = @('service', 'agent') }
                foreach ($key in $wrong.Keys) { $case[$key] = $wrong[$key] }
                Assert-Throws { & $build 'refused' } '*has version*instead of*'
            }
            & $assertClean
        }

        # With a certificate, the images are final before the inventory and the manifest exist.
        Set-Alias -Name $signTool -Value Invoke-FixtureSignTool
        $case = @{ Roles = @('service', 'agent') }
        & $build 'signed' @{ ImageSignerThumbprint = $thumbprint; SignTool = $signTool; ManifestSigner = 'LocalDev'; TpmKeyName = 'fixture-key' }
        $programs = @('CpuTemperature', 'FanStop.Guardian', 'Service', 'SessionAgent', 'Tray') | ForEach-Object { "OpenBlade.$_.dll"; "OpenBlade.$_.exe" }
        $signedFiles = @('LibreHardwareMonitorLib.dll', 'OpenBlade.Contracts.dll', 'OpenBlade.Deployment.dll', 'OpenBlade.NativePackages.dll', "$broker.dll", 'zh-CN\OpenBlade.Tray.Core.resources.dll') + $programs
        Assert-Same @($steps | Where-Object { $_ -like 'sign bundle*' } | Sort-Object) @(@('sign bundle\OpenBlade.Setup.exe') + @($signedFiles | ForEach-Object { "sign bundle\payload\$_" }) | Sort-Object) `
            'The signer must reach every OpenBlade program file and no other.'
        Assert-Same @($steps | Where-Object { $_ -notlike 'sign bundle*' }) (@("prerequisite VC_redist ''", "prerequisite .NET ''", "build openblade_ffi.dll $version",
                'sign ffi\openblade_ffi.dll', 'record openblade_ffi.dll') + @($managed | ForEach-Object { $_.Replace("'pawn'", "''") }) + @(
                'sign installer-ui\OpenBlade.Installer.UI.exe', 'check openblade_ffi.dll signed=True', 'build roles', 'sign images\service.exe', 'sign images\agent.exe',
                'read signed roles', 'check signed service', 'check signed agent', 'build tool', 'write inventory for agent.exe service.exe', 'build installer',
                'verify installer', 'sign and stage manifest')) 'The signed steps changed.'
        & $assertClean
        $provenance = Get-Content -LiteralPath (Join-Path $parent 'signed\OpenBlade.NativePackage.provenance.json') -Raw | ConvertFrom-Json
        Assert-True ($provenance.imageSigner -ceq $thumbprint.ToLowerInvariant() -and $provenance.manifestSigner -ceq 'LocalDev') 'The provenance must name the signers.'
        Assert-Same @($provenance.roles | ForEach-Object { "$($_.role) $($_.sha256 -ceq $_.unsignedSha256)" }) @('service False', 'agent False') 'Both hashes of a signed role must be recorded.'
        & $assertPinned 11 @('SignOutput=true', "OpenBladeSigningThumbprint=$thumbprint", "OpenBladeSignTool=$signTool", 'OpenBladeTimestampUrl=http://timestamp.digicert.com')

        # The script follows the role list; the inventory tool decides which roles the readers admit.
        $case = @{ Roles = @('service', 'agent', 'guardian') }
        & $build 'three'
        $provenance = Get-Content -LiteralPath (Join-Path $parent 'three\OpenBlade.NativePackage.provenance.json') -Raw | ConvertFrom-Json
        Assert-Same $provenance.roles.role @('service', 'agent', 'guardian') 'A third role must need no change of the script.'

        # Requests that are refused before anything is built.
        $props = Join-Path $repo 'Directory.Build.props'
        $propsText = [IO.File]::ReadAllText($props)
        $signing = @{ ImageSignerThumbprint = $thumbprint; SignTool = $signTool }
        $away = Join-Path $testRoot 'away'
        [void][IO.Directory]::CreateDirectory($away)
        $held = @{}
        $case = @{ Roles = @('service', 'agent') }
        foreach ($refusal in @(
            @{ Expected = 'No Stable signing policy is configured.'; Extra = @{ ManifestSigner = 'Stable' } },
            @{ Expected = '*-TpmKeyName together*'; Extra = @{ ManifestSigner = 'LocalDev' } },
            @{ Expected = '*-TpmKeyName together*'; Extra = @{ ManifestSigner = 'LocalDev'; TpmKeyName = ' ' } },
            @{ Expected = '*-TpmKeyName together*'; Extra = @{ TpmKeyName = 'fixture-key' } },
            @{ Expected = '*-ImageSignerThumbprint together*'; Extra = @{ SignTool = $signTool } },
            @{ Expected = '*40 hexadecimal digits*'; Extra = @{ ImageSignerThumbprint = 'AB'; SignTool = $signTool } },
            @{ Expected = 'SignTool is missing*'; Extra = @{ ImageSignerThumbprint = $thumbprint; SignTool = (Join-Path $testRoot 'none.exe') } },
            @{ Expected = '*ManifestSigner*'; Extra = @{ ManifestSigner = 'Release' } },
            @{ Expected = '*absolute path*'; Extra = @{ Output = 'package' } },
            @{ Expected = '*already exists*'; Extra = @{ Output = (Join-Path $parent 'unsigned\') } },
            @{ Expected = '*will hold the output does not exist*'; Extra = @{ Output = (Join-Path $parent 'none\package') } },
            @{ Expected = '*volume of the checkout*'; Extra = @{ Repository = '\\server\share\checkout' } },
            @{ Expected = '*reserved 65535*'; Extra = @{ LocalDevVersion = '1.2.3' } },
            @{ Expected = '*outside your user folder*'; Before = { $env:USERPROFILE = $testRoot }; After = { $env:USERPROFILE = Join-Path $testRoot 'user' } },
            @{ Expected = '*every change*'; Before = { [IO.File]::WriteAllText((Join-Path $repo 'late.txt'), '') }; After = { Remove-Item -LiteralPath (Join-Path $repo 'late.txt') } },
            @{ Expected = '*Git ignores files that a build could read*OpenBlade.Tray.csproj.user'
                Before = { Write-Fixture (Join-Path $repo 'src\OpenBlade.Tray\OpenBlade.Tray.csproj.user') '' }; After = { Remove-Item -LiteralPath (Join-Path $repo 'src\OpenBlade.Tray\OpenBlade.Tray.csproj.user') } },
            @{ Expected = '*artifacts folder must not be a link*'
                Before = { Remove-Item -LiteralPath $artifacts; [void](New-Item -ItemType Junction -Path $artifacts -Target $away) }; After = { [IO.Directory]::Delete($artifacts) } },
            @{ Expected = '*could not be locked*'
                Before = { $held.File = Enter-OpenBladePackageCheckout -Artifacts $artifacts }; After = { $held.File.Dispose() } },
            # Another volume and a folder without the right to add one fail in the same move.
            @{ Expected = '*could not move to its output folder*'; Extra = @{ Output = (Join-Path $away 'package') }
                Before = { & icacls.exe $away /deny '*S-1-1-0:(AD)' | Out-Null }; After = { & icacls.exe $away /remove:d '*S-1-1-0' | Out-Null } },
            @{ Expected = '*not the minimum that the product needs*'
                Before = { [IO.File]::WriteAllText($props, $propsText.Replace('10.0.12', '10.0.13')); & $commit }; After = { [IO.File]::WriteAllText($props, $propsText); & $commit } }
        )) {
            $extra = if ($refusal.ContainsKey('Extra')) { $refusal.Extra } else { @{} }
            if ($refusal.ContainsKey('Before')) { & $refusal.Before }
            Assert-Throws { & $build 'refused' $extra } $refusal.Expected
            if ($refusal.ContainsKey('After')) { & $refusal.After }
            Assert-True ($steps.Count -eq 0) "'$($refusal.Expected)' must be refused before the build."
            & $assertClean
        }
        $fixture.Revision = & git -C $repo rev-parse HEAD
        Assert-Throws { & (Join-Path $repository 'build/Publish-NativePackage.ps1') -Output 'package' } '*absolute path*'
        Assert-Throws { & (Join-Path $repository 'build/Publish-NativePackage.ps1') -Output (Join-Path $parent 'other') -ManifestSigner Release } '*ManifestSigner*'

        # Git hides a file that a build could read, but the usual leftovers of a development checkout are no inputs.
        foreach ($file in @('OpenBlade.slnx.user', 'work.user', 'src\OpenBlade.Tray\Assets\Brand\Tray\x.ico', 'src\OpenBlade.Tray\Assets\bin\x.cs', 'src\OpenBlade.Tray\TestResults\x.cs',
                'rust\crates\a\src\bin\x.rs', 'rust\crates\a\obj\x.rs', 'rust\crates\target.user', 'src\artifacts\x.cs')) {
            Write-Fixture (Join-Path $repo $file) ''
            Assert-Throws { Get-OpenBladePackageRevision -Repository $repo } '*Git ignores files that a build could read*'
            Remove-Item -LiteralPath (Join-Path $repo $file)
        }
        $leftovers = @('bin\x', 'obj\x', 'build\installer\obj\x', 'artifacts\x', 'src\OpenBlade.Tray\bin\Debug\x.dll', 'src\OpenBlade.Tray\obj\project.assets.json', 'src\OpenBlade.Tray\bin-developer-harness\x',
            'src\OpenBlade.Tray\bin-localization-preview\Debug\x', 'tests\OpenBlade.Tray.Tests\TestResults\x.trx', 'rust\target\x', 'raw\x', 'work\x', '.worktrees\x\y.csproj.user',
            '.claude\x', '.trail\cache\x', '.query-control-battery\x', '.capture-control-fans\x', '.superpowers\x', 'graft\.cache\x', 'tools\firmware\blade_firmware\__pycache__\x.pyc', "artifacts\x$([char]0xE9)")
        foreach ($file in $leftovers) { Write-Fixture (Join-Path $repo $file) '' }
        Assert-True ((Get-OpenBladePackageRevision -Repository $repo) -ceq $fixture.Revision) 'A development checkout must be accepted.'
        foreach ($file in $leftovers) { Remove-Item -LiteralPath (Join-Path $repo $file) }

        # Neither list may be taken from a Git command that failed.
        foreach ($list in @('ignored', 'project')) {
            & {
                function git { $global:LASTEXITCODE = if (($args -ccontains '--ignored') -eq ($list -ceq 'ignored')) { 128 } else { 0 } }
                Assert-Throws { Assert-OpenBladeNoIgnoredInput -Repository $repo } "The $list files could not be read."
            }
        }

        # Each later inconsistency stops the script at the named step and leaves nothing behind.
        # A closure sees no function of this script when another script calls it, as CI does.
        $add = {
            param([string]$Program, [string]$File, [string]$Text = 'x')
            $write = ${function:Write-Fixture}
            { param($name, $localDev, $output) if ($name -ceq "OpenBlade.$Program" -and $localDev) { & $write (Join-Path $output $File) $Text } }.GetNewClosure()
        }
        foreach ($refusal in @(
            @{ Expected = 'dotnet publish failed with exit code 7*Service.csproj'; Last = 'publish OpenBlade.Service localDev=True'; Case = @{ Exit = 'publish *Service.csproj*' } },
            @{ Expected = 'dotnet publish failed with exit code 7*Setup.csproj'; Last = 'publish OpenBlade.Setup localDev=True'; Case = @{ Exit = 'publish *Setup.csproj*' } },
            @{ Expected = 'dotnet publish failed with exit code 7*Installer.UI.csproj'; Last = 'publish OpenBlade.Installer.UI localDev=True'; Case = @{ Exit = 'publish *Installer.UI.csproj*' } },
            @{ Expected = '*adds unexpected files to the Service: extra.dll, OpenBlade.Deployment.dll, OpenBlade.DeploymentBroker.dll'; Last = 'publish OpenBlade.Service localDev=False'
                Case = @{ OnPublish = (& $add 'Service' 'extra.dll') } },
            @{ Expected = '*adds unexpected files to the Service: OpenBlade.DeploymentBroker.dll'; Last = 'publish OpenBlade.Service localDev=False'
                Case = @{ OnPublish = { param($name, $localDev, $output) if ($localDev -and $name -ceq 'OpenBlade.Service') { Remove-Item -LiteralPath (Join-Path $output 'OpenBlade.Deployment.dll') } } } },
            @{ Expected = '*mailbox handoff lacks only-ordinary.dll*'; Last = 'publish OpenBlade.Service localDev=False'
                Case = @{ OnPublish = { param($name, $localDev, $output) if (-not $localDev) { Write-Fixture (Join-Path $output 'only-ordinary.dll') '' } } } },
            @{ Expected = 'Two programs of the managed app need different copies of OpenBlade.Contracts.dll.'; Last = 'publish OpenBlade.Service localDev=False'
                Case = @{ OnPublish = (& $add 'SessionAgent' 'OpenBlade.Contracts.dll' 'other') } },
            @{ Expected = 'Guardian shared dependency differs*'; Last = 'publish OpenBlade.Service localDev=False'
                Case = @{ OnPublish = (& $add 'FanStop.Guardian' 'OpenBlade.Contracts.dll' 'other') } },
            @{ Expected = '*must not have a native folder*'; Last = 'publish OpenBlade.Installer.UI localDev=True'; Case = @{ OnPublish = (& $add 'Tray' 'native\extra.dll') } },
            @{ Expected = '*only the named development-deployment files*payload\OpenBlade.DeploymentClient.exe'; Last = 'publish OpenBlade.Installer.UI localDev=True'
                Case = @{ OnPublish = (& $add 'Tray' 'OpenBlade.DeploymentClient.exe') } },
            @{ Expected = '*only the named development-deployment files*OpenBlade-Local-Dev-Deployment.json*'; Last = 'publish OpenBlade.Installer.UI localDev=True'
                Case = @{ OnPublish = (& $add 'Setup' 'OpenBlade-Local-Dev-Deployment.json') } },
            @{ Expected = "payload\OpenBlade.Tray.exe has version '65535.1.2.4+other' instead of '$version+*'."; Last = 'check footprint'; Case = @{ OtherVersion = 'OpenBlade.Tray.exe' } },
            @{ Expected = "payload\openblade_ffi.dll has version '65535.1.2.4+other'*"; Last = 'check footprint'; Case = @{ OtherVersion = 'openblade_ffi.dll' } },
            @{ Expected = 'Signing failed with exit code 5*openblade_ffi.dll'; Last = 'sign ffi\openblade_ffi.dll'; Case = @{ SignExit = 5 }; Extra = $signing },
            @{ Expected = '*did not validly sign*openblade_ffi.dll'; Last = 'sign ffi\openblade_ffi.dll'; Case = @{ BadSignature = $true }; Extra = $signing },
            @{ Expected = '*did not validly sign*openblade_ffi.dll'; Last = 'sign ffi\openblade_ffi.dll'; Case = @{ OtherSigner = $true }; Extra = $signing },
            @{ Expected = 'The agent image differs from its provenance.'; Last = 'build roles'
                Case = @{ OnRoles = { param($output) [IO.File]::WriteAllText((Join-Path $output 'agent.exe'), 'changed') } } },
            @{ Expected = '*come from another revision*'; Last = 'build roles'
                Case = @{ OnRoles = { param($output) $path = Join-Path $output 'OpenBlade.NativeRoles.provenance.json'
                        [IO.File]::WriteAllText($path, [IO.File]::ReadAllText($path).Replace($fixture.Revision, 'e' * 40)) } } },
            @{ Expected = '*inventory tool could not be built*'; Last = 'build tool'; Case = @{ Exit = 'build *NativeInventory.Tool.csproj*' } },
            @{ Expected = "*refused the package while running 'write'*"; Last = 'write inventory for agent.exe service.exe'; Case = @{ Exit = '* write *'; WriteExit = $true } },
            @{ Expected = 'The installer build failed with exit code 7'; Last = 'build installer'; Case = @{ Exit = '*Installer.wixproj*' } },
            @{ Expected = '*produced no OpenBlade-Setup.exe*'; Last = 'build installer'; Case = @{ NoInstaller = $true } },
            @{ Expected = '*did not validly sign*OpenBlade-Setup.exe'; Last = 'verify installer'; Case = @{ OtherInstallerSignature = $true }; Extra = $signing },
            @{ Expected = 'The installer is signed, but no image signer was given.'; Last = 'verify installer'; Case = @{ OtherInstallerSignature = $true } },
            @{ Expected = 'The package holds a file that no step supplied: payload\native\extra.dll'; Last = 'build installer'
                Case = @{ OnInstaller = { param($bundle) Write-Fixture (Join-Path $bundle 'payload\native\extra.dll') '' } } },
            @{ Expected = 'A packaged file changed after its last step: payload\OpenBlade.Service.exe'; Last = 'build installer'
                Case = @{ OnInstaller = { param($bundle) Write-Fixture (Join-Path $bundle 'payload\OpenBlade.Service.exe') 'other' } } },
            @{ Expected = 'The package lost a file: payload\native\inventory.bin'; Last = 'build installer'
                Case = @{ OnInstaller = { param($bundle) Remove-Item -LiteralPath (Join-Path $bundle 'payload\native\inventory.bin') } } },
            @{ Expected = "*refused the package while running 'verify'*"; Last = 'verify installer'; Case = @{ Exit = '* verify *' } },
            @{ Expected = '*exactly the built role images*'; Last = 'verify installer'; Case = @{ OnVerify = { param($result) $result.roles[0].sha256 = 'f' * 64 } } },
            @{ Expected = '*exactly the built role images*'; Last = 'verify installer'; Case = @{ OnVerify = { param($result) $result.roles = @($result.roles[0]) } } },
            @{ Expected = '*exactly the built role images*'; Last = 'verify installer'; Case = @{ OnVerify = { param($result) $result.roles = @() } } },
            @{ Expected = 'The installer changed after its check.'; Last = 'verify installer'; Case = @{ OnVerify = { param($result) $result.sha256 = 'f' * 64 } } },
            @{ Expected = '*every change*'; Last = 'verify installer'
                Case = @{ OnVerify = { [IO.File]::WriteAllText((Join-Path $repo 'late.txt'), '') } }; After = { Remove-Item -LiteralPath (Join-Path $repo 'late.txt') } },
            @{ Expected = '*Git ignores files that a build could read*'; Last = 'verify installer'
                Case = @{ OnVerify = { Write-Fixture (Join-Path $repo 'late.user') '' } }; After = { Remove-Item -LiteralPath (Join-Path $repo 'late.user') } },
            @{ Expected = 'The source changed during the build.'; Last = 'verify installer'
                Case = @{ OnVerify = { [IO.File]::WriteAllText((Join-Path $repo 'late.txt'), ''); & $commit } }; After = { $fixture.Revision = & git -C $repo rev-parse HEAD } },
            @{ Expected = 'Signing and staging the LocalDev manifest failed with exit code 7'; Last = 'sign and stage manifest'; Case = @{ Exit = 'run *' }
                Extra = @{ ManifestSigner = 'LocalDev'; TpmKeyName = 'fixture-key' } }
        )) {
            $case = $refusal.Case
            $case.Roles = @('service', 'agent')
            $extra = if ($refusal.ContainsKey('Extra')) { $refusal.Extra } else { @{} }
            Assert-Throws { & $build 'refused' $extra } $refusal.Expected
            Assert-True ($steps[$steps.Count - 1] -ceq $refusal.Last) "'$($refusal.Expected)' must stop after '$($refusal.Last)', not '$($steps[$steps.Count - 1])'."
            Assert-True (-not (Test-Path -LiteralPath (Join-Path $parent 'refused'))) 'A refused package must leave no output folder.'
            if ($refusal.ContainsKey('After')) { & $refusal.After }
            & $assertClean
        }

        # A file in use blocks a cleanup. The package or its error stays, and a warning names the folder.
        $hold = { param([string]$Path) $held.File = [IO.File]::Open($Path, 'Open', 'Read', 'Read') }
        $case = @{ Roles = @('service', 'agent'); OnVerify = { & $hold (Get-ChildItem -Path "$artifacts\np-*\bundle\OpenBlade.Setup.exe").FullName } }
        $warning = @(& $build 'complete' 3>&1 | Where-Object { $_ -is [Management.Automation.WarningRecord] })
        $held.File.Dispose()
        $work = @(Get-ChildItem -LiteralPath $artifacts)
        Assert-True ($work.Count -eq 1 -and $warning.Count -eq 1 -and "$warning" -clike "The work folder could not be removed*$($work[0].FullName)*") 'A failed cleanup must be a warning that names the folder.'
        Assert-Same (& $packageFiles 'complete') $expectedFiles 'A failed cleanup must leave the package.'
        Remove-Item -LiteralPath $work[0].FullName -Recurse
        $case = @{ Roles = @('service', 'agent'); Exit = 'run *'; OnStage = { & $hold $fixture.Installer } }
        $caught = @{}
        $warning = @(& { try { & $build 'unstaged' @{ ManifestSigner = 'LocalDev'; TpmKeyName = 'fixture-key' } } catch { $caught.Message = $_.Exception.Message } } 3>&1 |
                Where-Object { $_ -is [Management.Automation.WarningRecord] })
        $held.File.Dispose()
        Assert-True ($caught.Message -clike 'Signing and staging the LocalDev manifest failed*' -and $warning.Count -eq 1 -and
            "$warning" -clike "The package was not staged*$(Join-Path $parent 'unstaged')*") 'A package that was not staged and stays must be named.'
        & $assertClean

        # An output folder that appears during the build is neither used nor staged for deployment.
        $taken = Join-Path $parent 'taken'
        $case = @{ Roles = @('service', 'agent'); OnVerify = { Write-Fixture (Join-Path $taken 'kept.txt') 'kept' } }
        Assert-Throws { & $build 'taken' @{ ManifestSigner = 'LocalDev'; TpmKeyName = 'fixture-key' } } '*already exists*'
        Assert-True ($steps[$steps.Count - 1] -ceq 'verify installer' -and (& $packageFiles 'taken') -ceq 'kept.txt') 'An existing folder must stay as it is.'
        & $assertClean

        # A link in a build output could bring in bytes from elsewhere.
        $linked = Join-Path $testRoot 'linked'
        [void][IO.Directory]::CreateDirectory($linked)
        [void](New-Item -ItemType Junction -Path (Join-Path $linked 'link') -Target $parent)
        Assert-Throws { Get-OpenBladeFileHashes -Directory $linked } '*holds a link*'
        [IO.Directory]::Delete((Join-Path $linked 'link'))
    }

    # CI: the scripts select this suite.
    foreach ($path in @('build/NativePackage.ps1', 'build/NativeBundle.ps1', 'build/Publish-NativePackage.ps1', 'build/ManagedBuild.ps1', 'build/NativeRoles.ps1', 'build/Publish.ps1')) {
        $plan = Get-OpenBladeCiPlan -Repository $repository -ChangedPath @($path)
        Assert-True ($plan.ContractTests -ccontains 'tests/Build.Tests/NativePackage.Tests.ps1') "$path must select this suite."
    }
    $plan = Get-OpenBladeCiPlan -Repository $repository -ChangedPath @('build/tools/OpenBlade.NativeInventory.Tool/BundleLimits.cs')
    Assert-True ($plan.TestProjects -ccontains 'tests/OpenBlade.Deployment.Tests/OpenBlade.Deployment.Tests.csproj') 'The inventory tool must select its tests.'
    # OpenBlade.Deployment compiles the role proof from another folder.
    $rules = (Get-Content -LiteralPath (Join-Path $repository 'build/CiImpactManifest.json') -Raw | ConvertFrom-Json).testInputRules
    $rule = @($rules | Where-Object { $_.patterns -ccontains 'src/OpenBlade.Deployment/*' })
    $sources = [regex]::Matches([IO.File]::ReadAllText((Join-Path $repository 'src/OpenBlade.Deployment/OpenBlade.Deployment.csproj')), 'Include="(\.\./)+(?<path>build/development-deployment/[^"]+)"')
    Assert-True ($rule.Count -eq 1 -and $sources.Count -gt 0) 'The role proof or the rule for its tests was not found.'
    foreach ($source in $sources) {
        $plan = Get-OpenBladeCiPlan -Repository $repository -ChangedPath @($source.Groups['path'].Value)
        $missing = @($rule.testProjects | Where-Object { $_ -cnotin $plan.TestProjects })
        Assert-True ($missing.Count -eq 0) "$($source.Groups['path'].Value) must select the tests of OpenBlade.Deployment, but lacks $($missing -join ', ')."
    }

    # A change of the Rust reader or of the files both readers share runs the managed reader's tests.
    foreach ($path in @('tools/openblade-windows-host/src/native_package.rs', 'tools/openblade-windows-host/tests/data/native-package-built-v1.json')) {
        $plan = Get-OpenBladeCiPlan -Repository $repository -ChangedPath @($path)
        Assert-True ($plan.Mode -ceq 'full' -and $plan.TestProjects -ccontains 'OpenBlade.slnx') "$path must select the managed package tests."
    }

    Write-Host 'Native package contracts passed (step order, signers, refusals, cleanup, Publish.ps1 parity, CI paths).'
}
finally {
    Restore-OpenBladeProcessEnvironment -Saved $savedEnvironment
    # This exact test-owned folder is always under the OS temporary root.
    $resolvedTestRoot = [IO.Path]::GetFullPath($testRoot)
    $temporaryPrefix = [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\') + '\'
    if (-not $resolvedTestRoot.StartsWith($temporaryPrefix, [StringComparison]::OrdinalIgnoreCase)) { throw 'Unsafe native package test cleanup path.' }
    Remove-Item -LiteralPath $testRoot -Recurse -Force
}
