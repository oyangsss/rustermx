<#
.SYNOPSIS
  Builds the Windows release packages of RustermX into dist\:
    rustermx-<version>-windows-x86_64-portable.zip   (unzip and run; data beside the exe)
    rustermx-<version>-windows-x86_64-setup.exe      (Inno Setup installer, if ISCC is found)
    SHA256SUMS-windows.txt

.PARAMETER SkipBuild
  Use an existing target\release\rustermx.exe instead of running cargo.

.PARAMETER TargetDir
  Cargo target directory (default: target, or $env:CARGO_TARGET_DIR).

.PARAMETER Iscc
  Path to ISCC.exe. Searched in PATH and the usual install folders otherwise.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File packaging\windows\package.ps1
#>
param(
    [switch]$SkipBuild,
    [string]$TargetDir = $(if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }),
    [string]$Iscc = ""
)
$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..\..")
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
Write-Host "RustermX $version"

if (-not $SkipBuild) {
    cargo build --release --locked --bin rustermx
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }
}
$exe = Join-Path $TargetDir "release\rustermx.exe"
if (-not (Test-Path $exe)) { throw "not found: $exe" }

$dist = Join-Path $root "dist"
$staging = Join-Path $dist "staging"
$portable = Join-Path $dist "portable\RustermX"
Remove-Item -Recurse -Force $staging, (Join-Path $dist "portable") -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $staging, $portable | Out-Null

# The Visual C++ runtime must be inside the program (.cargo/config.toml): many
# computers do not have it.
$bytes = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($exe))
if ($bytes -match '(?i)vcruntime140\w*\.dll') {
    throw "rustermx.exe needs the Visual C++ Redistributable; build it with crt-static"
}

# Files shipped in both packages.
Copy-Item $exe $staging
Copy-Item README.md, CHANGELOG.md, LICENSE-MIT, LICENSE-APACHE, THIRD-PARTY-LICENSES.txt $staging
# Licences of the fonts embedded in the executable (SIL OFL 1.1).
Copy-Item assets\fonts\Inter-OFL.txt, assets\fonts\JetBrainsMono-OFL.txt $staging
# Licences of the bundled terminal fonts (OFL 1.1, Ubuntu Font Licence, MIT).
New-Item -ItemType Directory -Force (Join-Path $staging "font-licenses") | Out-Null
Copy-Item assets\fonts\terminal\*.txt, assets\fonts\terminal\*.md (Join-Path $staging "font-licenses")
Copy-Item docs\USER_GUIDE.md $staging
@"
RustermX is dual-licensed under the MIT license or the Apache License 2.0,
at your option. The full texts follow and are also installed as
LICENSE-MIT and LICENSE-APACHE.

===============================================================================
$(Get-Content -Raw LICENSE-MIT)
===============================================================================
$(Get-Content -Raw LICENSE-APACHE)
"@ | Set-Content -Encoding utf8 (Join-Path $staging "LICENSE.txt")

# Portable ZIP: the marker file makes RustermX keep its data in .\data.
Copy-Item (Join-Path $staging "*") $portable
"RustermX portable mode: settings, sessions and logs are stored in the 'data' folder next to rustermx.exe." |
    Set-Content -Encoding ascii (Join-Path $portable "rustermx.portable")
$zip = Join-Path $dist "rustermx-$version-windows-x86_64-portable.zip"
Remove-Item $zip -ErrorAction SilentlyContinue
Compress-Archive -Path $portable -DestinationPath $zip
Write-Host "portable: $zip"

# Installer.
if (-not $Iscc) {
    $cmd = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    $candidates = @(
        $(if ($cmd) { $cmd.Source }),
        "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    ) | Where-Object { $_ -and (Test-Path $_) }
    $Iscc = $candidates | Select-Object -First 1
}
$setup = $null
if ($Iscc) {
    & $Iscc /Q "/DAppVersion=$version" "/DSourceDir=$staging" "/DOutputDir=$dist" (Join-Path $PSScriptRoot "rustermx.iss")
    if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
    $setup = Join-Path $dist "rustermx-$version-windows-x86_64-setup.exe"
    Write-Host "installer: $setup"
} else {
    Write-Warning "Inno Setup (ISCC.exe) not found: installer skipped. Install it with: winget install JRSoftware.InnoSetup"
}

# Checksums.
$sums = Join-Path $dist "SHA256SUMS-windows.txt"
@($zip, $setup) | Where-Object { $_ } | ForEach-Object {
    "{0}  {1}" -f (Get-FileHash -Algorithm SHA256 $_).Hash.ToLower(), (Split-Path $_ -Leaf)
} | Set-Content -Encoding ascii $sums
Get-Content $sums
