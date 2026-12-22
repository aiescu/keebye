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

# An administrative extraction avoids making installer or registry changes.
$dest = Join-Path $env:RUNNER_TEMP "client-$([guid]::NewGuid())"
$extract = Start-Process msiexec.exe -ArgumentList @('/a', ('"{0}"' -f $msi[0].FullName), '/qn', ('TARGETDIR="{0}"' -f $dest)) -Wait -PassThru
if ($extract.ExitCode -ne 0) { throw "Cannot extract MSI ($($extract.ExitCode))." }
$binary = @(Get-ChildItem $dest -Recurse -File -Filter 'keebye*.exe')
if ($binary.Count -ne 1) { throw "Expected a single application in the MSI, found $($binary.Count)." }
$binary = $binary[0]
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

# The test step adds debug/ to PATH for Cargo tests. A user won't have it.
$env:PATH = ($env:PATH.Split(';') | Where-Object { $_ -notlike "$target\*" }) -join ';'

# Exercise the extracted runtime with the public recordings. The debug test
# harness is a separate process, copied next to the installed DLLs. Never add
# test code, speech weights, a login bypass or an extra flag to the client.
$tests = @(Get-ChildItem "$target\debug\deps\stt_fixture-*.exe" -File)
if ($tests.Count -ne 1) { throw "Expected one speech harness, found $($tests.Count)." }
$weights = Join-Path $env:RUNNER_TEMP "keebye-speech-$env:GITHUB_RUN_ATTEMPT"
$env:KEEBYE_MODEL_DIR = Join-Path $weights 'parakeet'
$env:KEEBYE_DECEMBER_DIR = Join-Path $weights 'december'
$env:KEEBYE_CANARY_DIR = Join-Path $weights 'canary'
$probe = Join-Path $binary.DirectoryName 'speech-fixture.exe'
Copy-Item -LiteralPath $tests[0].FullName -Destination $probe -ErrorAction Stop
Push-Location -LiteralPath $binary.DirectoryName
try {
  & $probe --ignored --test-threads=1
  if ($LASTEXITCODE -ne 0) { throw "Speech test failed with the extracted $BuildProfile runtime." }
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
