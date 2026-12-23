# Run in a disposable Windows job. Do not register an app on a developer's desktop.
param([ValidateSet("debug", "release")][string]$BuildProfile = "debug")

$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
  throw "This smoke test requires an isolated Windows runner."
}

Set-Location (Split-Path -Parent $PSScriptRoot)
$target = (Resolve-Path 'target').Path
$build = Join-Path $target $BuildProfile
$msi = @(Get-ChildItem "$build\bundle\msi\*.msi" -File)
$nsis = @(Get-ChildItem "$build\bundle\nsis\*.exe" -File)
if ($msi.Count -ne 1 -or $nsis.Count -ne 1) { throw 'Expected one installer of each type.' }
$version = (Get-Content 'src-tauri\tauri.conf.json' -Raw | ConvertFrom-Json).version
foreach ($file in @($msi[0], $nsis[0])) {
  if ($file.Name -notlike "*_${version}_x64*") { throw "$($file.Name) is not an installer of version $version." }
}

# An administrative extraction avoids making installer or registry changes.
$dest = Join-Path $env:RUNNER_TEMP "client-$([guid]::NewGuid())"
$extract = Start-Process msiexec.exe -ArgumentList @('/a', ('"{0}"' -f $msi[0].FullName), '/qn', ('TARGETDIR="{0}"' -f $dest)) -Wait -PassThru
if ($extract.ExitCode -ne 0) { throw "Cannot extract MSI ($($extract.ExitCode))." }
$binary = @(Get-ChildItem $dest -Recurse -File -Filter 'keebye*.exe')
if ($binary.Count -ne 1) { throw "Expected a single application in the MSI, found $($binary.Count)." }
$binary = $binary[0]
foreach ($file in @($nsis[0], $binary)) {
  $inside = "$($file.VersionInfo.ProductVersion)".Trim()
  if ($inside -ne $version) { throw "$($file.Name) contains version '$inside', not $version." }
}
$archive = 7z l -ba $nsis[0].FullName | Out-String
if ($LASTEXITCODE -ne 0 -or $archive -notmatch [regex]::Escape($binary.Name)) {
  throw 'NSIS archive does not list the app.'
}
Get-ChildItem "$build\*.dll" -File | ForEach-Object { Write-Host "Compiler output $($_.Name)" }
foreach ($name in @("onnxruntime.dll", "onnxruntime_providers_shared.dll", "DirectML.dll", "libiomp5md.dll")) {
  if (Test-Path -LiteralPath (Join-Path $build $name)) {
    if (!(Test-Path -LiteralPath (Join-Path $binary.DirectoryName $name)) -or $archive -notmatch [regex]::Escape($name)) {
      throw "Missing $name in packaged app."
    }
  }
}

# Record the runtime which actually shipped. No development copy of a DLL
# should rescue an installer that would not start on a user's machine.
$vswhere = Join-Path ([Environment]::GetFolderPath("ProgramFilesX86")) 'Microsoft Visual Studio\Installer\vswhere.exe'
$tool = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -find 'VC\Tools\MSVC\**\bin\Hostx64\x64\dumpbin.exe' | Select-Object -First 1
if (!$tool) { throw 'MSVC dependency inspector unavailable.' }
$dependencies = & $tool /nologo /dependents $binary.FullName
if ($LASTEXITCODE -ne 0) { throw 'Cannot inspect packaged Windows client.' }
$dependencies | Where-Object { $_ -match '\.dll\s*$' } | ForEach-Object { Write-Host "Application dependency $($_.Trim())" }
$debugRuntime = $dependencies -match '(?i)\b(?:ucrtbased|vcruntime\d+(?:_\d+)?d|msvcp\d+d)\.dll\b'

