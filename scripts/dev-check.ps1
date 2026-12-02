# FineDesk local toolchain & D-drive cache verification script
$ErrorActionPreference = 'Continue'
$env:RUSTUP_HOME = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { 'D:\DevTools\rustup' }
$env:CARGO_HOME  = if ($env:CARGO_HOME)  { $env:CARGO_HOME }  else { 'D:\DevTools\cargo' }
$env:Path = "$env:CARGO_HOME\bin;$env:Path"

Write-Host '=== FineDesk Toolchain Check ===' -ForegroundColor Cyan
Write-Host ("RUSTUP_HOME : " + $env:RUSTUP_HOME)
Write-Host ("CARGO_HOME  : " + $env:CARGO_HOME)
& rustc --version
& cargo --version
& node --version
& npm.cmd --version

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
if (Test-Path $vswhere) {
  Write-Host ("MSVC Path   : " + (& $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath))
} else {
  Write-Host 'MSVC Path   : NOT FOUND' -ForegroundColor Yellow
}
