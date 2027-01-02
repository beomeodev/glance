# Offline PowerShell smoke test for the CMD launcher body. No CMD, network,
# Explorer, real executable, or hardware is involved.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '../scripts/Glance-Test.cmd'
$parts = foreach ($line in Get-Content -LiteralPath $source) {
    if ($line -match '^\s*"([^"]*)"(?: \^)?\s*$') { $Matches[1] }
}
$body = $parts -join ' '
if ([regex]::Matches($body, '&\s*\$exe\b').Count -ne 2) { throw 'Check Glance call sites.' }
$body = $body -replace '&\s*\$exe\b', 'Invoke-FixtureGlance $exe'
$errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseInput($body, [ref]$null, [ref]$errors)
if ($errors) { throw $errors }
# Fail closed if the production program gains an extra unmocked command.
$allowed = @(
    'Get-FileHash','Assert-GlanceFile','ConvertFrom-Json','Invoke-RestMethod','Invoke-WebRequest',
    'Join-Path','Write-Host','Test-Path','Expand-Archive','Remove-Item','Invoke-Item','Invoke-FixtureGlance'
)
foreach ($command in $ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.CommandAst] }, $true)) {
    if ($command.GetCommandName() -notin $allowed) {
        throw "Unexpected external command in launcher fixture: $command"
    }
}

function Invoke-RestMethod($Uri, [switch]$UseBasicParsing) {
    if ($Uri -notlike 'https://raw.githubusercontent.com/beomeodev/glance/master/scripts/windows-test.json*') { throw 'Unexpected manifest URL.' }
    $fixture.calls.Add('manifest')
    if ($fixture.offline) { throw 'Offline' }
    if ($fixture.json) { return ($fixture.manifest | ConvertTo-Json -Compress) }
    return [pscustomobject]$fixture.manifest
}

function Invoke-WebRequest($Uri, $OutFile, [switch]$UseBasicParsing) {
    if ($Uri -cne 'https://github.com/beomeodev/glance/releases/download/win-test-a34ec26/Glance-P2Check-win-x64-a34ec26.zip') { throw 'Unexpected release URL.' }
    $fixture.calls.Add('download')
    if ($fixture.corrupt) { Set-Content -LiteralPath $OutFile 'invalid zip' }
    else { Copy-Item -LiteralPath $fixture.zip -Destination $OutFile }
}

function Invoke-Item($LiteralPath) {
    $fixture.calls.Add('explore')
    if (!(Test-Path -LiteralPath (Join-Path $LiteralPath 'Glance-Recover.cmd'))) { throw 'No recovery file.' }
    $fixture.cache = $LiteralPath
}

function Invoke-FixtureGlance($Path) {
    if ((Get-FileHash -LiteralPath $Path).Hash -ne $fixture.good.exe) { throw 'Unverified executable.' }
    $fixture.calls.Add(($args -join ' '))
    if ($args[0] -eq 'preflight') { $global:LASTEXITCODE = $fixture.blocked }
    else { $global:LASTEXITCODE = $fixture.result }
}

function Assert-Run($Code, $Calls) {
    $fixture.calls.Clear()
    $global:LASTEXITCODE = 99
    $output = & $fixture.script *>&1
    if ($LASTEXITCODE -ne $Code -or ($fixture.calls -join ',') -cne $Calls) {
        throw "Expected $Code $Calls, got $LASTEXITCODE $($fixture.calls -join ','). $output"
    }
}