# This runner has Visual Studio and with it the C++ runtime. A user's PC may
# not. Every copy that the app or a DLL beside it imports has to be packaged.
$packaged = @(Get-ChildItem $binary.DirectoryName -File | Where-Object { $_.Extension -in '.exe', '.dll' })
foreach ($file in $packaged) {
  $imports = & $tool /nologo /dependents $file.FullName
  if ($LASTEXITCODE -ne 0) { throw "Cannot inspect $($file.Name)." }
  $needed = @($imports | ForEach-Object { $_.Trim() } | Where-Object { $_ -match '^(?:msvcp|vcruntime|concrt)\d\w*\.dll$' })
  foreach ($name in $needed) {
    if (!(Test-Path -LiteralPath (Join-Path $binary.DirectoryName $name)) -or $archive -notmatch [regex]::Escape($name)) {
      throw "$($file.Name) needs $name, which is missing from the packaged app."
    }
  }
}

# The test step adds debug/ to PATH for Cargo tests. A user won't have it.
$env:PATH = ($env:PATH.Split(';') | Where-Object { $_ -notlike "$target\*" }) -join ';'

# GUI-subsystem binaries can lose standard streams on Windows. Use the exact
# executable an agent would launch from the MSI. Initialization and discovery
# must work without the GUI, a listener, a subscription or a model download.
$bridge = [System.Diagnostics.Process]::new()
$info = $bridge.StartInfo
$info.FileName = $binary.FullName
$info.WorkingDirectory = $binary.DirectoryName
$info.ArgumentList.Add("mcp")
$info.UseShellExecute = $false
$info.CreateNoWindow = $true
$info.RedirectStandardInput = $true
$info.RedirectStandardOutput = $true
$info.RedirectStandardError = $true
$info.StandardInputEncoding = [System.Text.UTF8Encoding]::new($false)
$info.Environment['KEEBYE_ASK_FILE'] = Join-Path $dest 'unregistered.json'
try {
  if (!$bridge.Start()) { throw "Cannot start the packaged voice tool." }
  $out = $bridge.StandardOutput.ReadToEndAsync()
  $err = $bridge.StandardError.ReadToEndAsync()
  $bridge.StandardInput.WriteLine('{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"client-check","version":"1"}}}')
  $bridge.StandardInput.WriteLine('{"jsonrpc":"2.0","method":"notifications/initialized"}')
  $bridge.StandardInput.WriteLine('{"jsonrpc":"2.0","id":2,"method":"tools/list"}')
  $bridge.StandardInput.Close()
  if (!$bridge.WaitForExit(15000)) {
    $bridge.Kill($true)
    throw 'The packaged voice tool did not exit after EOF.'
  }
  if ($bridge.ExitCode -ne 0) { throw "The packaged voice tool failed with status $($bridge.ExitCode)." }
  $lines = @($out.GetAwaiter().GetResult().Trim() -split '\r?\n' | ForEach-Object { ConvertFrom-Json -InputObject $_ })
  if ($lines.Count -ne 2 -or $lines[0].id -ne 1 -or $lines[0].result.protocolVersion -ne '2025-06-18' -or
      $lines[1].id -ne 2 -or $lines[1].result.tools.Count -ne 1 -or $lines[1].result.tools[0].name -ne 'ask_user_by_voice') {
    throw 'The packaged voice tool did not advertise its expected API.'
  }
  Write-Host "Voice tool handshake passed for the extracted $BuildProfile client."
} finally {
  $bridge.Dispose()
}

