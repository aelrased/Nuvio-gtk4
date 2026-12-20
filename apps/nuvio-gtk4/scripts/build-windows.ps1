# Builds nuvio-gtk4 on Windows with MSYS2 (ucrt64, or mingw64) + the Rust GNU toolchain.
#
# Prerequisites (UCRT64 shell, once — use MINGW64 instead on older MSYS2):
#   pacman -S mingw-w64-ucrt-x86_64-gcc mingw-w64-ucrt-x86_64-gtk4 `
#            mingw-w64-ucrt-x86_64-pkgconf mingw-w64-ucrt-x86_64-mpv `
#            mingw-w64-ucrt-x86_64-webp-pixbuf-loader
#   (the `mpv` package ships libmpv-2.dll)
#
# Usage (PowerShell, from any folder):
#   powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\build-windows.ps1 `
#       [-MsysRoot C:\msys64] [-MingwEnv ucrt64] [-LibMpv <path\to\libmpv-2.dll>] `
#       [-Release] [-AddTarget] [-SkipBuild]
#
# Nothing is installed and no global PATH is changed: the variables below apply to this process only.
param(
    [string]$MsysRoot = "C:\msys64",
    [string]$MingwEnv = "",
    [string]$LibMpv = "",
    [switch]$Release,
    [switch]$AddTarget,
    [switch]$SkipBuild
)
$ErrorActionPreference = "Stop"

# This package has its own [workspace], so Cargo writes to apps/nuvio-gtk4/target.
$app = Split-Path -Parent $PSScriptRoot

# Newer MSYS2 ships GTK4 in ucrt64; older ones in mingw64. Pick whichever has gtk4.pc.
if (-not $MingwEnv) {
    $MingwEnv = @("ucrt64", "mingw64") |
        Where-Object { Test-Path -LiteralPath (Join-Path $MsysRoot "$_\lib\pkgconfig\gtk4.pc") } |
        Select-Object -First 1
}
if (-not $MingwEnv) { $MingwEnv = "ucrt64" }

$mingwBin = Join-Path $MsysRoot "$MingwEnv\bin"
$pkgConfig = Join-Path $MsysRoot "$MingwEnv\lib\pkgconfig"
$target = "x86_64-pc-windows-gnu"
$buildProfile = if ($Release) { "release" } else { "debug" }

if (-not (Test-Path -LiteralPath $mingwBin)) {
    throw "MSYS2 environment not found at '$mingwBin'. Install MSYS2, or pass -MsysRoot/-MingwEnv."
}
if (-not (Test-Path -LiteralPath (Join-Path $pkgConfig "gtk4.pc"))) {
    throw "gtk4.pc not found in '$pkgConfig'. Install mingw-w64-$MingwEnv-x86_64-gtk4 and mingw-w64-$MingwEnv-x86_64-pkgconf."
}

$env:PATH = "$mingwBin;$env:PATH"
$env:PKG_CONFIG_PATH = if ($env:PKG_CONFIG_PATH) { "$pkgConfig;$env:PKG_CONFIG_PATH" } else { $pkgConfig }
# The rustup host toolchain is MSVC, so the GNU target looks like cross-compilation to the
# pkg-config crate. The libraries are native Windows DLLs, not a cross sysroot.
$env:PKG_CONFIG_ALLOW_CROSS = "1"
$pkgConfigExe = Join-Path $mingwBin "pkg-config.exe"
if (Test-Path -LiteralPath $pkgConfigExe) { $env:PKG_CONFIG = $pkgConfigExe }

$gtkVersion = & pkg-config --modversion gtk4
if ($LASTEXITCODE -ne 0 -or $gtkVersion -notmatch '^4\.') {
    throw "pkg-config could not report GTK4: $gtkVersion"
}

if (-not ((& rustup target list --installed) -contains $target)) {
    if (-not $AddTarget) {
        throw "Rust target '$target' is missing. Run with -AddTarget, or: rustup target add $target"
    }
    rustup target add $target
    if ($LASTEXITCODE) { throw "rustup target add failed" }
}

if (-not $SkipBuild) {
    $cargoArgs = @("build", "--target", $target)
    if ($Release) { $cargoArgs += "--release" }
    Push-Location $app
    try {
        & cargo @cargoArgs
        if ($LASTEXITCODE) { throw "cargo build failed" }
    } finally {
        Pop-Location
    }
}

$exeDir = Join-Path $app "target\$target\$buildProfile"
$exe = Join-Path $exeDir "nuvio-gtk4.exe"
if (-not (Test-Path -LiteralPath $exe)) { throw "build output not found: $exe" }

if (-not $LibMpv) {
    $LibMpv = @(
        $env:NUVIO_LIBMPV,
        (Join-Path $exeDir "libmpv-2.dll"),
        (Join-Path $mingwBin "libmpv-2.dll")
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1
}
if (-not $LibMpv) { throw "libmpv-2.dll not found (use -LibMpv or set NUVIO_LIBMPV)" }
$LibMpv = (Resolve-Path -LiteralPath $LibMpv).Path
$dll = Join-Path $exeDir "libmpv-2.dll"
if (-not (Test-Path -LiteralPath $dll)) { Copy-Item -LiteralPath $LibMpv -Destination $dll }

Write-Host "GTK4     : $gtkVersion"
Write-Host "Executable: $exe"
Write-Host "libmpv   : $dll"
Write-Host @"
Run from this PowerShell session (DLLs from $MingwEnv are on PATH):
  `$env:NUVIO_GTK_TEST_FILE = 'C:\path\clip.mp4'
  `$env:NUVIO_GTK_DIAG = '1'
  & '$exe'
"@
