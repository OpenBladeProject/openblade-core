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

$publishPath = Join-Path $repository 'build\Publish.ps1'
$publishSource = [IO.File]::ReadAllText($publishPath)
$tokens = $null
$parseErrors = $null
$publishAst = [Management.Automation.Language.Parser]::ParseFile(
    $publishPath,
    [ref]$tokens,
    [ref]$parseErrors)
Assert-True ($null -ne $publishAst -and @($parseErrors).Count -eq 0) `
    'Publish.ps1 contains a PowerShell parser error.'

foreach ($forbiddenParameter in @(
        'UnattendedReleaseSigningKeyName',
        'UnattendedReleaseSigningKeyProvider')) {
    Assert-True (-not ($publishAst.ParamBlock.Parameters.Name.VariablePath.UserPath -ccontains
            $forbiddenParameter)) `
        "Ordinary publishing must not accept local-development parameter '$forbiddenParameter'."
}

$storeSource = [IO.File]::ReadAllText((
        Join-Path $repository 'build\StoreSubmissionValidation.ps1'))
$bundleSource = [IO.File]::ReadAllText((
        Join-Path $repository 'build\installer\Bundle.wxs'))
$bootstrapperSource = [IO.File]::ReadAllText((Join-Path $repository (
            'build\installer\OpenBlade.Installer.UI\OpenBladeBootstrapperApplication.cs')))
$installerUiProjectSource = [IO.File]::ReadAllText((Join-Path $repository (
            'build\installer\OpenBlade.Installer.UI\OpenBlade.Installer.UI.csproj')))
$setupProjectSource = [IO.File]::ReadAllText((
        Join-Path $repository 'src\OpenBlade.Setup\OpenBlade.Setup.csproj'))
$setupProgramSource = [IO.File]::ReadAllText((
        Join-Path $repository 'src\OpenBlade.Setup\Program.cs'))
$invokeLocalDevSource = [IO.File]::ReadAllText((
        Join-Path $repository 'build\development-deployment\Invoke-LocalDevDeployment.ps1'))
$thermalValidationBuildSource = [IO.File]::ReadAllText((
        Join-Path $repository 'build\Build-ThermalExternalDriftValidation.ps1'))

foreach ($forbiddenPublishText in @(
        'src\OpenBlade.DeploymentBroker\OpenBlade.DeploymentBroker.csproj',
        'src\OpenBlade.DeploymentClient\OpenBlade.DeploymentClient.csproj',
        'src\OpenBlade.DevelopmentDeployment.Setup\OpenBlade.DevelopmentDeployment.Setup.csproj',
        'build\development-deployment',
        'OpenBlade-Stable-Release',
        'OpenBlade.ReleaseTool')) {
    Assert-True (-not $publishSource.Contains($forbiddenPublishText)) `
        "Ordinary publishing must not build or ship local-development input '$forbiddenPublishText'."
}
foreach ($requiredRejection in @(
        'OpenBlade.DeploymentBroker.*',
        'OpenBlade.DeploymentClient.*',
        'OpenBlade.DevelopmentDeployment.Setup.*',
        'OpenBlade.LocalDevDeployment.Tool.*',
        'OpenBlade.Deployment.dll',
        'OpenBlade.LocalDevDeployment.json',
        'OpenBlade-Local-Dev-Deployment.json',
        'OpenBlade-Local-Dev-Deployment.sig',
        'Release publishing contains local-development deployment artifact')) {
    Assert-True ($publishSource.Contains($requiredRejection)) `
        "Ordinary publishing must reject local-development artifact '$requiredRejection'."
}

