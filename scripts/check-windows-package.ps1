# Run in a disposable Windows job. Do not register an app on a developer's desktop.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:RUNNER_OS -ne 'Windows') {
  throw "This smoke test requires an isolated Windows runner."
}

Set-Location (Split-Path -Parent $PSScriptRoot)
$build = (Resolve-Path 'target\debug').Path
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

# The test step adds debug/ to PATH for Cargo tests. A user won't have it.
$env:PATH = ($env:PATH.Split(';') | Where-Object { $_ -notlike "$build*" }) -join ';'
$client = Start-Process -FilePath $binary.FullName -WorkingDirectory $binary.DirectoryName -PassThru
try {
  $deadline = [DateTime]::UtcNow.AddSeconds(35)
  do {
    Start-Sleep -Milliseconds 250
    $client.Refresh()
    if ($client.HasExited) { throw "Desktop app exited ($($client.ExitCode)) before sign-in." }
    if ($client.MainWindowTitle -eq "Sign in to Keebye") {
      Write-Host 'The extracted application reached sign-in. Both installers list the client and speech dependencies.'
      return
    }
  } while ([DateTime]::UtcNow -lt $deadline)
  throw "Expected sign-in, got '$($client.MainWindowTitle)'."
} finally {
  if (!$client.HasExited) { $client.Kill($true) }
}
