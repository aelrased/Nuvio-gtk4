# Builds nuvio_whisper.dll (the Whisper bridge for sync by the words spoken) from
# crates\nuvio-app\native\whisper_bridge.cpp + whisper.cpp at the pinned commit, into
# dist\whisper\nuvio_whisper.dll (looked up there by packaging\windows\build-release.ps1).
#
# Usage (from any folder):
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\build-whisper-bridge.ps1 [-OutDir <dir>] [-Force]
#
# Compiler: Zig (portable, downloaded once into dist\whisper-build\zig when missing; override
# with $env:ZIG_EXE or zig on PATH). The manual source list below is the verified set for
# whisper.cpp @ 96ec4d9823e9d0211944172da35f9f29134af990 (CPU-only ggml, generic x86-64).
# The CMake route in crates\nuvio-app\native\README.md builds the same library.
param([string]$OutDir = "", [switch]$Force)
$ErrorActionPreference = "Stop"
$root = Resolve-Path (Join-Path $PSScriptRoot "..")
$build = Join-Path $root "dist\whisper-build"
if (-not $OutDir) { $OutDir = Join-Path $root "dist\whisper" }
$pin = "96ec4d9823e9d0211944172da35f9f29134af990"
$cpp = Join-Path $build "whisper-cpp"
New-Item -ItemType Directory -Force $build, $OutDir | Out-Null

# --- Zig (portable, fetched once) ---
$zig = @($env:ZIG_EXE, (Join-Path $env:LOCALAPPDATA "zig\zig.exe"), (Join-Path $build "zig\zig-x86_64-windows-0.14.1\zig.exe")) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
if (-not $zig) {
  $onPath = Get-Command zig -ErrorAction SilentlyContinue
  if ($onPath) { $zig = $onPath.Source }
}
if (-not $zig) {
  $zip = Join-Path $build "zig.zip"
  Write-Host "Downloading Zig 0.14.1 (portable compiler)..."
  Invoke-WebRequest -Uri "https://ziglang.org/download/0.14.1/zig-x86_64-windows-0.14.1.zip" -OutFile $zip -Headers @{ "User-Agent" = "nuvio-whisper-build" }
  Expand-Archive -Force $zip $build
  $zig = Join-Path $build "zig-x86_64-windows-0.14.1\zig.exe"
}
if (-not (Test-Path $zig)) { throw "zig not found: $zig" }
Write-Host "Zig: $zig"

