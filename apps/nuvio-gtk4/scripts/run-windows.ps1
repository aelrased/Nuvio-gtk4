# Runs nuvio-gtk4 built by build-windows.ps1, with the MSYS2 GTK4 runtime on PATH.
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\run-windows.ps1 `
#       [-MsysRoot D:\msys64] [-MingwEnv ucrt64] [-Profile debug|release] [-TestFile <clip.mp4>] [-Diag]
param(
    [string]$MsysRoot = "C:\msys64",
    [string]$MingwEnv = "",
    [ValidateSet("debug", "release")]
    [string]$Profile = "release",
    [string]$TestFile = "",
    [double]$Scale = 0,
    [switch]$Diag,
    [switch]$SelfTest
)
$ErrorActionPreference = "Stop"

$app = Split-Path -Parent $PSScriptRoot

if (-not $MingwEnv) {
    $MingwEnv = @("ucrt64", "mingw64") |
        Where-Object { Test-Path -LiteralPath (Join-Path $MsysRoot "$_\bin\gtk-4-1.dll") } |
        Select-Object -First 1
}
if (-not $MingwEnv) {
    $MingwEnv = @("ucrt64", "mingw64") |
        Where-Object { Test-Path -LiteralPath (Join-Path $MsysRoot "$_\lib\pkgconfig\gtk4.pc") } |
        Select-Object -First 1
}
if (-not $MingwEnv) { throw "No MSYS2 GTK4 environment found under '$MsysRoot' (use -MsysRoot/-MingwEnv)." }

$prefix = Join-Path $MsysRoot $MingwEnv
$bin = Join-Path $prefix "bin"
$exe = Join-Path $app "target\x86_64-pc-windows-gnu\$Profile\nuvio-gtk4.exe"
if (-not (Test-Path -LiteralPath $exe)) {
    throw "Executable not found: $exe (build it with build-windows.ps1 -$(if ($Profile -eq 'release') { 'Release' } else { '' }))"
}
$mpv = Join-Path (Split-Path -Parent $exe) "libmpv-2.dll"
if (-not (Test-Path -LiteralPath $mpv)) {
    throw "libmpv-2.dll is missing next to $exe (re-run build-windows.ps1)"
}

$env:PATH = "$bin;$env:PATH"
$env:XDG_DATA_DIRS = Join-Path $prefix "share"
$env:GSETTINGS_SCHEMA_DIR = Join-Path $env:XDG_DATA_DIRS "glib-2.0\schemas"

$pixbuf = Join-Path $prefix "lib\gdk-pixbuf-2.0"
$cache = Get-ChildItem -LiteralPath $pixbuf -Recurse -Filter "loaders.cache" -ErrorAction SilentlyContinue |
    Select-Object -First 1
if ($cache) {
    $env:GDK_PIXBUF_MODULE_FILE = $cache.FullName
    $env:GDK_PIXBUF_MODULEDIR = Join-Path $cache.DirectoryName "loaders"
}

if ($Scale -gt 0) {
    $env:NUVIO_GTK_SCALE = $Scale.ToString([System.Globalization.CultureInfo]::InvariantCulture)
}
if ($TestFile) { $env:NUVIO_GTK_TEST_FILE = (Resolve-Path -LiteralPath $TestFile).Path }
if ($Diag) { $env:NUVIO_GTK_DIAG = "1" }
if ($SelfTest) { $env:NUVIO_GTK_SELFTEST = "1" }

Write-Host "Running $exe"
& $exe
exit $LASTEXITCODE
