# Keebye — local Windows build (run this ON the Windows machine).
#
# Mirrors the macOS local-build philosophy: builds are done on your machine,
# never in CI (CI minutes are expensive). Produces the release installers
# (NSIS .exe + MSI) under src-tauri\target\release\bundle\.
#
# Usage (from the repo root, in PowerShell):
#   pwsh -ExecutionPolicy Bypass -File scripts\build-windows.ps1
# or just:
#   .\scripts\build-windows.ps1
#
# The build is UNSIGNED — SmartScreen will warn when the installer runs; that
# is expected until Windows code-signing is configured.

$ErrorActionPreference = 'Stop'

function Section($msg) { Write-Host "`n=== $msg ===" -ForegroundColor Cyan }
function Ok($msg)      { Write-Host "  [ok] $msg" -ForegroundColor Green }
function Warn($msg)    { Write-Host "  [warn] $msg" -ForegroundColor Yellow }
function Fail($msg)    { Write-Host "  [FAIL] $msg" -ForegroundColor Red; exit 1 }

# Run from the repo root regardless of where the script is invoked.
$RepoRoot = Split-Path -Parent $PSScriptRoot
Set-Location $RepoRoot

Write-Host "==============================================" -ForegroundColor Blue
Write-Host "  Keebye - local Windows builder" -ForegroundColor Blue
Write-Host "==============================================" -ForegroundColor Blue

# --- Prerequisites --------------------------------------------------------
# The native deps that need each tool:
#   cargo/rustc  - the Rust build (MSVC toolchain)
#   node/npm     - the frontend (Vite + tsc)
#   cmake        - llama.cpp (LLM polish)
#   perl + nasm  - vendored OpenSSL, which backs SQLCipher (encrypted history DB)
# MSVC (cl.exe) + the Windows SDK come from Visual Studio Build Tools; tauri
# finds them via vswhere, so we only warn if cl isn't already on PATH.
Section "Checking prerequisites"

function Need($cmd, $hint) {
  $found = Get-Command $cmd -ErrorAction SilentlyContinue
  if ($found) { Ok "$cmd -> $($found.Source)" }
  else { Fail "$cmd not found. $hint" }
}

Need rustup "Install Rust via https://rustup.rs"
# Use the Cargo output layout that ort-sys rc.12 expects for the Windows DLL.
# Scope it to the build. Do not change the user's default Rust version.
$env:RUSTUP_TOOLCHAIN = "1.97.1-x86_64-pc-windows-msvc"
rustup toolchain install $env:RUSTUP_TOOLCHAIN --profile minimal --no-self-update
if ($LASTEXITCODE -ne 0) { Fail "Could not install the Windows Rust toolchain." }
Need cargo "Install Rust (MSVC) via https://rustup.rs"
Need npm   "Install Node.js LTS: https://nodejs.org (or 'winget install OpenJS.NodeJS.LTS')"
Need cmake "Install CMake: 'winget install Kitware.CMake' (needed for llama.cpp)"
Need perl  "Install Strawberry Perl: 'winget install StrawberryPerl.StrawberryPerl' (needed for vendored OpenSSL)"
Need nasm  "Install NASM: 'winget install NASM.NASM' and add it to PATH (needed for vendored OpenSSL)"

# MSVC toolchain (soft check — tauri locates it via vswhere even if not on PATH).
if (Get-Command cl -ErrorAction SilentlyContinue) {
  Ok "cl.exe (MSVC) on PATH"
} else {
  Warn "cl.exe not on PATH. Ensure Visual Studio Build Tools with the 'Desktop development with C++' workload (MSVC + Windows SDK) is installed. Running from a 'Developer PowerShell for VS' avoids PATH surprises."
}

# Confirm the MSVC Rust target is installed.
$targets = (rustup target list --installed) 2>$null
if ($targets -match 'x86_64-pc-windows-msvc') {
  Ok "rust target x86_64-pc-windows-msvc"
} else {
  Warn "x86_64-pc-windows-msvc target not detected; adding it."
  rustup target add x86_64-pc-windows-msvc
}

# --- Frontend deps --------------------------------------------------------
Section "Installing frontend dependencies (npm install)"
npm install
Ok "npm dependencies installed"

# --- Build ----------------------------------------------------------------
# `npm run tauri build` compiles the frontend (tsc + vite) and the Rust bundle,
# emitting the NSIS .exe and MSI (bundle targets = "all"). The first build
# compiles vendored OpenSSL + SQLCipher + llama.cpp, so expect several minutes.
Section "Building release installers (npm run tauri build)"
Write-Host "  (first build compiles OpenSSL/SQLCipher/llama.cpp - this takes a while)" -ForegroundColor DarkGray
npm run tauri build
Ok "build complete"

# --- Output ---------------------------------------------------------------
Section "Output"
$bundle = Join-Path $RepoRoot 'src-tauri\target\release\bundle'
$installers = @()
foreach ($sub in @('nsis', 'msi')) {
  $dir = Join-Path $bundle $sub
  if (Test-Path $dir) {
    $installers += Get-ChildItem -Path $dir -Include *.exe, *.msi -File -Recurse -ErrorAction SilentlyContinue
  }
}
if ($installers.Count -gt 0) {
  foreach ($f in $installers) { Write-Host "  $($f.FullName)" -ForegroundColor Green }
} else {
  Warn "No installers found under $bundle - check the build output above."
}
Write-Host "`nDone. The installer is UNSIGNED (SmartScreen will warn on first run)." -ForegroundColor Blue
