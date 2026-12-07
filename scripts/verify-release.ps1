<#
.SYNOPSIS
  FineDesk Regression & Release Gate (`npm run gate`).
  Fails fast (non-zero exit code) on ANY regression across version sync, privacy hygiene,
  compiled binary contracts, release bundle integrity, TypeScript, or Rust workspace tests.
  Compatible with Windows PowerShell 5.1.
#>
[CmdletBinding()]
param(
  [switch]$SkipTests,
  [switch]$RequirePopulatedManifest,
  [switch]$CheckDesktopFree
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

$failures = New-Object System.Collections.Generic.List[string]
$passes   = New-Object System.Collections.Generic.List[string]

function Pass([string]$msg) {
  $passes.Add($msg)
  Write-Host "[PASS] $msg" -ForegroundColor Green
}

function Fail([string]$msg) {
  $failures.Add($msg)
  Write-Host "[FAIL] $msg" -ForegroundColor Red
}

function Check([bool]$cond, [string]$passMsg, [string]$failMsg) {
  if ($cond) { Pass $passMsg } else { Fail $failMsg }
}

try {
  Write-Host "=== FineDesk Release & Regression Gate ===" -ForegroundColor Cyan

  # 1. Version consistency across Cargo.toml, package.json, tauri.conf.json, website/latest.json
  $pkgJson   = Get-Content (Join-Path $repoRoot 'package.json') -Raw -Encoding UTF8 | ConvertFrom-Json
  $tauriJson = Get-Content (Join-Path $repoRoot 'src-tauri\tauri.conf.json') -Raw -Encoding UTF8 | ConvertFrom-Json
  $latestJson = Get-Content (Join-Path $repoRoot 'website\latest.json') -Raw -Encoding UTF8 | ConvertFrom-Json
  $cargoText = Get-Content (Join-Path $repoRoot 'Cargo.toml') -Raw -Encoding UTF8
  $cargoVerMatch = [regex]::Match($cargoText, '(?m)^\s*version\s*=\s*"([^"]+)"')
  $cargoVer = if ($cargoVerMatch.Success) { $cargoVerMatch.Groups[1].Value } else { '<missing>' }

  $ver = $tauriJson.version
  $verSynced = ($pkgJson.version -eq $ver) -and ($cargoVer -eq $ver) -and ($latestJson.version -eq $ver)
  Check $verSynced `
    "Version synced across Cargo.toml / package.json / tauri.conf.json / website/latest.json ($ver)" `
    "Version mismatch: Cargo=$cargoVer, package.json=$($pkgJson.version), tauri.conf.json=$ver, latest.json=$($latestJson.version)"

  # 2. Privacy leak audit across tracked source trees
  $privacyPattern = '100\.68\.249\.16|100\.82\.79\.82|192\.168\.1\.50|10\.193\.1\.148|DESKTOP-F3VHU6G|RemoteHost\\installers|\bFANG\b'
  $scanFiles = @()
  foreach ($dir in @('crates', 'src-tauri\src', 'src', 'server')) {
    $full = Join-Path $repoRoot $dir
    if (Test-Path -LiteralPath $full) {
      $scanFiles += Get-ChildItem -LiteralPath $full -Recurse -File -Include *.rs,*.ts,*.tsx,*.js,*.json,*.md |
        Where-Object { $_.FullName -notmatch '\\(node_modules|target|dist|\.wrangler)\\' }
    }
  }
  $privacyHits = $scanFiles | Select-String -Pattern $privacyPattern -ErrorAction SilentlyContinue
  Check ($null -eq $privacyHits -or @($privacyHits).Count -eq 0) `
    "Privacy audit: 0 personal IP / hostname / dev-path leaks in source trees ($($scanFiles.Count) files scanned)" `
    "Privacy audit FAILED: found leaks -> $((@($privacyHits) | Select-Object -First 3 | ForEach-Object { "$($_.Filename):$($_.LineNumber)" }) -join ', ')"

  # 3. Stale UI terminology guard (prevent old labels creeping back)
  $staleLabelHits = Get-ChildItem -LiteralPath (Join-Path $repoRoot 'src') -Recurse -File -Include *.ts,*.tsx |
    Select-String -Pattern '高级诊断' -ErrorAction SilentlyContinue
  Check ($null -eq $staleLabelHits -or @($staleLabelHits).Count -eq 0) `
    "UI terminology guard: 0 stale '高级诊断' strings in src/" `
    "UI terminology guard FAILED: stale '高级诊断' found in $((@($staleLabelHits) | ForEach-Object { "$($_.Filename):$($_.LineNumber)" }) -join ', ')"

  # 4. Compiled release binary contract check
  $binPath = Join-Path $repoRoot 'target\release\finedesk-app.exe'
  if (Test-Path -LiteralPath $binPath -PathType Leaf) {
    $binBytes = [System.IO.File]::ReadAllBytes($binPath)
    $binAscii = [System.Text.Encoding]::ASCII.GetString($binBytes)
    Check ($binBytes.Length -gt 5MB) `
      "Release binary exists ($('{0:N2}' -f ($binBytes.Length / 1MB)) MiB)" `
      "Release binary unexpectedly small: $($binBytes.Length) bytes"
    Check ($binAscii.Contains('https://relay.finedesk.cc')) `
      "Binary contract: built-in relay 'https://relay.finedesk.cc' embedded" `
      "Binary contract FAILED: 'https://relay.finedesk.cc' missing from finedesk-app.exe!"
    Check ($binAscii.Contains('FineDesk/FineDesk')) `
      "Binary contract: GitHub repo 'FineDesk/FineDesk' embedded" `
      "Binary contract FAILED: 'FineDesk/FineDesk' missing from finedesk-app.exe!"
    Check ($binAscii.Contains("default-src 'self'")) `
      "Binary contract: hardened WebView2 CSP embedded" `
      "Binary contract FAILED: hardened CSP missing from finedesk-app.exe!"
    Check ($binAscii.Contains('https://finedesk.cc/latest.json')) `
      "Binary contract: accelerated updater fallback 'https://finedesk.cc/latest.json' embedded" `
      "Binary contract FAILED: 'https://finedesk.cc/latest.json' missing from finedesk-app.exe!"
    Check (-not [regex]::IsMatch($binAscii, '100\.68\.249\.16|100\.82\.79\.82|192\.168\.1\.50|10\.193\.1\.148|DESKTOP-F3VHU6G|RemoteHost\\installers')) `
      "Binary privacy audit: 0 personal IP / path strings inside finedesk-app.exe" `
      "Binary privacy audit FAILED: personal IP or dev path string found in finedesk-app.exe!"
  } else {
    Fail "Release binary not found at $binPath (run 'npm run release:build' or 'npm run build:app' first)"
  }

  # 5. Release artifacts & SHA256SUMS & website/latest.json verification
  $artDir = Join-Path $repoRoot "release-artifacts\v$ver"
  if (Test-Path -LiteralPath $artDir -PathType Container) {
    $nsisName = "FineDesk_${ver}_x64-setup.exe"
    $offName  = "FineDesk-v${ver}-Windows-x64-Offline.zip"
    $portName = "FineDesk-v${ver}-Windows-x64-Portable.zip"
    $nsisPath = Join-Path $artDir $nsisName
    $offPath  = Join-Path $artDir $offName
    $portPath = Join-Path $artDir $portName
    $sumsPath = Join-Path $artDir 'SHA256SUMS.txt'
    $rnPath   = Join-Path $artDir "RELEASE_NOTES_v${ver}.md"

    $allExist = (Test-Path $nsisPath) -and (Test-Path $offPath) -and (Test-Path $portPath) -and (Test-Path $sumsPath) -and (Test-Path $rnPath)
    Check $allExist `
      "Release folder release-artifacts/v$ver contains all 5 required files" `
      "Release folder release-artifacts/v$ver is missing one or more required files"

    if ($allExist) {
      # Verify every line in SHA256SUMS.txt
      $sumLines = Get-Content -LiteralPath $sumsPath -Encoding UTF8 | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
      $sumsOk = ($sumLines.Count -ge 3)
      foreach ($line in $sumLines) {
        if ($line -match '^([0-9a-fA-F]{64})\s+(.+)$') {
          $expHash = $matches[1].ToLowerInvariant()
          $fname = $matches[2].Trim()
          $fpath = Join-Path $artDir $fname
          if (-not (Test-Path -LiteralPath $fpath)) {
            $sumsOk = $false; Fail "SHA256SUMS references missing file: $fname"
          } else {
            $actHash = (Get-FileHash -LiteralPath $fpath -Algorithm SHA256).Hash.ToLowerInvariant()
            if ($actHash -ne $expHash) {
              $sumsOk = $false; Fail "SHA256 mismatch for $fname (expected $expHash, got $actHash)"
            }
          }
        } else {
          $sumsOk = $false; Fail "Malformed SHA256SUMS line: $line"
        }
      }
      if ($sumsOk) { Pass "SHA256SUMS.txt verified byte-exact against all $($sumLines.Count) artifacts" }

      # Verify NSIS installer is the full all-in-one offline installer (>80 MiB)
      $nsisItem = Get-Item -LiteralPath $nsisPath
      Check ($nsisItem.Length -gt 80MB) `
        "Full all-in-one NSIS installer embeds offline dependencies ($('{0:N1}' -f ($nsisItem.Length / 1MB)) MiB)" `
        "NSIS installer unexpectedly small ($('{0:N1}' -f ($nsisItem.Length / 1MB)) MiB) — offline dependencies missing!"

      # Verify website/latest.json matches NSIS setup
      $nsisHash = (Get-FileHash -LiteralPath $nsisPath -Algorithm SHA256).Hash.ToLowerInvariant()
      $winPlat = $latestJson.platforms.'windows-x86_64'
      $manifestMatches = ($winPlat.sha256 -eq $nsisHash) -and ([int64]$winPlat.size_bytes -eq $nsisItem.Length)
      if ($RequirePopulatedManifest -or (-not [string]::IsNullOrEmpty($winPlat.sha256))) {
        Check $manifestMatches `
          "website/latest.json sha256 & size_bytes match $nsisName ($($nsisItem.Length) B)" `
          "website/latest.json mismatch vs $nsisName (manifest=$($winPlat.sha256)/$($winPlat.size_bytes), actual=$nsisHash/$($nsisItem.Length))"
      } else {
        Pass "website/latest.json is in safe empty-placeholder state"
      }

      # Verify Portable ZIP contents (must contain .portable!)
      $zPort = [System.IO.Compression.ZipFile]::OpenRead($portPath)
      try {
        $portEntries = @($zPort.Entries | ForEach-Object { $_.FullName })
        $reqPort = @('.portable', 'FineDesk.exe', 'LICENSE', 'THIRD_PARTY_NOTICES.md', '使用说明.txt')
        $missingPort = @($reqPort | Where-Object { $portEntries -notcontains $_ })
        Check ($missingPort.Count -eq 0) `
          "Portable ZIP layout valid (.portable + FineDesk.exe + licenses + readme)" `
          "Portable ZIP missing entries: $($missingPort -join ', ')"
      } finally { $zPort.Dispose() }

      # Verify Offline ZIP contents (Portable + all 3 locked upstream installers with exact byte size)
      $lock = Get-Content (Join-Path $repoRoot 'manifests\upstream-lock.json') -Raw -Encoding UTF8 | ConvertFrom-Json
      $zOff = [System.IO.Compression.ZipFile]::OpenRead($offPath)
      try {
        $offOk = $true
        foreach ($req in @('.portable', 'FineDesk.exe', 'LICENSE', 'THIRD_PARTY_NOTICES.md', '使用说明.txt')) {
          if ($null -eq $zOff.GetEntry($req)) { $offOk = $false; Fail "Offline ZIP missing $req" }
        }
        foreach ($prop in $lock.components.PSObject.Properties) {
          $c = $prop.Value
          $e = $zOff.GetEntry($c.filename)
          if ($null -eq $e) {
            $offOk = $false; Fail "Offline ZIP missing upstream installer: $($c.filename)"
          } elseif ([int64]$e.Length -ne [int64]$c.size_bytes) {
            $offOk = $false; Fail "Offline ZIP upstream size mismatch for $($c.filename): $($e.Length) vs $($c.size_bytes)"
          }
        }
        $compCount = @($lock.components.PSObject.Properties).Count
        $hasVbcable = $null -ne $zOff.GetEntry('VBCABLE_Driver_Pack46.zip')
        if ($hasVbcable) {
          $offOk = $false; Fail "License compliance FAILED: VBCABLE_Driver_Pack46.zip must NOT be bundled in public Offline ZIP"
        }
        if ($offOk) { Pass "Offline ZIP layout & $compCount locked open-source upstream installers verified (no bundled VB-CABLE)" }
      } finally { $zOff.Dispose() }

      # Verify upstream-cache only contains locked open-source installers (no VB-CABLE leaked into NSIS glob)
      $cacheDir = Join-Path $repoRoot 'release-artifacts\upstream-cache'
      $strayVbcable = Test-Path -LiteralPath (Join-Path $cacheDir 'VBCABLE_Driver_Pack46.zip')
      Check (-not $strayVbcable) `
        "License compliance: upstream-cache contains no bundled VB-CABLE archive" `
        "License compliance FAILED: VBCABLE_Driver_Pack46.zip still present in release-artifacts/upstream-cache"
    }
  } else {
    Write-Host "[INFO] release-artifacts/v$ver not present yet; skipping bundle checks." -ForegroundColor Yellow
  }

  # 6. TypeScript & full Rust workspace tests (MUST run AFTER latest.json / source updates)
  if (-not $SkipTests) {
    Write-Host "Running tsc --noEmit ..." -ForegroundColor DarkCyan
    & npx.cmd tsc --noEmit
    Check ($LASTEXITCODE -eq 0) "TypeScript check (tsc --noEmit) passed" "TypeScript check FAILED (exit $LASTEXITCODE)"

    Write-Host "Running cargo test --workspace --quiet ..." -ForegroundColor DarkCyan
    & cargo test --workspace --quiet
    Check ($LASTEXITCODE -eq 0) "Rust workspace tests (cargo test --workspace) passed" "Rust workspace tests FAILED (exit $LASTEXITCODE)"
  }

  # 7. Optional check: ensure no stray hidden-desktop FineDesk process is holding single-instance mutex
  if ($CheckDesktopFree) {
    $running = @(Get-Process -Name '*finedesk*' -ErrorAction SilentlyContinue)
    Check ($running.Count -eq 0) `
      "No stray FineDesk process holding single-instance lock" `
      "Found $($running.Count) running FineDesk process(es): $(($running | ForEach-Object { $_.Id }) -join ', ')"
  }

  Write-Host ""
  Write-Host ("=== Gate Summary: {0} passed, {1} failed ===" -f $passes.Count, $failures.Count) -ForegroundColor $(if ($failures.Count -eq 0) { 'Green' } else { 'Red' })
  if ($failures.Count -gt 0) {
    exit 1
  }
  exit 0
} finally {
  Pop-Location
}