foreach ($forbiddenStoreText in @(
        'Get-OpenBladeUnattendedDeploymentSigningPolicy',
        'Get-OpenBladeUnattendedDeploymentReadiness',
        'UnattendedDeploymentPolicyPath',
        'ReleaseManifestValidated',
        'ReleaseSigningKeyId',
        'OpenBlade-Stable-Release')) {
    Assert-True (-not $storeSource.Contains($forbiddenStoreText)) `
        "Store readiness must remain independent of local development token '$forbiddenStoreText'."
}
Assert-True ($storeSource.Contains('Assert-NoOpenBladeLocalDevelopmentArtifacts')) `
    'Store readiness must reject local-development artifacts before inventorying signatures.'
foreach ($requiredStoreRejection in @(
        'OpenBlade.DeploymentBroker.*',
        'OpenBlade.DeploymentClient.*',
        'OpenBlade.DevelopmentDeployment.Setup.*',
        'OpenBlade.LocalDevDeployment.Tool.*',
        'OpenBlade.Deployment.dll',
        'OpenBlade.LocalDevDeployment.json',
        'OpenBlade-Local-Dev-Deployment.json',
        'OpenBlade-Local-Dev-Deployment.sig')) {
    Assert-True ($storeSource.Contains($requiredStoreRejection)) `
        "Store readiness must reject local-development artifact '$requiredStoreRejection'."
}

foreach ($source in @($bundleSource, $bootstrapperSource)) {
    foreach ($forbiddenText in @(
            'OpenBlade.DeploymentBroker',
            'OpenBlade.DeploymentClient',
            'OpenBlade.LocalDevDeployment',
            'OpenBladeUnattendedBroker',
            '--unattended-broker',
            '--enrolled-user-sid',
            'BrokerInstallerLaunchGate')) {
        Assert-True (-not $source.Contains($forbiddenText)) `
            "Published installer authoring must not contain local-development token '$forbiddenText'."
    }
}

Assert-True (
    $setupProjectSource.Contains("'`$(OpenBladeLocalDevDeployment)' != 'true'") -and
    $setupProjectSource.Contains('<Compile Remove="LocalDevEnrollmentUser.cs" />') -and
    $setupProjectSource.Contains('<Compile Remove="LocalDevRelatedBundleCompatibility.cs" />')) `
    'Ordinary Setup builds must compile out local-development enrollment and cached-bundle compatibility.'

# The LocalDev trust domain and broker reach only LocalDev or fixture builds.
# Native custody itself is production code with an injected authenticator.
function Get-ProjectReferenceConditions([xml]$Project, [string]$Leaf) {
    @($Project.SelectNodes('//ProjectReference') |
        Where-Object { ([string]$_.Include) -match ('[\\/]' + [regex]::Escape($Leaf) + '$') } |
        ForEach-Object {
            [pscustomobject]@{
                Item = [string]$_.GetAttribute('Condition')
                Group = [string]$_.ParentNode.GetAttribute('Condition')
            }
        })
}
function Read-ProjectXml([string]$RelativePath) {
    [xml]$project = [IO.File]::ReadAllText((Join-Path $repository $RelativePath))
    return $project
}
$localDevCondition = "'`$(OpenBladeLocalDevDeployment)' == 'true'"
$serviceProject = Read-ProjectXml 'src\OpenBlade.Service\OpenBlade.Service.csproj'
foreach ($leaf in @('OpenBlade.Deployment.csproj', 'OpenBlade.DeploymentBroker.csproj')) {
    $references = @(Get-ProjectReferenceConditions $serviceProject $leaf)
    Assert-True ($references.Count -eq 1 -and $references[0].Item -eq '' -and
        $references[0].Group -eq $localDevCondition) `
        "Only a LocalDev Service build may reference $leaf."
}
# A release installs the package readers beside the Service. NativePackagesBoundaryTests
# holds the built assembly to the same border.
$readerReferences = @(Get-ProjectReferenceConditions $serviceProject 'OpenBlade.NativePackages.csproj')
Assert-True ($readerReferences.Count -eq 1 -and $readerReferences[0].Item -eq '' -and $readerReferences[0].Group -eq '') `
    'Every Service build must carry the native package readers.'
$readerProject = Read-ProjectXml 'src\OpenBlade.NativePackages\OpenBlade.NativePackages.csproj'
Assert-True ((@($readerProject.SelectNodes('//ProjectReference') | ForEach-Object { [string]$_.Include }) -join '|') -ceq
    '../OpenBlade.NativeCustody/OpenBlade.NativeCustody.csproj' -and $readerProject.SelectNodes('//Compile').Count -eq 0) `
    'The native package readers must build on native custody alone, from their own folder.'
$serviceDefines = @($serviceProject.SelectNodes('//DefineConstants') |
    Where-Object { ([string]$_.InnerText).Contains('OPENBLADE_LOCAL_DEV_DEPLOYMENT') })
Assert-True ($serviceDefines.Count -eq 1 -and
    $serviceDefines[0].ParentNode.GetAttribute('Condition') -eq $localDevCondition) `
    'Only a LocalDev Service build may compile the LocalDev mailbox admission.'
$setupReferences = @(Get-ProjectReferenceConditions (Read-ProjectXml 'src\OpenBlade.Setup\OpenBlade.Setup.csproj') `
        'OpenBlade.Deployment.csproj')
Assert-True ($setupReferences.Count -eq 1 -and $setupReferences[0].Item -eq '' -and
    $setupReferences[0].Group -eq ("'`$(OpenBladeNativeStatusIntegration)' == 'true' Or " +
        "'`$(OpenBladeCandidateReceiptFixture)' == 'true' Or '`$(OpenBladePackageProofFixture)' == 'true'")) `
    'Ordinary Setup builds must not reference the LocalDev trust domain.'
Assert-True (@((Read-ProjectXml 'src\OpenBlade.NativeCustody\OpenBlade.NativeCustody.csproj').SelectNodes(
            '//ProjectReference')).Count -eq 0) `
    'Production native custody must not reference the LocalDev trust domain or broker.'
