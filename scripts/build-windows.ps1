# Keebye — local Windows build (run this ON the Windows machine).
#
# Creates unsigned NSIS + MSI installers below Cargo's actual target directory.
# -Dev builds the separate debug client with bundled web assets for local checks.
#
# Usage (from the repo root, in PowerShell):
#   pwsh -ExecutionPolicy Bypass -File scripts\build-windows.ps1
# or just:
#   .\scripts\build-windows.ps1
#
# The build is UNSIGNED — SmartScreen will warn when the installer runs; that
# is expected until Windows code-signing is configured.

param([switch]$Dev)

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

# Windows does not include Microsoft's C++ runtime, and the app cannot start
# without it. Ship the release copies that Visual Studio offers for
# redistribution, never its debug_nonredist folder or a copy from System32.
$runtime = @("msvcp140.dll", "msvcp140_1.dll", "vcruntime140.dll", "vcruntime140_1.dll")
$redist = $null
$vswhere = Join-Path ([Environment]::GetFolderPath("ProgramFilesX86")) "Microsoft Visual Studio\Installer\vswhere.exe"
if (Test-Path -LiteralPath $vswhere) {
  $redist = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Redist\MSVC\*\x64\Microsoft.VC*.CRT\msvcp140.dll' |
    Get-Item |
    Sort-Object { [version]$_.Directory.Parent.Parent.Name } |
    Select-Object -Last 1 -ExpandProperty DirectoryName
}
foreach ($name in $runtime) {
  if (!$redist -or !(Test-Path -LiteralPath (Join-Path $redist $name) -PathType Leaf)) {
    Fail "$name not found in Visual Studio's redistributable files. Add the C++ redistributable update (Microsoft.VisualStudio.Component.VC.Redist.14.Latest) in the Visual Studio Installer."
  }
}
Ok "Visual C++ runtime -> $redist"

# Confirm the MSVC Rust target is installed.
$targets = (rustup target list --installed) 2>$null
if ($targets -match 'x86_64-pc-windows-msvc') {
  Ok "rust target x86_64-pc-windows-msvc"
} else {
  Warn "x86_64-pc-windows-msvc target not detected; adding it."
  rustup target add x86_64-pc-windows-msvc
  if ($LASTEXITCODE -ne 0) { Fail 'Could not add the Windows Rust target.' }
}

Section "Installing pinned frontend dependencies"
npm ci --no-fund --no-audit
if ($LASTEXITCODE -ne 0) { Fail "Frontend installation failed." }

$metadata = cargo metadata --format-version 1 --no-deps --locked
if ($LASTEXITCODE -ne 0) { Fail "Could not locate Cargo's target directory." }
$target = ($metadata | ConvertFrom-Json).target_directory
$profile = "release"
$flags = @("--no-sign", "--ci")
if ($Dev) {
  # Use the same MSVC runtime as cargo test. The CLI's static runtime
  # override mixes debug and release heaps with the native dependencies.
  $env:STATIC_VCRUNTIME = "false"
  $profile = "debug"
  $flags += @("--debug", "--config", "src-tauri/tauri.dev.conf.json")
}
$output = Join-Path $target $profile
$cli = Join-Path $RepoRoot "node_modules\.bin\tauri.cmd"
Section "Building the $profile desktop client"
& $cli build --no-bundle @flags
if ($LASTEXITCODE -ne 0) { Fail "Desktop build failed." }

# ort-sys places the Windows runtime beside the executable. Tauri resources
# must be named explicitly. Resolve them after the native build, so this also
# works on a clean machine and with a custom CARGO_TARGET_DIR.
$resources = @{}
foreach ($name in @("onnxruntime.dll", "onnxruntime_providers_shared.dll", "DirectML.dll", "libiomp5md.dll")) {
  $file = Join-Path $output $name
  if (Test-Path -LiteralPath $file -PathType Leaf) {
    $resources[$file.Replace('\', '/')] = $name
    Ok "Including $name"
  }
}
foreach ($name in $runtime) {
  $resources[(Join-Path $redist $name).Replace('\', '/')] = $name
  Ok "Including $name"
}
$bundle = @{createUpdaterArtifacts = $false; resources = $resources}
$config = Join-Path $output "keebye-unsigned-bundle.json"
[IO.File]::WriteAllText($config, (@{bundle = $bundle} | ConvertTo-Json -Depth 5))
Section "Creating NSIS and MSI installers"
& $cli bundle @flags --config $config --bundles nsis,msi
if ($LASTEXITCODE -ne 0) { Fail "Packaging failed." }

foreach ($item in @("nsis\*.exe", "msi\*.msi")) {
  $files = Get-ChildItem -Path (Join-Path $output "bundle\$item") -File
  if (!$files) { Fail "The builder produced no $item installer." }
  foreach ($file in $files) {
    Ok $file.FullName
    Write-Host "       SHA-256 $((Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLower())"
  }
}
Write-Host "These local installers are unsigned." -ForegroundColor DarkGray
