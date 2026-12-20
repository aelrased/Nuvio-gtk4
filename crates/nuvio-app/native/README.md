# Whisper bridge (optional native library)

Subtitle sync by the words spoken (`nuvio_app::whisper`) loads this bridge by name at
runtime: `nuvio_whisper.dll` (Windows) / `libnuvio_whisper.so` (Linux), looked up next to
the executable or in `NUVIO_WHISPER_LIB`. A library built from VyseTV's `vysetv_whisper.cpp`
(`vysetv_llama.dll` / `libvysetv_llama.so`) is accepted too — same C ABI. Without it the
setting stays unavailable and sync by ear remains speech-based; nothing else changes.

## Building

Tested against whisper.cpp commit
`96ec4d9823e9d0211944172da35f9f29134af990` (the one VyseTV pins).

**Scripts (recommended):** `tools/build-whisper-bridge.ps1` (Windows; uses Zig — downloaded
once into `dist/whisper-build` when missing — and puts `nuvio_whisper.dll` in
`dist/whisper/`) and `tools/build-whisper-bridge.sh` (Linux; system `cc`/`c++`, puts
`libnuvio_whisper.so` in `dist/whisper/`). Both fetch whisper.cpp at the pinned commit,
compile the CPU-only source set, and print the output size + SHA-256. The packaging scripts
(`packaging/windows/build-release.ps1`, `packaging/linux/build-*.sh`) bundle the library
from `dist/whisper/` when present and warn (not fail) when it is absent.

```sh
git clone https://github.com/ggml-org/whisper.cpp.git
cd whisper.cpp && git checkout 96ec4d9823e9d0211944172da35f9f29134af990
cmake -B build -DCMAKE_BUILD_TYPE=Release -DWHISPER_BUILD_TESTS=OFF -DWHISPER_BUILD_EXAMPLES=OFF -DWHISPER_BUILD_SERVER=OFF
cmake --build build --config Release
```

Then compile `whisper_bridge.cpp` against whisper.cpp's headers and link the static
whisper/ggml libraries from that build into one shared library, e.g.:

```sh
# Linux (adjust paths to your build tree)
c++ -O2 -fPIC -shared -Iwhisper.cpp/include -Iwhisper.cpp/ggml/include \
    whisper_bridge.cpp -o libnuvio_whisper.so \
    whisper.cpp/build/src/libwhisper.a whisper.cpp/build/ggml/src/libggml.a \
    whisper.cpp/build/ggml/src/libggml-cpu*.a whisper.cpp/build/ggml/src/libggml-base.a \
    -lpthread -lm
```

On Windows, build whisper.cpp with CMake (MSVC or MinGW) and compile the bridge into
`nuvio_whisper.dll` the same way, then place the DLL next to the app executable (the
packaging step that already drops `libmpv-2.dll` there is the place to add it).

The model itself is not bundled: the user downloads it once in Settings
(Subtitles → "Reconhecer as palavras faladas" / GTK playback settings), SHA-256-checked.
