<#
.SYNOPSIS
  Canonical single-entry FineDesk release builder (`npm run release:build`).
  Builds the single official all-in-one offline NSIS installer (`FineDesk_<ver>_x64-setup.exe`)
  with SHA-256 locked open-source upstream engines (Sunshine, Moonlight Portable, Tailscale),
  updates `SHA256SUMS.txt` and `website/latest.json`, and runs `scripts/verify-release.ps1`
  before declaring success. Compatible with Windows PowerShell 5.1.
#>
[CmdletBinding()]
param(
  [string]$RelayUrl = 'https://relay.finedesk.cc',
  [string]$Notes = '',
  [switch]$SkipGateTests
)

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

try {
  $tauriJson = Get-Content (Join-Path $repoRoot 'src-tauri\tauri.conf.json') -Raw -Encoding UTF8 | ConvertFrom-Json
  $ver = $tauriJson.version.Trim()
  if ([string]::IsNullOrWhiteSpace($ver)) { throw "Empty version in src-tauri/tauri.conf.json" }

  Write-Host "=== Building FineDesk v$ver Single All-in-One Installer (Relay=$RelayUrl) ===" -ForegroundColor Cyan

  # 1. Force compile-time built-in relay URL so 8-digit pairing can never silently break
  $env:FINEDESK_DEFAULT_RELAY_URL = $RelayUrl

  # 1b. Stage & SHA-256 verify all locked open-source upstream installers into release-artifacts\upstream-cache
  #     BEFORE `tauri build --bundles nsis` so the NSIS setup.exe embeds all offline dependencies.
  $lock = Get-Content (Join-Path $repoRoot 'manifests\upstream-lock.json') -Raw -Encoding UTF8 | ConvertFrom-Json
  $upstreamCacheDir = Join-Path $repoRoot 'release-artifacts\upstream-cache'
  New-Item -ItemType Directory -Path $upstreamCacheDir -Force | Out-Null

  $extraCacheDirs = @(
    $env:FINEDESK_INSTALLER_CACHE_DIR,
    $upstreamCacheDir
  ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) } | Select-Object -Unique

  foreach ($prop in $lock.components.PSObject.Properties) {
    $comp = $prop.Value
    $cacheTarget = Join-Path $upstreamCacheDir $comp.filename
    $ready = $false
    if (Test-Path -LiteralPath $cacheTarget -PathType Leaf) {
      $existingHash = (Get-FileHash -LiteralPath $cacheTarget -Algorithm SHA256).Hash.ToLowerInvariant()
      if ($existingHash -eq $comp.sha256.ToLowerInvariant()) {
        $ready = $true
      }
    }
    if (-not $ready) {
      foreach ($cd in $extraCacheDirs) {
        $cand = Join-Path $cd $comp.filename
        if ((Test-Path -LiteralPath $cand -PathType Leaf) -and ($cand -ne $cacheTarget)) {
          Copy-Item -LiteralPath $cand -Destination $cacheTarget -Force
          $ready = $true
          break
        }
      }
    }
    if (-not $ready) {
      throw "Upstream installer '$($comp.filename)' not found in release-artifacts/upstream-cache."
    }
    $actHash = (Get-FileHash -LiteralPath $cacheTarget -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actHash -ne $comp.sha256.ToLowerInvariant()) {
      throw "Upstream SHA-256 mismatch for $($comp.filename): expected $($comp.sha256), got $actHash"
    }
    Write-Host "  [OK] Upstream verified in cache: $($comp.filename)" -ForegroundColor DarkGray
  }

  # Prune any stray/unlisted files from upstream-cache so Tauri NSIS glob (`../release-artifacts/upstream-cache/*`)
  # NEVER embeds third-party freeware or non-locked binaries (e.g. VB-CABLE) into public releases.
  $allowedUpstreamNames = @($lock.components.PSObject.Properties | ForEach-Object { $_.Value.filename.ToLowerInvariant() })
  Get-ChildItem -LiteralPath $upstreamCacheDir -File -ErrorAction SilentlyContinue | ForEach-Object {
    if ($allowedUpstreamNames -notcontains $_.Name.ToLowerInvariant()) {
      Write-Host "  [PRUNE] Removing non-locked file from upstream-cache: $($_.Name)" -ForegroundColor Yellow
      Remove-Item -LiteralPath $_.FullName -Force
    }
  }

  # 2. Build frontend + Rust release binary + Full All-in-One NSIS installer (embeds installers\*)
  & npx.cmd tauri build --bundles nsis
  if ($LASTEXITCODE -ne 0) { throw "tauri build --bundles nsis failed (exit $LASTEXITCODE)" }

  $outDir = Join-Path $repoRoot "release-artifacts\v$ver"
  $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
  New-Item -ItemType Directory -Path $outDir -Force | Out-Null

  # Remove any legacy zip bundles from current version artifact folder (single-installer policy)
  Get-ChildItem -LiteralPath $outDir -Filter 'FineDesk-*-Windows-x64-*.zip' -File -ErrorAction SilentlyContinue | Remove-Item -Force

  # 3. Copy NSIS setup exe
  $nsisName = "FineDesk_${ver}_x64-setup.exe"
  $nsisSrc  = Join-Path $repoRoot "target\release\bundle\nsis\$nsisName"
  $nsisDst  = Join-Path $outDir $nsisName
  if (-not (Test-Path -LiteralPath $nsisSrc)) { throw "Expected NSIS installer not found: $nsisSrc" }
  Copy-Item -LiteralPath $nsisSrc -Destination $nsisDst -Force

  # 4. Write SHA256SUMS.txt & update existing RELEASE_NOTES hash if present
  $hNsis = (Get-FileHash -LiteralPath $nsisDst -Algorithm SHA256).Hash.ToLowerInvariant()
  $sumsText = "$hNsis  $nsisName`n"
  [System.IO.File]::WriteAllText((Join-Path $outDir 'SHA256SUMS.txt'), $sumsText, $utf8NoBom)

  $rnPath = Join-Path $outDir "RELEASE_NOTES_v${ver}.md"
  if (Test-Path -LiteralPath $rnPath) {
    $rn = [System.IO.File]::ReadAllText($rnPath, $utf8NoBom)
    $rn = [regex]::Replace($rn, "[0-9a-f]{64}  $([regex]::Escape($nsisName))", "$hNsis  $nsisName")
    [System.IO.File]::WriteAllText($rnPath, $rn, $utf8NoBom)
  }

  # 5. Populate website/latest.json
  $effectiveNotes = if ([string]::IsNullOrWhiteSpace($Notes)) {
    "FineDesk v${ver}：详见 GitHub Release 更新日志。"
  } else {
    $Notes
  }
  & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $repoRoot 'scripts\generate-latest-manifest.ps1') `
    -InstallerPath $nsisDst `
    -Version $ver `
    -ReleaseUrl "https://github.com/FineDesk/FineDesk/releases/tag/v$ver" `
    -Notes $effectiveNotes
  if ($LASTEXITCODE -ne 0) { throw "generate-latest-manifest.ps1 failed" }

  # 6. Mandatory final verification gate (runs AFTER latest.json update!)
  $gateArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $repoRoot 'scripts\verify-release.ps1'), '-RequirePopulatedManifest')
  if ($SkipGateTests) { $gateArgs += '-SkipTests' }
  & powershell.exe @gateArgs
  if ($LASTEXITCODE -ne 0) { throw "Release gate FAILED — do NOT ship!" }

  Write-Host "=== FineDesk v$ver build & release gate PASSED ===" -ForegroundColor Green
} finally {
  Pop-Location
}
