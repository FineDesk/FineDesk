<#
.SYNOPSIS
  Canonical single-entry FineDesk release builder (`npm run release:build`).
  Always injects the official built-in relay URL, builds the NSIS installer,
  packages Portable & Offline ZIP bundles (with `.portable` marker and SHA-256 verified
  upstream installers), updates `SHA256SUMS.txt` and `website/latest.json`, and runs
  the mandatory `scripts/verify-release.ps1` gate before declaring success.
  Compatible with Windows PowerShell 5.1.
#>
[CmdletBinding()]
param(
  [string]$RelayUrl = 'https://relay.finedesk.cc',
  [string]$Notes = '',
  [switch]$SkipGateTests
)

$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem

$repoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $repoRoot

try {
  $tauriJson = Get-Content (Join-Path $repoRoot 'src-tauri\tauri.conf.json') -Raw -Encoding UTF8 | ConvertFrom-Json
  $ver = $tauriJson.version.Trim()
  if ([string]::IsNullOrWhiteSpace($ver)) { throw "Empty version in src-tauri/tauri.conf.json" }

  Write-Host "=== Building FineDesk v$ver (Relay=$RelayUrl) ===" -ForegroundColor Cyan

  # 1. Force compile-time built-in relay URL so 8-digit pairing can never silently break
  $env:FINEDESK_DEFAULT_RELAY_URL = $RelayUrl

  # 1b. Stage & SHA-256 verify all 3 locked upstream installers into release-artifacts\upstream-cache
  #     BEFORE `tauri build --bundles nsis` so the NSIS setup.exe embeds all offline dependencies!
  $lock = Get-Content (Join-Path $repoRoot 'manifests\upstream-lock.json') -Raw -Encoding UTF8 | ConvertFrom-Json
  $upstreamCacheDir = Join-Path $repoRoot 'release-artifacts\upstream-cache'
  New-Item -ItemType Directory -Path $upstreamCacheDir -Force | Out-Null

  $extraCacheDirs = @(
    $env:FINEDESK_INSTALLER_CACHE_DIR,
    $upstreamCacheDir
  ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) } | Select-Object -Unique

  $existingOfflineZips = Get-ChildItem -Path (Join-Path $repoRoot 'release-artifacts') -Recurse -Filter 'FineDesk-*-Windows-x64-Offline.zip' -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending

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
      foreach ($oz in $existingOfflineZips) {
        $z = [System.IO.Compression.ZipFile]::OpenRead($oz.FullName)
        try {
          $entry = $z.GetEntry($comp.filename)
          if ($null -ne $entry) {
            [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $cacheTarget, $true)
            $ready = $true
            break
          }
        } finally { $z.Dispose() }
      }
    }
    if (-not $ready) {
      throw "Upstream installer '$($comp.filename)' not found in cache or prior Offline zip."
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
  $stagePortable = Join-Path $outDir '_stage_portable'
  $stageOffline  = Join-Path $outDir '_stage_offline'
  $utf8NoBom = New-Object System.Text.UTF8Encoding($false)

  New-Item -ItemType Directory -Path $outDir -Force | Out-Null
  Remove-Item -LiteralPath $stagePortable, $stageOffline -Recurse -Force -ErrorAction SilentlyContinue
  New-Item -ItemType Directory -Path $stagePortable, $stageOffline -Force | Out-Null

  # 3. Copy NSIS setup exe
  $nsisName = "FineDesk_${ver}_x64-setup.exe"
  $nsisSrc  = Join-Path $repoRoot "target\release\bundle\nsis\$nsisName"
  $nsisDst  = Join-Path $outDir $nsisName
  if (-not (Test-Path -LiteralPath $nsisSrc)) { throw "Expected NSIS installer not found: $nsisSrc" }
  Copy-Item -LiteralPath $nsisSrc -Destination $nsisDst -Force

  # 4. Prepare Portable staging (always includes `.portable` marker)
  $readmeText = @"
============================================================
FineDesk v$ver (GPL-3.0) — 使用说明
官网：https://finedesk.cc
开源：https://github.com/FineDesk/FineDesk
============================================================

【重要提示】
1. 请务必先将压缩包完整解压到固定目录（例如 D:\FineDeskApp\），
   再双击运行 FineDesk.exe！切勿在压缩包预览窗口中直接双击。
2. 压缩包内已附带 .portable 便携标记文件，自动更新模块会识别为
   便携模式，避免 NSIS 安装包误覆写你的绿色目录；如需升级，只需
   下载新版便携包覆盖 FineDesk.exe，原有配置不会丢失。
3. 首次运行若弹出蓝色 Windows SmartScreen「已保护你的电脑」，
   点击「更多信息」->「仍要运行」即可（可核对 SHA256SUMS.txt 或源码自编译）。

【使用提示】
- 锁屏自启守护：安装版已在安装时自动启用 FineDeskService 锁屏前守护服务；绿色版可在右上角「高级设置」或开启本机被控时一键启用。
- 远程开机（WoL）：点击顶部「远程开机」或设备卡片按钮即可体检或远程唤醒主机。
- 离线整合包：若目录内附带 Sunshine / Moonlight / Tailscale 安装包，将自动校验 SHA-256 并离线部署。
- 配置安全：设备列表与加密凭据保存在 %APPDATA%\FineDesk\，升级不会丢失配置。
"@

  Copy-Item -LiteralPath (Join-Path $repoRoot 'target\release\finedesk-app.exe') -Destination (Join-Path $stagePortable 'FineDesk.exe') -Force
  Copy-Item -LiteralPath (Join-Path $repoRoot 'LICENSE') -Destination (Join-Path $stagePortable 'LICENSE') -Force
  Copy-Item -LiteralPath (Join-Path $repoRoot 'THIRD_PARTY_NOTICES.md') -Destination (Join-Path $stagePortable 'THIRD_PARTY_NOTICES.md') -Force
  [System.IO.File]::WriteAllText((Join-Path $stagePortable '使用说明.txt'), $readmeText, $utf8NoBom)
  [System.IO.File]::WriteAllText((Join-Path $stagePortable '.portable'), "portable=true`n", $utf8NoBom)

  # 5. Prepare Offline staging (Portable + SHA-256 verified locked upstream installers from cache)
  Copy-Item -Path (Join-Path $stagePortable '*') -Destination $stageOffline -Force
  Copy-Item -LiteralPath (Join-Path $stagePortable '.portable') -Destination (Join-Path $stageOffline '.portable') -Force

  foreach ($prop in $lock.components.PSObject.Properties) {
    $comp = $prop.Value
    $srcPath  = Join-Path $upstreamCacheDir $comp.filename
    $destPath = Join-Path $stageOffline $comp.filename
    Copy-Item -LiteralPath $srcPath -Destination $destPath -Force
  }

  # 6. Build ZIP bundles
  $portName = "FineDesk-v${ver}-Windows-x64-Portable.zip"
  $offName  = "FineDesk-v${ver}-Windows-x64-Offline.zip"
  $portPath = Join-Path $outDir $portName
  $offPath  = Join-Path $outDir $offName
  Remove-Item -LiteralPath $portPath, $offPath -Force -ErrorAction SilentlyContinue
  [System.IO.Compression.ZipFile]::CreateFromDirectory($stagePortable, $portPath, [System.IO.Compression.CompressionLevel]::Optimal, $false)
  [System.IO.Compression.ZipFile]::CreateFromDirectory($stageOffline, $offPath, [System.IO.Compression.CompressionLevel]::Optimal, $false)
  Remove-Item -LiteralPath $stagePortable, $stageOffline -Recurse -Force

  # 7. Write SHA256SUMS.txt & update existing RELEASE_NOTES hashes if present
  $hNsis = (Get-FileHash -LiteralPath $nsisDst -Algorithm SHA256).Hash.ToLowerInvariant()
  $hOff  = (Get-FileHash -LiteralPath $offPath -Algorithm SHA256).Hash.ToLowerInvariant()
  $hPort = (Get-FileHash -LiteralPath $portPath -Algorithm SHA256).Hash.ToLowerInvariant()
  $sumsText = "$hNsis  $nsisName`n$hOff  $offName`n$hPort  $portName`n"
  [System.IO.File]::WriteAllText((Join-Path $outDir 'SHA256SUMS.txt'), $sumsText, $utf8NoBom)

  $rnPath = Join-Path $outDir "RELEASE_NOTES_v${ver}.md"
  if (Test-Path -LiteralPath $rnPath) {
    $rn = [System.IO.File]::ReadAllText($rnPath, $utf8NoBom)
    $rn = [regex]::Replace($rn, "[0-9a-f]{64}  $([regex]::Escape($nsisName))", "$hNsis  $nsisName")
    $rn = [regex]::Replace($rn, "[0-9a-f]{64}  $([regex]::Escape($offName))", "$hOff  $offName")
    $rn = [regex]::Replace($rn, "[0-9a-f]{64}  $([regex]::Escape($portName))", "$hPort  $portName")
    [System.IO.File]::WriteAllText($rnPath, $rn, $utf8NoBom)
  }

  # 8. Populate website/latest.json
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

  # 9. Mandatory final verification gate (runs AFTER latest.json update!)
  $gateArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $repoRoot 'scripts\verify-release.ps1'), '-RequirePopulatedManifest')
  if ($SkipGateTests) { $gateArgs += '-SkipTests' }
  & powershell.exe @gateArgs
  if ($LASTEXITCODE -ne 0) { throw "Release gate FAILED — do NOT ship!" }

  Write-Host "=== FineDesk v$ver build & release gate PASSED ===" -ForegroundColor Green
} finally {
  Pop-Location
}