# Exercise the extracted runtime with the public recordings. The debug test
# harness is a separate process, copied next to the installed DLLs. Never add
# test code, speech weights, a login bypass or an extra flag to the client.
$tests = @(Get-ChildItem "$target\debug\deps\stt_fixture-*.exe" -File)
if ($tests.Count -ne 1) { throw "Expected one speech harness, found $($tests.Count)." }
$weights = Join-Path $env:RUNNER_TEMP "keebye-speech-$env:GITHUB_RUN_ATTEMPT"
$env:KEEBYE_MODEL_DIR = Join-Path $weights 'parakeet'
$env:KEEBYE_DECEMBER_DIR = Join-Path $weights 'december'
$env:KEEBYE_CANARY_DIR = Join-Path $weights 'canary'
$env:KEEBYE_CANARY_DECEMBER_DIR = Join-Path $weights 'canary_202612'
$probe = Join-Path $binary.DirectoryName 'speech-fixture.exe'
Copy-Item -LiteralPath $tests[0].FullName -Destination $probe -ErrorAction Stop
Push-Location -LiteralPath $binary.DirectoryName
try {
  $speech = & $probe --ignored --test-threads=1
  $speech | Write-Output
  if ($LASTEXITCODE -ne 0) { throw "Speech test failed with the extracted $BuildProfile runtime." }
  if (-not ($speech -match 'test result: ok\. 4 passed')) {
    throw "Expected all four models with the extracted $BuildProfile runtime."
  }
} finally {
  Pop-Location
  Remove-Item -LiteralPath $probe
}
Write-Host "Both Parakeet models and Canary passed beside the $BuildProfile MSI payload."

# A visible pill and the sign-in form can coexist. MainWindowTitle may pick
# either. Enumerate only windows owned by our child. Keep native diagnostics
# from a clean first launch, without touching sign-in or anyone's profile.
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class ClientWindows {
    delegate bool Callback(IntPtr window, IntPtr context);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback callback, IntPtr context);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int length);
    [DllImport("user32.dll")] static extern IntPtr GetDlgItem(IntPtr hwnd, int id);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)]
    static extern IntPtr SendMessageTimeout(IntPtr hwnd, uint msg, UIntPtr length, StringBuilder text,
        uint flags, uint ms, out UIntPtr result);
    public static string[] Titles(int child) {
        var titles = new List<string>();
        EnumWindows((hwnd, _) => {
            uint pid;
            GetWindowThreadProcessId(hwnd, out pid);
            if (pid != child || !IsWindowVisible(hwnd)) return true;
            var text = new StringBuilder(2048);
            GetWindowText(hwnd, text, text.Capacity);
            var title = text.ToString();
            if (title.Length > 0) titles.Add(title);
            if (title == "Microsoft Visual C++ Runtime Library") {
                var message = GetDlgItem(hwnd, 65535);
                UIntPtr copied;
                if (message != IntPtr.Zero && SendMessageTimeout(message, 13, (UIntPtr)2048u, text,
                    2, 500, out copied) != IntPtr.Zero && copied != UIntPtr.Zero) titles.Add(text.ToString());
            }
            return true;
        }, IntPtr.Zero);
        return titles.ToArray();
    }
}
'@

$env:RUST_BACKTRACE = '1'
$log = Join-Path $dest 'startup.txt'
$client = Start-Process -FilePath $binary.FullName -WorkingDirectory $binary.DirectoryName -PassThru -RedirectStandardError $log
try {
  $deadline = [DateTime]::UtcNow.AddSeconds(35)
  do {
    Start-Sleep -Milliseconds 250
    $client.Refresh()
    if ($client.HasExited) { throw "Desktop app exited ($($client.ExitCode)) before sign-in." }
    $titles = [ClientWindows]::Titles($client.Id)
    if ($titles -contains 'Microsoft Visual C++ Runtime Library') { break }
    if ($titles -contains 'Sign in to Keebye') {
      if ($debugRuntime) { throw "Packaged client imports a development runtime: $debugRuntime" }
      Write-Host 'The extracted application reached sign-in. Both installers list the client and speech dependencies.'
      return
    }
  } while ([DateTime]::UtcNow -lt $deadline)
  throw "Expected sign-in, got '$($titles -join ', ')'."
} finally {
  if (!$client.HasExited) { $client.Kill($true) }
  $null = $client.WaitForExit(5000)
  if (Test-Path $log) { Get-Content -Path $log -Tail 60 }
}