# A private fixture roots custody in the current user's temp directory instead
# of the protected product paths, so only tests may create one, not product
# or development-deployment code.
$fixtureDefinition = Join-Path $repository 'src\OpenBlade.NativeCustody\WindowsNativeEpochFiles.cs'
Assert-True ([regex]::Matches([IO.File]::ReadAllText($fixtureDefinition),
        'static WindowsNativeEpochFiles CreatePrivateFixture\(\)').Count -eq 1) `
    'The private native fixture factory must stay defined once in WindowsNativeEpochFiles.'
$fixtureCallers = @(Get-ChildItem -LiteralPath @((Join-Path $repository 'src'), (Join-Path $repository 'build\development-deployment')) -Filter '*.cs' -File -Recurse |
    Where-Object { $_.FullName -notmatch '\\(bin|obj)\\' } |
    ForEach-Object {
        $count = [regex]::Matches([IO.File]::ReadAllText($_.FullName), '\bCreatePrivateFixture\b').Count
        if ($_.FullName -eq $fixtureDefinition) { $count-- }
        if ($count -ne 0) { $_.FullName.Substring($repository.Length + 1) }
    })
Assert-True ($fixtureCallers.Count -eq 0) `
    "Production code must not create a private native fixture: $($fixtureCallers -join ', ')"
$handoffSource = [IO.File]::ReadAllText((Join-Path $repository 'src\OpenBlade.Service\ServiceMailboxHandoff.cs'))
$localDevStart = $handoffSource.IndexOf('#if OPENBLADE_LOCAL_DEV_DEPLOYMENT', [StringComparison]::Ordinal)
$localDevElse = if ($localDevStart -ge 0) { $handoffSource.IndexOf('#else', $localDevStart, [StringComparison]::Ordinal) } else { -1 }
$localDevEnd = if ($localDevElse -ge 0) { $handoffSource.IndexOf('#endif', $localDevElse, [StringComparison]::Ordinal) } else { -1 }
Assert-True ($localDevEnd -gt $localDevElse -and $localDevElse -gt $localDevStart -and $localDevStart -ge 0) `
    'The Service mailbox admission must keep its LocalDev and ordinary variants.'
foreach ($localDevToken in @('OpenBlade.DeploymentBroker', 'OpenBlade.Deployment.')) {
    $first = $handoffSource.IndexOf($localDevToken, [StringComparison]::Ordinal)
    $last = $handoffSource.LastIndexOf($localDevToken, [StringComparison]::Ordinal)
    Assert-True ($first -gt $localDevStart -and $last -lt $localDevElse) `
        "The Service may name '$localDevToken' only in its LocalDev mailbox admission."
}
$ordinaryAdmission = $handoffSource.Substring($localDevElse, $localDevEnd - $localDevElse)
# The Release trust domain takes its keys from the program only. Without one it is the refusing
# authenticator, and the Service does not look for a package to enroll with.
Assert-True ($ordinaryAdmission.Contains('ProductTrust { get; } = OpenBlade.NativePackages.ReleaseNativePackageTrust.Product;') -and
    $ordinaryAdmission.Contains('native => EnrollsWith(native.PackageTrust) && WindowsManagedMailboxRun.IsEnrolledImage') -and
    $ordinaryAdmission.Contains('? WindowsManagedMailboxRun.Start(incoming: null, native) : null)')) `
    'Ordinary Service builds must use the Release trust domain and enroll only with the package that Setup kept.'
$setupPlatformSource = [IO.File]::ReadAllText((Join-Path $repository 'src\OpenBlade.Setup\WindowsSetupPlatform.cs')) -replace '\s+', ' '
Assert-True ($setupPlatformSource.Contains(
        '#elif OPENBLADE_LOCAL_DEV_DEPLOYMENT RefusingNativePackageAuthenticator.Instance; #else ReleaseNativePackageTrust.Product; #endif')) `
    'Setup must use the trust domain of its channel, and an ordinary LocalDev Setup none.'
