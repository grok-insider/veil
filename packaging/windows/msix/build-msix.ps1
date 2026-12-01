<#
.SYNOPSIS
    Packages a compiled Windows `veil.exe` into a Windows 10/11 MSIX package.

.DESCRIPTION
    By default this produces an unsigned, Microsoft Store-ready `.msix` bundle
    (Microsoft signs Store submissions automatically for free).
    For local sideloading/testing without a commercial certificate, pass
    `-SelfSignDev` (and optionally `-InstallDevCert` in an elevated shell) to
    sign with a local self-signed development certificate.

.EXAMPLE
    # Build Store-ready unsigned MSIX from target\release\veil.exe
    .\packaging\windows\msix\build-msix.ps1

.EXAMPLE
    # Build and self-sign for local Windows 11 sideloading/QA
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
    if ($cargoToml -match '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)') {
        $Version = $Matches[1]
    } else {
        $Version = '0.1.0'
    }
}
$msixVersion = if ($Version -match '^\d+\.\d+\.\d+\.\d+$') { $Version } else { "$Version.0" }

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
Write-Host "Using MakeAppx: $makeAppx"

# Stage MSIX payload cleanly
$stageDir = Join-Path $OutDir "stage-$Arch"
if (Test-Path $stageDir) { Remove-Item -Recurse -Force $stageDir }
New-Item -ItemType Directory -Force -Path (Join-Path $stageDir 'Assets') | Out-Null

Copy-Item -Path $BinaryPath -Destination (Join-Path $stageDir 'veil.exe') -Force
Copy-Item -Path (Join-Path $msixDir 'Assets\*.png') -Destination (Join-Path $stageDir 'Assets') -Force

$manifestTemplate = Get-Content (Join-Path $msixDir 'AppxManifest.xml.in') -Raw
$manifestXml = $manifestTemplate `
    -replace '@PACKAGE_NAME@', $PackageName `
    -replace '@PUBLISHER@', $Publisher `
    -replace '@PUBLISHER_DISPLAY@', $PublisherDisplay `
    -replace '@VERSION@', $msixVersion `
    -replace '@ARCH@', $Arch

[System.IO.File]::WriteAllText(
    (Join-Path $stageDir 'AppxManifest.xml'),
    $manifestXml,
    (New-Object System.Text.UTF8Encoding($false))
)

$msixPath = Join-Path $OutDir "Veil-$Version-$Arch.msix"
if (Test-Path $msixPath) { Remove-Item -Force $msixPath }

& $makeAppx pack /o /d $stageDir /p $msixPath
if ($LASTEXITCODE -ne 0) {
    throw "MakeAppx pack failed with exit code $LASTEXITCODE"
}

if ($SelfSignDev -or $PfxPath) {
    $signTool = Find-WinSdkTool 'signtool.exe' $Arch
    Write-Host "Using SignTool: $signTool"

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

$hash = (Get-FileHash -Algorithm SHA256 -Path $msixPath).Hash.ToLowerInvariant()
"$hash  $(Split-Path -Leaf $msixPath)" | Set-Content -Path "$msixPath.sha256" -Encoding Ascii

$sizeMB = [math]::Round((Get-Item $msixPath).Length / 1MB, 2)
Write-Host "MSIX ready: $msixPath ($sizeMB MB)"
Write-Host "SHA256:     $hash"
