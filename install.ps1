# Kortex installer for Windows (PowerShell 5.1 or later).
#
#   powershell -c "irm https://raw.githubusercontent.com/vcsoc/kortex/main/install.ps1 | iex"
#
# Downloads the release archive from GitHub Releases, verifies its SHA-256, installs kortex.exe
# (and the desktop explorer kortex-viewer.exe) into %LOCALAPPDATA%\Kortex\bin, adds that folder to
# your user PATH and registers Kortex with the AI coding tools it finds (kortex setup).
# Re-run it at any time to upgrade. No administrator rights are needed.
#
# Options are environment variables (a piped script cannot take parameters):
#   $env:KORTEX_VERSION = "v0.1.8"      install this release instead of the latest
#   $env:KORTEX_INSTALL_DIR = "C:\tools"  install location
#   $env:KORTEX_NO_MODIFY_PATH = "1"    do not change your PATH
#   $env:KORTEX_NO_SETUP = "1"          do not register with AI tools
#   $env:KORTEX_NO_VIEWER = "1"         skip the desktop explorer
#   $env:KORTEX_UNINSTALL = "1"         remove what this script installed
#   $env:KORTEX_REPO = "owner/name"     (default vcsoc/kortex)
#   $env:KORTEX_BASE_URL                directory holding the archive and its .sha256 (mirrors/tests)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

function Fail($message) { Write-Error "error: $message"; exit 1 }

$repo = if ($env:KORTEX_REPO) { $env:KORTEX_REPO } else { "vcsoc/kortex" }
$installDir = if ($env:KORTEX_INSTALL_DIR) { $env:KORTEX_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "Kortex\bin" }
$version = $env:KORTEX_VERSION
$baseUrl = $env:KORTEX_BASE_URL

