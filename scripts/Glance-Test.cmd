@echo off
setlocal EnableExtensions DisableDelayedExpansion
pushd "%SystemRoot%\System32" || exit /b 1
echo Glance - checking the Windows test build...
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -Command ^
  "$ErrorActionPreference = 'Stop'; $ProgressPreference = 'SilentlyContinue';" ^
  "function Assert-GlanceFile($file, $expected) {" ^
  "  if ((Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash -ne $expected) { throw 'SHA-256 mismatch. Test stopped.' }" ^
  "};" ^
  "try {" ^
  "  $uri = 'https://raw.githubusercontent.com/beomeodev/glance/master/scripts/windows-test.json?v=' + [guid]::NewGuid().ToString('N');" ^
  "  $m = Invoke-RestMethod -UseBasicParsing -Uri $uri -TimeoutSec 20;" ^
  "  if ($m -is [string]) { $m = ConvertFrom-Json -InputObject $m };" ^
  "  foreach ($field in 'build','archive','test','sha256','exe','recover') {" ^
  "    if ($m.$field -isnot [string]) { throw 'Invalid test manifest.' }" ^
  "  };" ^
  "  foreach ($digest in $m.sha256,$m.exe,$m.recover) {" ^
  "    if ($digest -cnotmatch '\A[0-9a-f]{64}\z') { throw 'Invalid test hash.' }" ^
  "  };" ^
  "  $id = $m.build;" ^
  "  if ($id -cnotmatch '\A[0-9a-f]{7,40}\z' -or $m.archive -cnotmatch ('\AGlance-[A-Za-z0-9-]{1,48}-win-x64-' + $id + '\.zip\z')) { throw 'Invalid build name.' };" ^
  "  if ($m.test -ceq 'check-mode') { $trial = @('hold-test','--confirm-1b7c','--check-mode') }" ^
  "  elseif ($m.test -cmatch '\A[a-z][a-z0-9-]{0,31}-test\z') { $trial = @($m.test,'--confirm-1b7c') }" ^
  "  else { throw 'Unsupported test.' };" ^
  "  $root = Join-Path $env:LOCALAPPDATA 'Glance\Tests';" ^
  "  $dir = Join-Path $root $id;" ^
  "  Write-Host ('Glance ' + $id + ' / ' + $m.test);" ^
  "  if (-not (Test-Path -LiteralPath $dir)) {" ^
  "    $stage = Join-Path $root ([guid]::NewGuid().ToString('N'));" ^
  "    [void][IO.Directory]::CreateDirectory($stage);" ^
  "    try {" ^
  "      $zip = Join-Path $stage 'build.zip'; $out = Join-Path $stage 'files';" ^
  "      $url = 'https://github.com/beomeodev/glance/releases/download/win-test-' + $id + '/' + $m.archive;" ^
  "      Write-Host 'Downloading the new test build...';" ^
  "      Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $zip -TimeoutSec 60;" ^
  "      Assert-GlanceFile $zip $m.sha256;" ^
  "      Expand-Archive -LiteralPath $zip -DestinationPath $out;" ^
  "      Assert-GlanceFile (Join-Path $out 'glance.exe') $m.exe;" ^
  "      Assert-GlanceFile (Join-Path $out 'Glance-Recover.cmd') $m.recover;" ^
  "      [IO.Directory]::Move($out, $dir);" ^
  "    } finally { Remove-Item -LiteralPath $stage -Recurse -Force }" ^
  "  };" ^
  "  $exe = Join-Path $dir 'glance.exe';" ^
  "  Assert-GlanceFile $exe $m.exe;" ^
  "  Assert-GlanceFile (Join-Path $dir 'Glance-Recover.cmd') $m.recover;" ^
  "  & $exe preflight; $code = $LASTEXITCODE;" ^
  "  if ($code -ne 0) { Write-Host 'Check the K100 connection. Quit iCUE or other RGB controllers normally before trying again.'; exit $code };" ^
  "  Write-Host 'Opening the folder with Glance-Recover.cmd. Confirm the test in the Glance window.';" ^
  "  Invoke-Item -LiteralPath $dir;" ^
  "  & $exe @trial; exit $LASTEXITCODE;" ^
  "} catch { Write-Host ('Stopped: ' + $_.Exception.Message); exit 1 }"
set "glance_code=%errorlevel%"
popd
echo ExitCode=%glance_code%
pause
exit /b %glance_code%
