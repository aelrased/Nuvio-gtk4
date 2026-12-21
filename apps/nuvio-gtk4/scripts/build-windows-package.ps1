# Builds Nuvio GTK4 for Windows x64 (MSYS2 ucrt64) and packages it like the Linux/macOS releases:
#   dist\NuvioGTK4-<version>-windows-x64\           portable folder (bin\nuvio-gtk4.exe + runtime)
#   dist\NuvioGTK4-<version>-windows-x64.zip        the same folder, zipped
#   dist\NuvioGTK4-<version>-windows-x64-setup.exe  per-user installer (NSIS)
#
# Layout mirrors the MSYS2 prefix the app expects at runtime (main.rs):
#   bin\  nuvio-gtk4.exe, libmpv-2.dll, nuvio_whisper.dll and every MSYS2 DLL it needs
#   lib\  nuvio-usenet.exe, gdk-pixbuf loaders (+ relocatable loaders.cache), gio modules
#   share\glib-2.0\schemas, share\icons (hicolor, Adwaita)
#   etc\fonts (fontconfig)
# main.rs derives the prefix from bin\libgdk_pixbuf-2.0-0.dll (parent of the bin directory), so no
# environment variables or wrapper script are needed: bin\nuvio-gtk4.exe runs by double-click.
#
# Usage (PowerShell, from any folder):
#   powershell -NoProfile -ExecutionPolicy Bypass -File apps\nuvio-gtk4\scripts\build-windows-package.ps1 `
#       [-MsysRoot D:\msys64] [-MingwEnv ucrt64] [-LibMpv <libmpv-2.dll>] [-WhisperDll <nuvio_whisper.dll>] `
#       [-Usenet <nuvio-usenet.exe>] [-SkipBuild] [-NoInstaller]
param(
    [string]$MsysRoot = "C:\msys64",
    [string]$MingwEnv = "",
    [string]$LibMpv = "",
    [string]$WhisperDll = "",
    [string]$Usenet = "",
    [switch]$SkipBuild,
    [switch]$NoInstaller
)
$ErrorActionPreference = "Stop"

$root = Resolve-Path (Join-Path $PSScriptRoot "..\..\..")
$app = Split-Path -Parent $PSScriptRoot

if (-not $SkipBuild) {
    & (Join-Path $PSScriptRoot "build-windows.ps1") -Release -MsysRoot $MsysRoot -MingwEnv $MingwEnv
    if ($LASTEXITCODE) { throw "build-windows.ps1 failed" }
}

if (-not $MingwEnv) {
    $MingwEnv = @("ucrt64", "mingw64") |
        Where-Object { Test-Path -LiteralPath (Join-Path $MsysRoot "$_\lib\pkgconfig\gtk4.pc") } |
        Select-Object -First 1
}
if (-not $MingwEnv) { throw "No MSYS2 GTK4 environment found under '$MsysRoot' (use -MsysRoot/-MingwEnv)." }
$prefix = Join-Path $MsysRoot $MingwEnv
$binDir = Join-Path $prefix "bin"

$exeDir = Join-Path $app "target\x86_64-pc-windows-gnu\release"
$exe = Join-Path $exeDir "nuvio-gtk4.exe"
if (-not (Test-Path -LiteralPath $exe)) { throw "release build not found: $exe (build it first, without -SkipBuild)" }

