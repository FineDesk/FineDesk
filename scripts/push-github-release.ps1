<#
.SYNOPSIS
  Push local FineDesk master branch & v0.1.0 tag to https://github.com/FineDesk/FineDesk
  after you create the empty public repo under organization `FineDesk`.
#>
param(
  [string]$RepoUrl = "https://github.com/FineDesk/FineDesk.git",
  [string]$Tag = "v0.1.0"
)

$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $PSScriptRoot
Push-Location $RepoRoot
try {
  $remotes = git remote
  if ($remotes -contains "origin") {
    git remote set-url origin $RepoUrl
  } else {
    git remote add origin $RepoUrl
  }

  Write-Host "Pushing master branch to $RepoUrl ..." -ForegroundColor Cyan
  git push -u origin master
  if ($LASTEXITCODE -ne 0) { throw "git push master failed." }

  $existingTag = git tag -l $Tag
  if (-not $existingTag) {
    git -c user.name="FineDesk Developer" -c user.email="dev@finedesk.local" tag -a $Tag -m "FineDesk $Tag initial open-source public release"
  }
  Write-Host "Pushing tag $Tag ..." -ForegroundColor Cyan
  git push origin $Tag
  if ($LASTEXITCODE -ne 0) { throw "git push tag failed." }

  $artifactsDir = Join-Path $RepoRoot "release-artifacts\$Tag"
  Write-Host "`nPush complete! Opening GitHub Release page and local artifacts folder:" -ForegroundColor Green
  Write-Host "  Artifacts: $artifactsDir"
  Start-Process "https://github.com/FineDesk/FineDesk/releases/new?tag=$Tag&title=FineDesk+$Tag"
  if (Test-Path $artifactsDir) {
    Start-Process explorer.exe $artifactsDir
  }
} finally {
  Pop-Location
}