$root = Join-Path ([IO.Path]::GetTempPath()) "Glance fixture $([guid]::NewGuid())"
$original = $env:LOCALAPPDATA
try {
    $env:LOCALAPPDATA = Join-Path $root 'Local App Data'
    $payload = Join-Path $root 'payload'
    $null = New-Item -ItemType Directory -Path $payload, $env:LOCALAPPDATA
    $fixture = @{
        script = Join-Path $root 'launcher.ps1'
        zip = Join-Path $root 'fixture.zip'
        calls = [Collections.Generic.List[string]]::new()
        json = $false
        offline = $false
        corrupt = $false
        blocked = 0
        result = 0
    }
    [IO.File]::WriteAllText($fixture.script, $body)
    Set-Content -LiteralPath (Join-Path $payload 'glance.exe') 'dummy binary'
    Set-Content -LiteralPath (Join-Path $payload 'Glance-Recover.cmd') 'dummy recovery'
    [IO.Compression.ZipFile]::CreateFromDirectory($payload, $fixture.zip)
    $fixture.good = @{
        build = 'a34ec26'
        archive = 'Glance-P2Check-win-x64-a34ec26.zip'
        test = 'check-mode'
        sha256 = (Get-FileHash -LiteralPath $fixture.zip).Hash.ToLowerInvariant()
        exe = (Get-FileHash -LiteralPath (Join-Path $payload 'glance.exe')).Hash.ToLowerInvariant()
        recover = (Get-FileHash -LiteralPath (Join-Path $payload 'Glance-Recover.cmd')).Hash.ToLowerInvariant()
    }
    foreach ($bad in @(
        @{ archive = '../escape.zip' }
        @{ test = 'check-mode; exit 42' }
        @{ test = 'settings-cycle-request' }
        @{ sha256 = 'invalid' }
    )) {
        $fixture.manifest = $fixture.good.Clone()
        foreach ($name in $bad.Keys) { $fixture.manifest[$name] = $bad[$name] }
        Assert-Run 1 'manifest'
    }
    $fixture.manifest = $fixture.good
    $fixture.corrupt = $true
    Assert-Run 1 'manifest,download'
    $fixture.corrupt = $false
    $trial = 'preflight,explore,hold-test --confirm-1b7c --check-mode'
    Assert-Run 0 "manifest,download,$trial"
    $fixture.result = 3
    Assert-Run 3 "manifest,$trial"
    $fixture.manifest = $fixture.good.Clone()
    $fixture.manifest.test = 'light-test'
    $fixture.json = $true
    $fixture.result = 0
    Assert-Run 0 'manifest,preflight,explore,light-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-test'
    Assert-Run 0 'manifest,preflight,explore,mx-test --confirm-1b7c'
    $fixture.manifest.test = 'bolt-test'
    Assert-Run 0 'manifest,preflight,explore,bolt-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-live-test'
    $fixture.result = 3
    Assert-Run 3 'manifest,preflight,explore,mx-live-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-buttons-test'
    $fixture.result = 0
    Assert-Run 0 'manifest,preflight,explore,mx-buttons-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-actions-test'
    Assert-Run 0 'manifest,preflight,explore,mx-actions-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-repeat-test'
    Assert-Run 0 'manifest,preflight,explore,mx-repeat-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-input-test'
    Assert-Run 0 'manifest,preflight,explore,mx-input-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-wheel-test'
    Assert-Run 0 'manifest,preflight,explore,mx-wheel-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-scroll-test'
    Assert-Run 0 'manifest,preflight,explore,mx-scroll-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-batch-test'
    Assert-Run 0 'manifest,preflight,explore,mx-batch-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-cycle-test'
    Assert-Run 0 'manifest,preflight,explore,mx-cycle-test --confirm-1b7c'
    $fixture.manifest.test = 'mx-temp-test'
    Assert-Run 0 'manifest,preflight,explore,mx-temp-test --confirm-1b7c'
    $fixture.manifest.test = 'status-test'
    Assert-Run 0 'manifest,preflight,explore,status-test --confirm-1b7c'
    $fixture.manifest.test = 'live-test'
    Assert-Run 0 'manifest,preflight,explore,live-test --confirm-1b7c'
    $fixture.manifest.test = 'focus-test'
    Assert-Run 0 'manifest,preflight,explore,focus-test --confirm-1b7c'
    $fixture.manifest.test = 'keys-test'
    Assert-Run 0 'manifest,preflight,explore,keys-test --confirm-1b7c'
    $fixture.manifest.test = 'apps-test'
    Assert-Run 0 'manifest,preflight,explore,apps-test --confirm-1b7c'
    $fixture.manifest.test = 'shortcuts-test'
    Assert-Run 0 'manifest,preflight,explore,shortcuts-test --confirm-1b7c'
    $fixture.manifest.test = 'terminal-test'
    Assert-Run 0 'manifest,preflight,explore,terminal-test --confirm-1b7c'
    $fixture.manifest.test = 'instance-test'
    Assert-Run 0 'manifest,preflight,explore,instance-test --confirm-1b7c'
    $fixture.manifest.test = 'settings-cycle-test'
    Assert-Run 0 'manifest,preflight,explore,settings-cycle-test --confirm-1b7c'
    $fixture.manifest.test = 'settings-test'
    Assert-Run 0 'manifest,preflight,explore,settings-test --confirm-1b7c'
    $fixture.manifest.test = 'apply-test'
    Assert-Run 0 'manifest,preflight,explore,apply-test --confirm-1b7c'
    $fixture.manifest.test = 'tune-test'
    Assert-Run 0 'manifest,preflight,explore,tune-test --confirm-1b7c'
    $fixture.manifest.test = 'desk-test'
    Assert-Run 0 'manifest,preflight,explore,desk-test --confirm-1b7c'
    $fixture.manifest.test = 'mix-test'
    Assert-Run 0 'manifest,preflight,explore,mix-test --confirm-1b7c'
    $fixture.manifest.test = 'desktop-test'
    Assert-Run 0 'manifest,preflight,explore,desktop-test --confirm-1b7c'
    $fixture.manifest.test = 'resident-test'
    Assert-Run 0 'manifest,preflight,explore,resident-test --confirm-1b7c'
    $fixture.manifest.test = 'stability-test'
    Assert-Run 0 'manifest,preflight,explore,stability-test --confirm-1b7c'
    $fixture.manifest.test = 'pilot-test'
    Assert-Run 0 'manifest,preflight,explore,pilot-test --confirm-1b7c'
    $fixture.manifest.test = 'tray-test'
    Assert-Run 0 'manifest,preflight,explore,tray-test --confirm-1b7c'
    $fixture.manifest.test = 'pane-test'
    Assert-Run 0 'manifest,preflight,explore,pane-test --confirm-1b7c'
    $fixture.manifest = $fixture.good
    $fixture.json = $false
    $fixture.blocked = 1
    Assert-Run 1 'manifest,preflight'
    $fixture.offline = $true
    Assert-Run 1 'manifest'
    $fixture.offline = $false
    $fixture.blocked = 0
    $binary = Join-Path $fixture.cache 'glance.exe'
    Set-Content -LiteralPath $binary 'tampered'
    Assert-Run 1 'manifest'
    Copy-Item -LiteralPath (Join-Path $payload 'glance.exe') -Destination $binary -Force
    Remove-Item -LiteralPath (Join-Path $fixture.cache 'Glance-Recover.cmd')
    Assert-Run 1 'manifest'
    'PASS - 44 offline launcher cases: validation, download, cache, recovery, preflight and exit codes'
} finally {
    $env:LOCALAPPDATA = $original
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