$version = (Select-String -Path (Join-Path $app "Cargo.toml") -Pattern '^version\s*=\s*"([^"]+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $version) { throw "version not found in $app\Cargo.toml" }

$out = Join-Path $root "dist"
$pkgName = "NuvioGTK4-$version-windows-x64"
$pkg = Join-Path $out $pkgName
$zip = Join-Path $out "$pkgName.zip"
if (Test-Path -LiteralPath $pkg) { Remove-Item -LiteralPath $pkg -Recurse -Force }
New-Item -ItemType Directory -Force (Join-Path $pkg "bin") | Out-Null
Copy-Item -LiteralPath $exe -Destination (Join-Path $pkg "bin")

# --- PE import tables (no external tool) ---
function Get-PeInfo([string]$Path) {
    $b = [IO.File]::ReadAllBytes($Path)
    $pe = [BitConverter]::ToInt32($b, 0x3c)
    $machine = [BitConverter]::ToUInt16($b, $pe + 4)
    $nsec = [BitConverter]::ToUInt16($b, $pe + 6)
    $optSize = [BitConverter]::ToUInt16($b, $pe + 20)
    $opt = $pe + 24
    $dd = $opt + 112
    $secs = 0..($nsec - 1) | ForEach-Object {
        $o = $opt + $optSize + $_ * 40
        [pscustomobject]@{ VSize = [BitConverter]::ToUInt32($b, $o + 8); VA = [BitConverter]::ToUInt32($b, $o + 12); RSize = [BitConverter]::ToUInt32($b, $o + 16); Raw = [BitConverter]::ToUInt32($b, $o + 20) }
    }
    $off = { param($rva) foreach ($s in $secs) { if ($rva -ge $s.VA -and $rva -lt $s.VA + [Math]::Max($s.VSize, $s.RSize)) { return [int]($rva - $s.VA + $s.Raw) } }; throw "bad RVA in $Path" }
    $str = { param($o) $e = $o; while ($b[$e] -ne 0) { $e++ }; [Text.Encoding]::ASCII.GetString($b, $o, $e - $o) }
    $imports = @(); $i = & $off ([BitConverter]::ToUInt32($b, $dd + 8))
    while ([BitConverter]::ToUInt32($b, $i + 12) -ne 0) { $imports += & $str (& $off ([BitConverter]::ToUInt32($b, $i + 12))); $i += 20 }
    [pscustomobject]@{ Machine = $machine; Imports = $imports }
}

if (-not $LibMpv) {
    $LibMpv = @((Join-Path $exeDir "libmpv-2.dll"), $env:NUVIO_LIBMPV, (Join-Path $binDir "libmpv-2.dll")) |
        Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1
}
if (-not $LibMpv) { throw "libmpv-2.dll not found (use -LibMpv or set NUVIO_LIBMPV)" }
$LibMpv = (Resolve-Path -LiteralPath $LibMpv).Path

# Optional extras: Whisper bridge (speech sync) and Usenet engine.
if (-not $WhisperDll) {
    $WhisperDll = @($env:NUVIO_WHISPER_LIB, (Join-Path $out "whisper\nuvio_whisper.dll"), (Join-Path $exeDir "nuvio_whisper.dll")) |
        Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1
}
if (-not $Usenet) {
    $Usenet = @($env:NUVIO_USENET_ENGINE, (Join-Path $root "apps\nuvio-gtk4\lib\nuvio-usenet.exe"), (Join-Path $out "Nuvio Astra\nuvio-usenet.exe")) |
        Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1
}
if (-not $Usenet) { throw "nuvio-usenet.exe not found (use -Usenet or set NUVIO_USENET_ENGINE)" }
$Usenet = (Resolve-Path -LiteralPath $Usenet).Path

# --- Transitive DLL closure over the MSYS2 bin dir ---
$binDlls = @{}
Get-ChildItem -LiteralPath $binDir -Filter "*.dll" | ForEach-Object { $binDlls[$_.Name.ToLower()] = $_.FullName }
$system = @(
    "kernel32", "user32", "gdi32", "advapi32", "shell32", "ole32", "oleaut32", "comdlg32", "comctl32",
    "ws2_32", "bcrypt", "crypt32", "ntdll", "msvcrt", "ucrtbase", "winmm", "dwmapi", "setupapi", "cfgmgr32",
    "opengl32", "glu32", "secur32", "iphlpapi", "psapi", "version", "winhttp", "wininet", "rpcrt4", "shlwapi",
    "imm32", "dnsapi", "ncrypt", "wintrust", "wtsapi32", "oleacc", "uxtheme", "usp10", "gdiplus", "windowscodecs",
    "avrt", "d3d11", "dxgi", "dwrite", "d3dcompiler_47", "dbghelp", "msimg32", "netapi32", "userenv", "uiautomationcore",
    "shcore", "propsys", "dcomp", "d2d1", "d3d9", "winspool", "mpr", "wldap32", "normaliz", "dbgeng", "ntdsapi"
)
$loadersDir = Get-ChildItem -LiteralPath (Join-Path $prefix "lib\gdk-pixbuf-2.0") -Directory -ErrorAction SilentlyContinue |
    Select-Object -First 1
$seeds = @($exe, $LibMpv)
if ($WhisperDll -and (Test-Path -LiteralPath $WhisperDll)) { $seeds += $WhisperDll }
if ($loadersDir) { $seeds += @(Get-ChildItem -LiteralPath (Join-Path $loadersDir.FullName "loaders") -Filter "*.dll" -ErrorAction SilentlyContinue | ForEach-Object FullName) }
$gioModules = Join-Path $prefix "lib\gio\modules"
if (Test-Path -LiteralPath $gioModules) { $seeds += @(Get-ChildItem -LiteralPath $gioModules -Filter "*.dll" | ForEach-Object FullName) }

$queue = [System.Collections.Generic.Queue[string]]::new()
$seen = @{}
foreach ($s in $seeds) { $queue.Enqueue($s) }
$unresolved = @{}
while ($queue.Count) {
    $dll = $queue.Dequeue()
    $key = (Split-Path -Leaf $dll).ToLower()
    if ($seen.ContainsKey($key)) { continue }
    $seen[$key] = $true
    try { $info = Get-PeInfo $dll } catch { continue }
    if ($dll -eq $exe -and $info.Machine -ne 0x8664) { throw "nuvio-gtk4.exe is not x64" }
    foreach ($imp in $info.Imports) {
        $name = $imp.ToLower()
        if ($binDlls.ContainsKey($name)) {
            if (-not $seen.ContainsKey($name)) { $queue.Enqueue($binDlls[$name]) }
        }
        elseif (-not ($system -contains ($name -replace '\.dll$', '') -or $name.StartsWith("api-ms-win-") -or $name.StartsWith("ext-ms-"))) {
            $unresolved[$imp] = $true
        }
    }
}
foreach ($key in $seen.Keys) {
    if ($binDlls.ContainsKey($key)) {
        Copy-Item -LiteralPath $binDlls[$key] -Destination (Join-Path $pkg "bin") -Force
    }
}
Copy-Item -LiteralPath $LibMpv -Destination (Join-Path $pkg "bin\libmpv-2.dll") -Force
if ($unresolved.Count) { Write-Warning ("imports not found in $MingwEnv\bin (assumed system): " + (($unresolved.Keys | Sort-Object) -join ", ")) }

# --- Runtime data (MSYS2 prefix layout beside bin\) ---
New-Item -ItemType Directory -Force (Join-Path $pkg "share\glib-2.0") | Out-Null
Copy-Item -LiteralPath (Join-Path $prefix "share\glib-2.0\schemas") -Destination (Join-Path $pkg "share\glib-2.0") -Recurse
foreach ($theme in @("hicolor", "Adwaita")) {
    $src = Join-Path $prefix "share\icons\$theme"
    if (Test-Path -LiteralPath $src) {
        New-Item -ItemType Directory -Force (Join-Path $pkg "share\icons") | Out-Null
        Copy-Item -LiteralPath $src -Destination (Join-Path $pkg "share\icons") -Recurse
    }
}
if (Test-Path -LiteralPath (Join-Path $prefix "etc\fonts")) {
    New-Item -ItemType Directory -Force (Join-Path $pkg "etc") | Out-Null
    Copy-Item -LiteralPath (Join-Path $prefix "etc\fonts") -Destination (Join-Path $pkg "etc") -Recurse
}
$destPixbuf = $null
if ($loadersDir) {
    $destPixbuf = Join-Path $pkg ("lib\gdk-pixbuf-2.0\" + $loadersDir.Name)
    New-Item -ItemType Directory -Force $destPixbuf | Out-Null
    Copy-Item -LiteralPath (Join-Path $loadersDir.FullName "loaders") -Destination $destPixbuf -Recurse
    # Keep the MSYS2 cache as-is: its module paths are prefix-relative, and gdk-pixbuf resolves
    # them from the prefix of bin\libgdk_pixbuf-2.0-0.dll (the bundle root), so the folder stays
    # relocatable (absolute paths would break once the bundle is moved or installed elsewhere).
    Copy-Item -LiteralPath (Join-Path $loadersDir.FullName "loaders.cache") -Destination $destPixbuf -Force
}
if (Test-Path -LiteralPath $gioModules) {
    New-Item -ItemType Directory -Force (Join-Path $pkg "lib\gio") | Out-Null
    Copy-Item -LiteralPath $gioModules -Destination (Join-Path $pkg "lib\gio") -Recurse
}
if (Test-Path -LiteralPath (Join-Path $prefix "lib\gtk-4.0")) {
    New-Item -ItemType Directory -Force (Join-Path $pkg "lib") | Out-Null
    Copy-Item -LiteralPath (Join-Path $prefix "lib\gtk-4.0") -Destination (Join-Path $pkg "lib") -Recurse
}

# --- Engines and metadata ---
New-Item -ItemType Directory -Force (Join-Path $pkg "lib") | Out-Null
Copy-Item -LiteralPath $Usenet -Destination (Join-Path $pkg "lib\nuvio-usenet.exe") -Force
if ($WhisperDll -and (Test-Path -LiteralPath $WhisperDll)) {
    $WhisperDll = (Resolve-Path -LiteralPath $WhisperDll).Path
    Copy-Item -LiteralPath $WhisperDll -Destination (Join-Path $pkg "bin\nuvio_whisper.dll") -Force
    Write-Host "Whisper bridge: $WhisperDll"
} else {
    Write-Warning "nuvio_whisper.dll not found: sync by the words spoken will be unavailable (tools\build-whisper-bridge.ps1)"
}
$iconPng = Join-Path $root "packaging\branding\nuvio-astra.png"
$iconIco = Join-Path $app "assets\nuvio-astra.ico"
$iconDest = Join-Path $pkg "share\icons\hicolor\256x256\apps"
New-Item -ItemType Directory -Force $iconDest | Out-Null
Copy-Item -LiteralPath $iconPng -Destination (Join-Path $iconDest "nuvio-gtk4.png")
Copy-Item -LiteralPath $iconIco -Destination (Join-Path $pkg "nuvio-astra.ico")
Copy-Item -LiteralPath (Join-Path $root "LICENSE") -Destination $pkg

# Root launcher with the app icon: "Nuvio GTK4.exe" -> bin\nuvio-gtk4.exe (keeps the MSYS2
# prefix layout: the real exe and DLLs stay in bin\, the data folders beside it).
$launcherSrc = Join-Path $PSScriptRoot "win-launcher\launcher.c"
$gcc = @((Join-Path $binDir "gcc.exe"), "gcc") | Where-Object { $_ -and (Get-Command $_ -ErrorAction SilentlyContinue) } | Select-Object -First 1
$windres = @((Join-Path $binDir "windres.exe"), "windres") | Where-Object { $_ -and (Get-Command $_ -ErrorAction SilentlyContinue) } | Select-Object -First 1
if ((Test-Path -LiteralPath $launcherSrc) -and $gcc -and $windres) {
    $oldPath = $env:PATH
    Push-Location $pkg
    try {
        # windres preprocesses with gcc from the same MSYS2 bin directory.
        $env:PATH = "$binDir;$oldPath"
        [IO.File]::WriteAllText((Join-Path $pkg "launcher.rc"), "1 ICON `"nuvio-astra.ico`"`r`n")
        & $windres "launcher.rc" -O coff -o "launcher.res"
        if ($LASTEXITCODE) { throw "windres failed for the root launcher" }
        & $gcc -municode -mwindows -O2 -s $launcherSrc "launcher.res" -o "Nuvio GTK4.exe"
        if ($LASTEXITCODE) { throw "gcc failed for the root launcher" }
    } finally {
        $env:PATH = $oldPath
        Pop-Location
        Remove-Item -LiteralPath (Join-Path $pkg "launcher.rc"), (Join-Path $pkg "launcher.res") -Force -ErrorAction SilentlyContinue
    }
} else {
    Write-Warning "gcc/windres not found in ${binDir}: writing Nuvio GTK4.cmd instead of the root launcher exe"
    [IO.File]::WriteAllText((Join-Path $pkg "Nuvio GTK4.cmd"), "@echo off`r`nstart `"`" `"%~dp0bin\nuvio-gtk4.exe`" %*`r`n")
}

# --- Zip ---
if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
Compress-Archive -LiteralPath $pkg -DestinationPath $zip -CompressionLevel Optimal

$sumsFile = Join-Path $out "SHA256SUMS-$version.txt"
function Add-Checksum([string]$file) {
    $name = Split-Path -Leaf $file
    $hash = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash.ToLower()
    $lines = @()
    if (Test-Path -LiteralPath $sumsFile) {
        $lines = @(Get-Content -LiteralPath $sumsFile | Where-Object { $_ -and $_ -notmatch ("\s" + [regex]::Escape($name) + "$") })
    }
    $lines += "$hash  $name"
    [IO.File]::WriteAllText($sumsFile, ($lines -join "`n") + "`n")
}
Add-Checksum $zip

# --- Installer (NSIS) ---
$setup = Join-Path $out "$pkgName-setup.exe"
if (-not $NoInstaller) {
    $makensis = @(
        $(if ($env:NSIS_HOME) { Join-Path $env:NSIS_HOME "makensis.exe" }),
        (Join-Path $env:LOCALAPPDATA "tauri\NSIS\makensis.exe"),
        "${env:ProgramFiles(x86)}\NSIS\makensis.exe",
        "$env:ProgramFiles\NSIS\makensis.exe"
    ) | Where-Object { $_ -and (Test-Path -LiteralPath $_) } | Select-Object -First 1
    if (-not $makensis) { throw "makensis.exe not found (set NSIS_HOME)" }
    $nsi = Join-Path $root "packaging\windows\nuvio-gtk4.nsi"
    & $makensis "/V2" "/DVERSION=$version" "/DSRCDIR=$pkg" "/DOUTFILE=$setup" $nsi
    if ($LASTEXITCODE) { throw "makensis failed ($LASTEXITCODE)" }
    Add-Checksum $setup
}

$dllCount = (Get-ChildItem -LiteralPath (Join-Path $pkg "bin") -Filter "*.dll").Count
$size = [math]::Round(((Get-ChildItem -LiteralPath $pkg -Recurse -File | Measure-Object Length -Sum).Sum) / 1MB, 1)
Write-Host ("Portable : {0} ({1} DLLs in bin, {2} MB total)" -f $pkg, $dllCount, $size)
Write-Host ("Zip      : {0} ({1} bytes)" -f $zip, (Get-Item -LiteralPath $zip).Length)
if (Test-Path -LiteralPath $setup) { Write-Host ("Installer: {0} ({1} bytes)" -f $setup, (Get-Item -LiteralPath $setup).Length) }
Write-Host "Run: double-click $pkg\bin\nuvio-gtk4.exe (no MSYS2 needed)."
