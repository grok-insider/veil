<#
.SYNOPSIS
    Packs veil.exe as an MSIX for Windows 10 and 11.

.DESCRIPTION
    The package is not signed. The Microsoft Store signs what is sent to it, and until then Windows
    does not install it. With -SelfSignDev it is signed with a certificate made for this PC, and the
    script says how to install it.

.EXAMPLE
    # For the Store, from target\release\veil.exe
    .\packaging\windows\msix\build-msix.ps1

.EXAMPLE
    # To try it on this PC
    .\packaging\windows\msix\build-msix.ps1 -SelfSignDev
#>
[CmdletBinding()]
param(
    [string]$BinaryPath = '',
    [string]$OutDir = '',
    [string]$Version = '',
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = 'x64',
    [string]$PackageName = 'dev.fabrials.veil',
    [string]$Publisher = 'CN=Fabrials',
    [string]$PublisherDisplay = 'Fabrials',
    [switch]$SelfSignDev,
    [string]$PfxPath = '',
    [string]$PfxPassword = '',
    [string]$TimestampUrl = ''
)

$ErrorActionPreference = 'Stop'

$msixDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = (Resolve-Path (Join-Path $msixDir '..\..\..')).Path

if (-not $BinaryPath) {
    $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $repoRoot 'target' }
    $BinaryPath = Join-Path $targetDir 'release\veil.exe'
}
if (-not (Test-Path $BinaryPath)) {
    throw "veil.exe not found at '$BinaryPath'. Run 'cargo build --release -p veil' first or pass -BinaryPath."
}
$BinaryPath = (Resolve-Path $BinaryPath).Path

if (-not $OutDir) {
    $OutDir = Join-Path $repoRoot 'dist\windows'
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path

if (-not $Version) {
    $cargoToml = Get-Content (Join-Path $repoRoot 'Cargo.toml') -Raw
    if ($cargoToml -notmatch '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') {
        throw 'Cargo.toml has no version like 1.2.3.'
    }
    $Version = $Matches[1]
}

function Find-WinSdkTool([string]$ToolName, [string]$ToolArch) {
    $cmd = Get-Command $ToolName -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }

    $roots = @()
    if ($env:WindowsSdkVerBinPath) { $roots += $env:WindowsSdkVerBinPath }
    if ($env:WindowsSdkDir) { $roots += (Join-Path $env:WindowsSdkDir 'bin') }
    $roots += 'C:\Program Files (x86)\Windows Kits\10\bin'
    $roots += 'C:\Program Files\Windows Kits\10\bin'

    foreach ($root in $roots) {
        if (-not (Test-Path $root)) { continue }
        $direct = Join-Path $root "$ToolArch\$ToolName"
        if (Test-Path $direct) { return $direct }
        $vers = Get-ChildItem -Path $root -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending
        foreach ($v in $vers) {
            $cand = Join-Path $v.FullName "$ToolArch\$ToolName"
            if (Test-Path $cand) { return $cand }
        }
    }
    throw "Could not find $ToolName in PATH or Windows 10/11 SDK."
}

$makeAppx = Find-WinSdkTool 'makeappx.exe' $Arch
$makePri = Find-WinSdkTool 'makepri.exe' $Arch

$workDir = Join-Path ([System.IO.Path]::GetTempPath()) "veil-msix-$PID"
$stageDir = Join-Path $workDir 'package'
New-Item -ItemType Directory -Force -Path (Join-Path $stageDir 'Assets') | Out-Null

Copy-Item -Path $BinaryPath -Destination (Join-Path $stageDir 'veil.exe') -Force
Copy-Item -Path (Join-Path $msixDir 'Assets\*.png') -Destination (Join-Path $stageDir 'Assets') -Force

$manifestTemplate = Get-Content (Join-Path $msixDir 'AppxManifest.xml.in') -Raw
$manifestXml = $manifestTemplate `
    -replace '@PACKAGE_NAME@', $PackageName `
    -replace '@PUBLISHER@', $Publisher `
    -replace '@PUBLISHER_DISPLAY@', $PublisherDisplay `
    -replace '@VERSION@', "$Version.0" `
    -replace '@ARCH@', $Arch

$manifestPath = Join-Path $stageDir 'AppxManifest.xml'
[System.IO.File]::WriteAllText($manifestPath, $manifestXml, (New-Object System.Text.UTF8Encoding($false)))

# Windows finds the icons for each size, and those without a plate behind them, in this index.
$priConfig = Join-Path $workDir 'priconfig.xml'
& $makePri createconfig /cf $priConfig /dq lang-en-US /pv 10.0.0 /o
if ($LASTEXITCODE -ne 0) { throw "MakePri createconfig failed with exit code $LASTEXITCODE" }
& $makePri new /pr $stageDir /cf $priConfig /mn $manifestPath /of (Join-Path $stageDir 'resources.pri') /o
if ($LASTEXITCODE -ne 0) { throw "MakePri new failed with exit code $LASTEXITCODE" }

$msixPath = Join-Path $OutDir "Veil-v$Version-windows-$Arch.msix"
& $makeAppx pack /o /d $stageDir /p $msixPath
if ($LASTEXITCODE -ne 0) { throw "MakeAppx failed with exit code $LASTEXITCODE" }
Remove-Item -Recurse -Force $workDir

if ($SelfSignDev -or $PfxPath) {
    $signTool = Find-WinSdkTool 'signtool.exe' $Arch

    if ($SelfSignDev -and -not $PfxPath) {
        $certDir = Join-Path $OutDir 'dev-cert'
        New-Item -ItemType Directory -Force -Path $certDir | Out-Null
        $PfxPath = Join-Path $certDir 'veil-dev.pfx'
        $cerPath = Join-Path $certDir 'veil-dev.cer'
        if (-not $PfxPassword) { $PfxPassword = 'veil-dev-local-only' }

        if (-not (Test-Path $PfxPath)) {
            $cert = New-SelfSignedCertificate `
                -Type Custom `
                -Subject $Publisher `
                -KeyUsage DigitalSignature `
                -FriendlyName 'Veil Local Dev MSIX' `
                -CertStoreLocation 'Cert:\CurrentUser\My' `
                -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
            $secPw = ConvertTo-SecureString -String $PfxPassword -Force -AsPlainText
            Export-PfxCertificate -Cert $cert -FilePath $PfxPath -Password $secPw | Out-Null
            Export-Certificate -Cert $cert -FilePath $cerPath | Out-Null
            Write-Host "Created local dev cert: $cerPath"
        }
    }

    $signArgs = @('sign', '/fd', 'SHA256', '/f', $PfxPath)
    if ($PfxPassword) { $signArgs += @('/p', $PfxPassword) }
    if ($TimestampUrl) { $signArgs += @('/tr', $TimestampUrl, '/td', 'SHA256') }
    $signArgs += $msixPath

    & $signTool @signArgs
    if ($LASTEXITCODE -ne 0) {
        throw "SignTool failed with exit code $LASTEXITCODE"
    }
}

Write-Host "MSIX ready: $msixPath"
if ($cerPath) {
    Write-Host 'To install it, once in a PowerShell as administrator:'
    Write-Host "  Import-Certificate -FilePath '$cerPath' -CertStoreLocation Cert:\LocalMachine\TrustedPeople"
    Write-Host 'and then:'
    Write-Host "  Add-AppxPackage '$msixPath'"
}