Assert-True (
    $setupProgramSource.Contains('#if OPENBLADE_LOCAL_DEV_DEPLOYMENT') -and
    $setupProgramSource.Contains('LocalDevRelatedBundleCompatibility.PrepareCachedSetupEnvironment()') -and
    $publishSource.Contains("if (`$buildIdentity.Channel -eq 'LocalDev')") -and
    $publishSource.Contains('--property:OpenBladeLocalDevDeployment=true')) `
    'Only an explicit local-development publish may compile the enrollment handoff into Setup.'
Assert-True (
    $installerUiProjectSource.Contains("'`$(OpenBladeLocalDevDeployment)' == 'true'") -and
    $installerUiProjectSource.Contains('OPENBLADE_LOCAL_DEV_DEPLOYMENT') -and
    $bootstrapperSource.Contains('#if OPENBLADE_LOCAL_DEV_DEPLOYMENT') -and
    $bootstrapperSource.Contains('LocalDevCompatibilityEnabled = true') -and
    $publishSource.Contains(
        "`$installerUiPublishArguments += '--property:OpenBladeLocalDevDeployment=true'")) `
    'Only an explicit local-development publish may enable the installer compatibility transition.'
Assert-True ($setupProgramSource.Contains('SetupPaths.CreateForCurrentIdentity()')) `
    'Every Setup build must select LocalSystem-safe known folders at runtime for related-bundle removal.'
Assert-True (
    $invokeLocalDevSource.Contains('Get-OpenBladeNextLocalDevBuildVersion') -and
    $invokeLocalDevSource.Contains('-BuildChannel LocalDev') -and
    $invokeLocalDevSource.Contains('-LocalDevVersion $localDevVersion')) `
    'Successive local builds must use the reserved monotonic Burn identity.'
Assert-True (
    $publishSource.Contains('[switch]$ThermalExternalDriftValidation') -and
    $publishSource.Contains("`$buildIdentity.Channel -ne 'LocalDev'") -and
    $publishSource.Contains('--property:OpenBladeThermalExternalDriftValidation=true') -and
    $publishSource.Contains('--property:OpenBladeThermalExternalDriftValidation=false')) `
    'Thermal validation must be an explicit LocalDev-only Service marker with an ordinary disabled path.'
Assert-True (
    $invokeLocalDevSource.Contains('[switch]$ThermalExternalDriftValidation') -and
    $invokeLocalDevSource.Contains('-ValidationOutputDirectory is required') -and
    $invokeLocalDevSource.Contains('Build-ThermalExternalDriftValidation.ps1') -and
    $thermalValidationBuildSource.Contains('-BuildChannel LocalDev') -and
    $thermalValidationBuildSource.Contains('-ThermalExternalDriftValidation')) `
    'The fixed LocalDev workflow must require explicit validation opt-in and build one coordinated installer.'
foreach ($forbiddenBrokerExpansion in @(
        'OpenBlade.DeploymentBroker.exe',
        '--operation',
        '--installer-arguments')) {
    Assert-True (-not $thermalValidationBuildSource.Contains($forbiddenBrokerExpansion)) `
        "Thermal validation must not expand the broker surface with '$forbiddenBrokerExpansion'."
}

Write-Host 'Local-development deployment release-boundary tests passed.'
