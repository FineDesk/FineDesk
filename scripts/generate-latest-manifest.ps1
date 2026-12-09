<#
.SYNOPSIS
  Generate or update `website/latest.json` (schema_version = 1) with exact SHA-256 and size_bytes
  from a built Windows installer artifact. Compatible with Windows PowerShell 5.1.
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)]
  [string]$InstallerPath,

  [Parameter(Mandatory = $true)]
  [string]$Version,

  [Parameter(Mandatory = $true)]
  [string]$ReleaseUrl,

  [string]$InstallerUrl = "",

  [string[]]$MirrorUrl = @(),

  [string]$Notes = "FineDesk v0.2.0: Windows Session 0 service guard, one-click SHA-256 auto-updater, and LAN + Relay Wake-on-LAN.",

  [bool]$Mandatory = $false,

  [ValidateSet("nsis_exe", "msi", "portable_zip")]
  [string]$InstallerKind = "nsis_exe",

  [string]$OutputPath = ""
)

$ErrorActionPreference = "Stop"

if (-not (Test-Path -LiteralPath $InstallerPath -PathType Leaf)) {
  throw "Installer file not found: $InstallerPath"
}

$cleanVersion = $Version.Trim().TrimStart('v', 'V')
if ([string]::IsNullOrWhiteSpace($cleanVersion)) {
  throw "Version cannot be empty."
}
$tag = "v$cleanVersion"

$cleanReleaseUrl = $ReleaseUrl.Trim()
if (-not $cleanReleaseUrl.StartsWith("https://")) {
  throw "ReleaseUrl must use https:// (got: $cleanReleaseUrl)"
}

$item = Get-Item -LiteralPath $InstallerPath
$sizeBytes = [int64]$item.Length
if ($sizeBytes -le 0) {
  throw "Installer file is empty: $InstallerPath"
}

$hashInfo = Get-FileHash -LiteralPath $InstallerPath -Algorithm SHA256
$sha256 = $hashInfo.Hash.ToLowerInvariant()
if ($sha256.Length -ne 64) {
  throw "Unexpected SHA-256 length: $($sha256.Length)"
}

$githubAssetUrl = "https://github.com/FineDesk/FineDesk/releases/download/$tag/$($item.Name)"
$effectiveInstallerUrl = $InstallerUrl.Trim()
if ([string]::IsNullOrWhiteSpace($effectiveInstallerUrl)) {
  $effectiveInstallerUrl = "https://dl.finedesk.cc/$tag/$($item.Name)"
}
if (-not $effectiveInstallerUrl.StartsWith("https://")) {
  throw "InstallerUrl must use https:// (got: $effectiveInstallerUrl)"
}

$mirrors = New-Object System.Collections.Generic.List[string]
if ($MirrorUrl.Count -eq 0 -and $effectiveInstallerUrl -ne $githubAssetUrl) {
  $mirrors.Add($githubAssetUrl)
}
foreach ($m in $MirrorUrl) {
  if (-not [string]::IsNullOrWhiteSpace($m)) {
    $trimmedMirror = $m.Trim()
    if (-not $trimmedMirror.StartsWith("https://")) {
      throw "MirrorUrl must use https:// (got: $trimmedMirror)"
    }
    if (-not $mirrors.Contains($trimmedMirror)) {
      $mirrors.Add($trimmedMirror)
    }
  }
}

$silentArgs = @()
if ($InstallerKind -eq "nsis_exe") {
  $silentArgs = @("/S")
} elseif ($InstallerKind -eq "msi") {
  $silentArgs = @("/qn", "/norestart")
}

if ([string]::IsNullOrWhiteSpace($OutputPath)) {
  $repoRoot = Split-Path -Parent $PSScriptRoot
  $OutputPath = Join-Path $repoRoot "website\latest.json"
}

$outDir = Split-Path -Parent $OutputPath
if (-not [string]::IsNullOrWhiteSpace($outDir) -and -not (Test-Path -LiteralPath $outDir)) {
  New-Item -ItemType Directory -Path $outDir -Force | Out-Null
}

$publishedAt = [DateTime]::UtcNow.ToString("yyyy-MM-ddTHH:mm:ssZ")

$platformObj = [ordered]@{
  installer_url  = $effectiveInstallerUrl
  mirror_urls    = @($mirrors.ToArray())
  sha256         = $sha256
  size_bytes     = $sizeBytes
  installer_kind = $InstallerKind
  silent_args    = @($silentArgs)
}

$manifestObj = [ordered]@{
  schema_version = 1
  version        = $cleanVersion
  tag            = $tag
  published_at   = $publishedAt
  release_url    = $cleanReleaseUrl
  notes          = $Notes
  mandatory      = $Mandatory
  platforms      = [ordered]@{
    "windows-x86_64" = $platformObj
  }
}

$jsonText = ($manifestObj | ConvertTo-Json -Depth 6) + "`n"
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($OutputPath, $jsonText, $utf8NoBom)

Write-Host "Updated manifest: $OutputPath" -ForegroundColor Green
Write-Host "  Version : $cleanVersion ($tag)"
Write-Host "  Size    : $sizeBytes bytes"
Write-Host "  SHA-256 : $sha256"