# --- whisper.cpp at the pinned commit ---
$havePin = $false
if (Test-Path (Join-Path $cpp ".git")) {
  Push-Location $cpp
  try { $head = (git rev-parse HEAD 2>$null); if ($head -eq $pin) { $havePin = $true } } finally { Pop-Location }
}
if (-not $havePin) {
  New-Item -ItemType Directory -Force $cpp | Out-Null
  Push-Location $cpp
  try {
    if (-not (Test-Path ".git")) { git init -q; git remote add origin https://github.com/ggml-org/whisper.cpp.git }
    git fetch --depth 1 origin $pin
    if ($LASTEXITCODE) { throw "git fetch of whisper.cpp failed" }
    git checkout -q FETCH_HEAD
    if ($LASTEXITCODE) { throw "git checkout of whisper.cpp failed" }
  } finally { Pop-Location }
}

# --- Generated version headers (CMake normally makes these) ---
$gen = Join-Path $build "gen"
New-Item -ItemType Directory -Force $gen | Out-Null
New-Item -ItemType Directory -Force (Join-Path $build "obj") | Out-Null
Set-Content (Join-Path $gen "ggml-version.h") -Encoding ascii -Value "#pragma once`n#define GGML_VERSION `"0.14.0`"`n#define GGML_COMMIT `"96ec4d9`""
Set-Content (Join-Path $gen "whisper-version.h") -Encoding ascii -Value "#pragma once`n#define WHISPER_VERSION `"1.9.6`""

$objs = @()
function Compile-One([string]$Kind, [string]$Src, [int]$Index) {
  $leaf = Split-Path $Src -Leaf
  $obj = Join-Path $build ("obj\{0}-{1}" -f $Index, ($leaf -replace '\.(c|cpp)$', '.o'))
  $inc = @("-I$cpp\include", "-I$cpp\ggml\include", "-I$cpp\ggml\src", "-I$cpp\ggml\src\ggml-cpu", "-I$cpp\src", "-I$gen")
  $defs = @("-DGGML_USE_CPU", "-D_USE_MATH_DEFINES", "-DWIN32_LEAN_AND_MEAN", "-D_WIN32_WINNT=0x0A00", "-include$gen\whisper-version.h")
  $errFile = Join-Path $build "last-error.txt"
  $previous = $ErrorActionPreference
  $ErrorActionPreference = "Continue"
  if ($Kind -eq "c") {
    & $zig cc -O2 -std=gnu17 @defs @inc -c $Src -o $obj 2> $errFile
  } else {
    & $zig c++ -O2 -std=gnu++17 @defs @inc -c $Src -o $obj 2> $errFile
  }
  $code = $LASTEXITCODE
  $ErrorActionPreference = $previous
  if ($code) {
    Get-Content $errFile | Select-String -Pattern "error:" | Select-Object -First 6
    throw "compile failed: $Src"
  }
  $script:objs += $obj
}

Push-Location $cpp
try {
  $cSources = @(
    "ggml/src/ggml.c", "ggml/src/ggml-alloc.c", "ggml/src/ggml-quants.c",
    "ggml/src/ggml-cpu/ggml-cpu.c", "ggml/src/ggml-cpu/quants.c", "ggml/src/ggml-cpu/arch/x86/quants.c"
  )
  $cppSources = @(
    "src/whisper.cpp",
    "ggml/src/ggml.cpp", "ggml/src/ggml-backend.cpp", "ggml/src/ggml-backend-meta.cpp",
    "ggml/src/ggml-backend-reg.cpp", "ggml/src/ggml-opt.cpp", "ggml/src/gguf.cpp",
    "ggml/src/ggml-threading.cpp", "ggml/src/ggml-backend-dl.cpp",
    "ggml/src/ggml-cpu/ggml-cpu.cpp", "ggml/src/ggml-cpu/repack.cpp", "ggml/src/ggml-cpu/hbm.cpp",
    "ggml/src/ggml-cpu/traits.cpp", "ggml/src/ggml-cpu/binary-ops.cpp", "ggml/src/ggml-cpu/unary-ops.cpp",
    "ggml/src/ggml-cpu/vec.cpp", "ggml/src/ggml-cpu/ops.cpp", "ggml/src/ggml-cpu/llamafile/sgemm.cpp",
    "ggml/src/ggml-cpu/arch/x86/repack.cpp", "ggml/src/ggml-cpu/arch/x86/cpu-feats.cpp",
    "ggml/src/ggml-cpu/tiled/tiled.cpp", "ggml/src/ggml-cpu/tiled/tiled-kernel.cpp",
    "src/aneforge/whisper-aneforge.cpp"
  )
  $index = 0
  foreach ($src in $cSources) { Compile-One "c" $src $index; $index++ }
  foreach ($src in $cppSources) { Compile-One "cpp" $src $index; $index++ }
  Compile-One "cpp" (Join-Path $root "crates\nuvio-app\native\whisper_bridge.cpp") $index
} finally { Pop-Location }

$dll = Join-Path $OutDir "nuvio_whisper.dll"
$linkErr = Join-Path $build "last-error.txt"
$previous = $ErrorActionPreference
$ErrorActionPreference = "Continue"
& $zig c++ -shared -o $dll @objs -lws2_32 2> $linkErr
$linkCode = $LASTEXITCODE
$ErrorActionPreference = $previous
if ($linkCode) {
  Get-Content $linkErr | Select-String -Pattern "error:|undefined" | Select-Object -First 20
  throw "link failed"
}
$item = Get-Item $dll
$hash = (Get-FileHash $dll -Algorithm SHA256).Hash.ToLower()
Write-Host ("Built {0} ({1} bytes, sha256 {2})" -f $dll, $item.Length, $hash)
Write-Host "Packaging picks it up from dist\whisper (see packaging\windows\build-release.ps1)."