function Remove-FromUserPath($dir) {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not $current) { return }
    $kept = ($current -split ";" | Where-Object { $_ -and ($_.TrimEnd("\") -ine $dir.TrimEnd("\")) }) -join ";"
    [Environment]::SetEnvironmentVariable("Path", $kept, "User")
}

if ($env:KORTEX_UNINSTALL -eq "1") {
    foreach ($f in "kortex.exe", "kortex-viewer.exe") { Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $installDir $f) }
    Remove-FromUserPath $installDir
    Write-Host "Kortex removed from $installDir."
    Write-Host "AI-tool registrations made by 'kortex setup' are left in place; remove the 'kortex' entry from your client's MCP settings (backups are kept as *.kortex-backup)."
    Write-Host "Project indexes live in each project's .kortex folder."
    exit 0
}

[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

# Windows on ARM runs the x86_64 build through emulation.
$arch = $env:PROCESSOR_ARCHITEW6432; if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
if ($arch -notin @("AMD64", "ARM64")) { Fail "unsupported CPU architecture: $arch" }
$target = "x86_64-pc-windows-msvc"

if (-not $version) {
    try {
        $release = Invoke-RestMethod -UseBasicParsing -Uri "https://api.github.com/repos/$repo/releases/latest" -Headers @{ "User-Agent" = "kortex-installer" }
        $version = $release.tag_name
    } catch {
        Fail "could not find the latest release of $repo (has one been published yet? set `$env:KORTEX_VERSION)"
    }
}
if ($version -notmatch '^v') { $version = "v$version" }
if ($version -notmatch '^v[A-Za-z0-9._+-]+$') { Fail "invalid version: $version" }

$name = "kortex-$version-$target"
if (-not $baseUrl) { $baseUrl = "https://github.com/$repo/releases/download/$version" }
$work = Join-Path ([IO.Path]::GetTempPath()) ("kortex-install-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $work | Out-Null
try {
    Write-Host "Installing Kortex $version for $target"
    $zip = Join-Path $work "$name.zip"
    try { Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$name.zip" -OutFile $zip } catch { Fail "download failed: $baseUrl/$name.zip" }
    $sumFile = Join-Path $work "$name.sha256"
    try { Invoke-WebRequest -UseBasicParsing -Uri "$baseUrl/$name.zip.sha256" -OutFile $sumFile } catch { Fail "checksum download failed: $baseUrl/$name.zip.sha256" }
    $expected = ((Get-Content -Raw $sumFile).Trim() -split "\s+")[0].ToLowerInvariant()
    if ($expected -notmatch '^[0-9a-f]{64}$') { Fail "checksum file is malformed" }
    $actual = (Get-FileHash -Algorithm SHA256 $zip).Hash.ToLowerInvariant()
    if ($actual -ne $expected) { Fail "SHA-256 mismatch for $name.zip (expected $expected, got $actual); nothing was installed" }
    Write-Host "Checksum verified."

    $extract = Join-Path $work "x"
    Expand-Archive -Path $zip -DestinationPath $extract
    $src = Join-Path $extract $name
    if (-not (Test-Path (Join-Path $src "kortex.exe"))) { Fail "archive does not contain kortex.exe" }
    # Nothing may have been extracted outside the folder we created.
    $resolvedRoot = (Resolve-Path $extract).Path
    foreach ($item in Get-ChildItem -Recurse -Force $extract) {
        if (-not $item.FullName.StartsWith($resolvedRoot, [StringComparison]::OrdinalIgnoreCase)) { Fail "archive contains unsafe paths; nothing was installed" }
    }

    New-Item -ItemType Directory -Force -Path $installDir | Out-Null
    function Install-Binary($file) {
        $dest = Join-Path $installDir $file
        $staged = "$dest.new"
        Copy-Item -Force (Join-Path $src $file) $staged
        try {
            Move-Item -Force $staged $dest
        } catch {
            Remove-Item -Force -ErrorAction SilentlyContinue $staged
            Fail "could not replace $dest (is Kortex running? close it and run the installer again)"
        }
        Write-Host "Installed $dest"
    }
    Install-Binary "kortex.exe"
    if ($env:KORTEX_NO_VIEWER -ne "1" -and (Test-Path (Join-Path $src "kortex-viewer.exe"))) { Install-Binary "kortex-viewer.exe" }
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $work
}

if ($env:KORTEX_NO_MODIFY_PATH -ne "1") {
    $current = [Environment]::GetEnvironmentVariable("Path", "User")
    $parts = if ($current) { $current -split ";" } else { @() }
    if (-not ($parts | Where-Object { $_.TrimEnd("\") -ieq $installDir.TrimEnd("\") })) {
        [Environment]::SetEnvironmentVariable("Path", (($parts + $installDir) | Where-Object { $_ }) -join ";", "User")
        Write-Host "Added $installDir to your user PATH (open a new terminal to pick it up)."
    }
    if (-not (($env:Path -split ";") | Where-Object { $_.TrimEnd("\") -ieq $installDir.TrimEnd("\") })) { $env:Path = "$env:Path;$installDir" }
} else {
    Write-Host "Add $installDir to your PATH to run kortex from anywhere."
}

$kortex = Join-Path $installDir "kortex.exe"
try { $versionText = (& $kortex --version) } catch { Fail "the installed binary does not run on this system" }
Write-Host "$versionText is ready."

if ($env:KORTEX_NO_SETUP -ne "1") {
    Write-Host ""
    Write-Host "Registering Kortex with the AI coding tools found on this computer (kortex setup)..."
    Write-Host "(Existing settings are backed up as *.kortex-backup; set `$env:KORTEX_NO_SETUP = '1' to skip this.)"
    & $kortex setup
    if ($LASTEXITCODE -ne 0) { Write-Warning "'kortex setup' did not finish; run it again later, or 'kortex setup --dry-run' to see what it would change." }
}

Write-Host @"

Done. Next steps (in a new terminal if kortex is not found yet):
  cd C:\path\to\your\project
  kortex index .        # build the knowledge graph (local, nothing is uploaded)
  kortex view           # open the graph explorer
Upgrade by running the installer again. Uninstall: `$env:KORTEX_UNINSTALL = "1"` then run it.
"@
