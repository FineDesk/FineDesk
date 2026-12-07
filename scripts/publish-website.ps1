<#
.SYNOPSIS
  One-click deploy script for https://finedesk.cc static website on Cloudflare Pages.
  Requires prior `wrangler login` (interactive Cloudflare OAuth in browser).
#>
param(
  [string]$ProjectName = "finedesk-web"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
$WebsiteDir = Join-Path $RepoRoot "website"
$WorkerDir = Join-Path $RepoRoot "server\finedesk-relay\cloudflare-worker"

if (-not (Test-Path (Join-Path $WebsiteDir "index.html"))) {
  throw "Missing website/index.html under $WebsiteDir"
}

foreach ($vid in @("assets\finedesk-promo-v4.1.mp4", "assets\finedesk-guide-v1.1.mp4")) {
  $p = Join-Path $WebsiteDir $vid
  if (Test-Path $p) {
    $mb = [math]::Round((Get-Item $p).Length / 1MB, 2)
    Write-Host "Included video: $p ($mb MB, within Cloudflare Pages 25 MiB limit)" -ForegroundColor Cyan
  } else {
    Write-Warning "$p not found; page will deploy without this inline MP4."
  }
}

Push-Location $WorkerDir
try {
  Write-Host "Checking Cloudflare Wrangler auth..." -ForegroundColor Cyan
  cmd /c "npx --no-install wrangler whoami"
  if ($LASTEXITCODE -ne 0) {
    Write-Host "Opening browser for Cloudflare login..." -ForegroundColor Yellow
    cmd /c "npx --no-install wrangler login"
    if ($LASTEXITCODE -ne 0) { throw "Wrangler login failed or was cancelled." }
  }

  Write-Host "Deploying $WebsiteDir to Cloudflare Pages project '$ProjectName'..." -ForegroundColor Cyan
  cmd /c "npx --no-install wrangler pages deploy `"$WebsiteDir`" --project-name $ProjectName"
  if ($LASTEXITCODE -ne 0) { throw "Wrangler Pages deploy failed." }
} finally {
  Pop-Location
}

Write-Host "`nDeploy succeeded! If not bound yet, bind custom domain 'finedesk.cc' (and 'www.finedesk.cc') in Cloudflare Dashboard -> Workers & Pages -> $ProjectName -> Custom domains." -ForegroundColor Green
