//! The words spoken in a film, for subtitle sync by the words ([`nuvio_core::word_sync`]):
//! Whisper (OpenAI/whisper.cpp, MIT licences) through a small native bridge library
//! (`nuvio_whisper.dll` / `libnuvio_whisper.so`, built from `native/whisper_bridge.cpp` and
//! loaded by name at runtime — the same C ABI as VyseTV's `vysetv_whisper_*` bridge, whose
//! symbols are accepted too). The model is downloaded once, by the user, from whisper.cpp's
//! own page and checked against its known SHA-256. Everything runs on the device; nothing is
//! sent anywhere. Without the bridge library, [`whisper_offered`] is false and sync by ear
//! simply stays speech-based.
//!
//! The bridge's functions are also what `hear` looks up by name, so the library can be built
//! and dropped in later (see `native/README.md`) without rebuilding the app.

use nuvio_core::word_sync::SpokenWord;
use sha2::{Digest, Sha256};
use std::ffi::{c_char, c_void, CString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

/// A Whisper model the app can use: the multilingual ones, compressed (q5_1).
pub struct WhisperModel {
    pub name: &'static str,
    pub file: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    /// whisper.cpp's alignment heads for this size (word times by DTW).
    pub aheads: i32,
    pub url: &'static str,
}

impl WhisperModel {
    pub const TINY: Self = Self {
        name: "Tiny",
        file: "ggml-tiny-q5_1.bin",
        bytes: 32_152_673,
        sha256: "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7",
        aheads: 4,
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny-q5_1.bin",
    };
    pub const BASE: Self = Self {
        name: "Base",
        file: "ggml-base-q5_1.bin",
        bytes: 59_707_625,
        sha256: "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898",
        aheads: 6,
        url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base-q5_1.bin",
    };

    /// The one for this device: our shells are desktop-class, so Base.
    pub fn for_device() -> &'static Self {
        &Self::BASE
    }

    pub fn size_text(&self) -> String {
        format!("{} MB", (self.bytes as f64 / 1e6).round())
    }
}

/// Where models live under an app data directory.
pub fn model_dir(base: &Path) -> PathBuf {
    base.join("whisper_models")
}

pub fn model_path(dir: &Path, model: &WhisperModel) -> PathBuf {
    dir.join(model.file)
}

/// The model's file once it's here and whole (exact byte count).
pub fn find_model(dir: &Path, model: &WhisperModel) -> Option<PathBuf> {
    let path = model_path(dir, model);
    let whole = std::fs::metadata(&path).map(|meta| meta.is_file() && meta.len() == model.bytes).unwrap_or(false);
    whole.then_some(path)
}

pub fn delete_model(dir: &Path, model: &WhisperModel) -> Result<(), String> {
    let path = model_path(dir, model);
    if path.exists() {
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Downloads `model` into `dir` (already-kept models return at once), checking its SHA-256
/// as it streams to a `.part` file; `progress` gets 0..1. `cancel` stops it (the partial
/// file is removed).
pub fn download_model(dir: &Path, model: &WhisperModel, cancel: &AtomicBool, progress: &(dyn Fn(f64) + Sync)) -> Result<PathBuf, String> {
    if let Some(found) = find_model(dir, model) {
        return Ok(found);
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let target = model_path(dir, model);
    let mut part_os = target.clone().into_os_string();
    part_os.push(".part");
    let part = PathBuf::from(part_os);
    let cleanup = |part: &Path| {
        let _ = std::fs::remove_file(part);
    };
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(25))
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = client.get(model.url).send().map_err(|e| {
        cleanup(&part);
        e.to_string()
    })?;
    if !response.status().is_success() {
        cleanup(&part);
        return Err(format!("the server said {}", response.status()));
    }
    let total = response.content_length().unwrap_or(model.bytes).max(1);
    let mut file = std::fs::File::create(&part).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut got: u64 = 0;
    let mut buffer = [0u8; 32 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(file);
            cleanup(&part);
            return Err("cancelled".into());
        }
        match response.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                use std::io::Write;
                if let Err(error) = file.write_all(&buffer[..n]) {
                    drop(file);
                    cleanup(&part);
                    return Err(error.to_string());
                }
                hasher.update(&buffer[..n]);
                got += n as u64;
                progress((got as f64 / total as f64).clamp(0.0, 1.0));
            }
            Err(error) => {
                drop(file);
                cleanup(&part);
                return Err(error.to_string());
            }
        }
    }
    drop(file);
    let digest = format!("{:x}", hasher.finalize());
    if digest != model.sha256 {
        cleanup(&part);
        return Err("the file arrived damaged".into());
    }
    if target.exists() {
        let _ = std::fs::remove_file(&target);
    }
    std::fs::rename(&part, &target).map_err(|e| {
        cleanup(&part);
        e.to_string()
    })?;
    progress(1.0);
    Ok(target)
}

/// What Whisper heard in a stretch: the language it took the speech for, and the words.
pub struct WhisperHeard {
    pub language: String,
    pub words: Vec<SpokenWord>,
}

/// The library's answer for a stretch starting at `start` film seconds:
/// `{"lang":"en","words":[[t0, t1, dtw, "word", p], ...]}` (dtw: -1 when not worked out;
/// where it exists it is the word's own start).
pub fn parse_whisper(json: &str, start: f64) -> Result<WhisperHeard, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let language = value.get("lang").and_then(|v| v.as_str()).unwrap_or_default().to_string();
    let mut words = Vec::new();
    if let Some(list) = value.get("words").and_then(|v| v.as_array()) {
        for item in list {
            let Some(parts) = item.as_array() else { continue };
            if parts.len() < 5 {
                continue;
            }
            let num = |i: usize| parts.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let (t0, t1, dtw, p) = (num(0), num(1), num(2), num(4));
            let text = parts.get(3).and_then(|v| v.as_str()).unwrap_or_default().to_string();
            words.push(SpokenWord { start: start + if dtw >= 0.0 { dtw } else { t0 }, end: start + t1, text, sure: p });
        }
    }
    Ok(WhisperHeard { language, words })
}

type OpenFn = unsafe extern "C" fn(*const c_char, i32) -> *mut c_void;
type CloseFn = unsafe extern "C" fn(*mut c_void);
type AbortFn = unsafe extern "C" fn(*mut c_void);
type TranscribeFn = unsafe extern "C" fn(*mut c_void, *const f32, i32, *const c_char, i32) -> *mut c_char;
type FreeFn = unsafe extern "C" fn(*mut c_char);

#[cfg(windows)]
const LIB_NAMES: [&str; 2] = ["nuvio_whisper.dll", "vysetv_llama.dll"];
#[cfg(target_os = "linux")]
const LIB_NAMES: [&str; 2] = ["libnuvio_whisper.so", "libvysetv_llama.so"];
#[cfg(not(any(windows, target_os = "linux")))]
const LIB_NAMES: [&str; 2] = ["libnuvio_whisper.dylib", "libvysetv_llama.dylib"];

fn load_library() -> Option<libloading::Library> {
    if let Ok(own) = std::env::var("NUVIO_WHISPER_LIB") {
        if !own.is_empty() {
            if let Ok(library) = unsafe { libloading::Library::new(&own) } {
                return Some(library);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in LIB_NAMES {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    if let Ok(library) = unsafe { libloading::Library::new(&candidate) } {
                        return Some(library);
                    }
                }
            }
        }
    }
    for name in LIB_NAMES {
        if let Ok(library) = unsafe { libloading::Library::new(name) } {
            return Some(library);
        }
    }
    None
}

/// Whether this build can sync by the words spoken: the native bridge library is loadable
/// (looked up once).
pub fn whisper_offered() -> bool {
    static OFFERED: OnceLock<bool> = OnceLock::new();
    *OFFERED.get_or_init(|| match load_library() {
        Some(library) => unsafe {
            library.get::<TranscribeFn>(b"nuvio_whisper_transcribe\0").is_ok()
                || library.get::<TranscribeFn>(b"vysetv_whisper_transcribe\0").is_ok()
        },
        None => false,
    })
}

/// A loaded Whisper model. One stretch at a time ([`WhisperEngine::hear`] serializes);
/// [`WhisperEngine::abort`] stops the one under way from another thread.
pub struct WhisperEngine {
    _lib: libloading::Library,
    handle: usize, // *mut c_void as usize, so abort can run from any thread
    close_fn: CloseFn,
    abort_fn: AbortFn,
    transcribe_fn: TranscribeFn,
    free_fn: FreeFn,
    turn: std::sync::Mutex<()>,
}

impl WhisperEngine {
    /// The model at `model_path` loaded, or `None` (no library, or the file doesn't load).
    pub fn open(model_path: &Path, model: &WhisperModel) -> Option<Self> {
        Self::open_at(model_path, model.aheads)
    }

    fn open_at(model_path: &Path, aheads: i32) -> Option<Self> {
        let library = load_library()?;
        let (open_fn, close_fn, abort_fn, transcribe_fn, free_fn) = unsafe {
            // (Lookups are written out: each symbol is a different fn type.)
            let open: libloading::Symbol<OpenFn> = library
                .get(b"nuvio_whisper_open\0")
                .or_else(|_| library.get(b"vysetv_whisper_open\0"))
                .ok()?;
            let close: libloading::Symbol<CloseFn> = library
                .get(b"nuvio_whisper_close\0")
                .or_else(|_| library.get(b"vysetv_whisper_close\0"))
                .ok()?;
            let abort: libloading::Symbol<AbortFn> = library
                .get(b"nuvio_whisper_abort\0")
                .or_else(|_| library.get(b"vysetv_whisper_abort\0"))
                .ok()?;
            let transcribe: libloading::Symbol<TranscribeFn> = library
                .get(b"nuvio_whisper_transcribe\0")
                .or_else(|_| library.get(b"vysetv_whisper_transcribe\0"))
                .ok()?;
            let free: libloading::Symbol<FreeFn> = library
                .get(b"nuvio_whisper_free\0")
                .or_else(|_| library.get(b"vysetv_whisper_free\0"))
                .ok()?;
            (*open, *close, *abort, *transcribe, *free)
        };
        let path = CString::new(model_path.to_string_lossy().as_bytes()).ok()?;
        let handle = unsafe { open_fn(path.as_ptr(), aheads) };
        if handle.is_null() {
            return None;
        }
        Some(Self { _lib: library, handle: handle as usize, close_fn, abort_fn, transcribe_fn, free_fn, turn: std::sync::Mutex::new(()) })
    }

    /// The words in `pcm` (16 kHz mono, -1..1), their times counted from `start` (film
    /// seconds); `None` when stopped or failed. `language`: a code, or "auto". `threads`:
    /// 0 = the library's own choice (up to four).
    pub fn hear(&self, pcm: &[f32], start: f64, language: &str, threads: i32) -> Option<WhisperHeard> {
        let _guard = self.turn.lock().ok()?;
        let lang = CString::new(language).ok()?;
        let result = unsafe { (self.transcribe_fn)(self.handle as *mut c_void, pcm.as_ptr(), pcm.len() as i32, lang.as_ptr(), threads) };
        if result.is_null() {
            return None;
        }
        let text = unsafe { std::ffi::CStr::from_ptr(result) }.to_string_lossy().into_owned();
        unsafe { (self.free_fn)(result) };
        parse_whisper(&text, start).ok()
    }

    /// Stops the stretch being heard (its [`WhisperEngine::hear`] answers `None` soon after).
    pub fn abort(&self) {
        if self.handle != 0 {
            unsafe { (self.abort_fn)(self.handle as *mut c_void) };
        }
    }
}

impl Drop for WhisperEngine {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe { (self.close_fn)(self.handle as *mut c_void) };
            self.handle = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex as StdMutex};

    #[test]
    fn parses_whisper_answers() {
        let heard = parse_whisper(r#"{"lang":"en","words":[[0.10,0.40,-1," hello",0.9],[0.50,0.90,0.55,"world",0.8]]}"#, 100.0).unwrap();
        assert_eq!(heard.language, "en");
        assert_eq!(heard.words.len(), 2);
        // Without DTW the piece's time is used; with it, the word's own.
        assert!((heard.words[0].start - 100.10).abs() < 1e-9);
        assert!((heard.words[1].start - 100.55).abs() < 1e-9);
        assert!((heard.words[1].end - 100.90).abs() < 1e-9);
        assert_eq!(heard.words[1].text, "world");
        assert!((heard.words[0].sure - 0.9).abs() < 1e-9);
        assert!(parse_whisper("not json", 0.0).is_err());
        let empty = parse_whisper(r#"{"lang":"","words":[]}"#, 5.0).unwrap();
        assert!(empty.words.is_empty());
    }

    fn serve_once(body: Vec<u8>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
        });
        format!("http://{addr}/model.bin")
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nuvio-whisper-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn test_model(url: String, bytes: &[u8], sha256: &str) -> WhisperModel {
        WhisperModel {
            name: "Test",
            file: "ggml-test.bin",
            bytes: bytes.len() as u64,
            sha256: Box::leak(sha256.to_string().into_boxed_str()),
            aheads: 4,
            url: Box::leak(url.into_boxed_str()),
        }
    }

    #[test]
    fn downloads_checks_and_keeps_a_model() {
        let body: Vec<u8> = (0..50_000u32).map(|i| (i % 251) as u8).collect();
        let sha = format!("{:x}", Sha256::digest(&body));
        let model = test_model(serve_once(body.clone()), &body, &sha);
        let dir = temp_dir("download");
        assert!(find_model(&dir, &model).is_none());
        let progress: Arc<StdMutex<Vec<f64>>> = Arc::new(StdMutex::new(Vec::new()));
        let seen = progress.clone();
        let path = download_model(&dir, &model, &AtomicBool::new(false), &move |p| seen.lock().unwrap().push(p)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), body);
        assert_eq!(find_model(&dir, &model), Some(path.clone()));
        assert!(*progress.lock().unwrap().last().unwrap() == 1.0);
        // Already here: a second download returns at once without the server.
        assert_eq!(download_model(&dir, &model, &AtomicBool::new(false), &|_| {}).unwrap(), path);
        delete_model(&dir, &model).unwrap();
        assert!(find_model(&dir, &model).is_none());
    }

    #[test]
    fn a_damaged_download_is_rejected_and_cleaned_up() {
        let body = vec![7u8; 4096];
        let model = test_model(serve_once(body.clone()), &body, &"0".repeat(64));
        let dir = temp_dir("damaged");
        let error = download_model(&dir, &model, &AtomicBool::new(false), &|_| {}).unwrap_err();
        assert!(error.contains("damaged"), "{error}");
        assert!(find_model(&dir, &model).is_none());
        assert!(!dir.join("ggml-test.bin.part").exists());
    }

    /// End to end against a real bridge library + model + speech WAV (16 kHz mono s16):
    /// `NUVIO_WHISPER_LIB`, `NUVIO_WHISPER_MODEL` (a ggml file) and `NUVIO_WHISPER_TEST_WAV`.
    #[test]
    #[ignore]
    fn transcribes_speech_when_native_lib_and_model_are_present() {
        let (Ok(lib_path), Ok(model_path), Ok(wav_path)) = (
            std::env::var("NUVIO_WHISPER_LIB"),
            std::env::var("NUVIO_WHISPER_MODEL"),
            std::env::var("NUVIO_WHISPER_TEST_WAV"),
        ) else {
            return;
        };
        let _ = lib_path; // picked up by load_library's env lookup
        match unsafe { libloading::Library::new(&lib_path) } {
            Ok(library) => {
                let has_open = unsafe { library.get::<OpenFn>(b"nuvio_whisper_open\0") }.is_ok();
                let has_transcribe = unsafe { library.get::<TranscribeFn>(b"nuvio_whisper_transcribe\0") }.is_ok();
                eprintln!("[whisper-e2e] library loaded: open={has_open} transcribe={has_transcribe}");
            }
            Err(error) => eprintln!("[whisper-e2e] library load failed: {error}"),
        }
        // 4 = Tiny's alignment heads preset (6 is Base's; the wrong preset fails to load).
        let engine = WhisperEngine::open_at(Path::new(&model_path), 4).expect("engine opens");
        let wav = std::fs::read(&wav_path).unwrap();
        assert_eq!(&wav[0..4], b"RIFF");
        let mut at = 12usize;
        let mut pcm16: Vec<i16> = Vec::new();
        while at + 8 <= wav.len() {
            let (id, size) = (&wav[at..at + 4], u32::from_le_bytes(wav[at + 4..at + 8].try_into().unwrap()) as usize);
            if id == b"data" {
                pcm16 = wav[at + 8..(at + 8 + size).min(wav.len())].chunks_exact(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
                break;
            }
            at += 8 + size + (size % 2);
        }
        assert!(!pcm16.is_empty(), "no data chunk in {wav_path}");
        let floats: Vec<f32> = pcm16.iter().map(|sample| *sample as f32 / 32768.0).collect();
        let heard = engine.hear(&floats, 0.0, "auto", 0).expect("transcribe");
        let text = heard.words.iter().map(|word| word.text.as_str()).collect::<Vec<_>>().join(" ").to_lowercase();
        eprintln!("[whisper-e2e] lang={} text: {text}", heard.language);
        assert!(text.contains("fellow"), "expected the JFK speech, got: {text}");
    }

    #[test]
    fn a_cancelled_download_removes_the_partial_file() {
        let body = vec![3u8; 8192];
        let sha = format!("{:x}", Sha256::digest(&body));
        let model = test_model(serve_once(body.clone()), &body, &sha);
        let dir = temp_dir("cancelled");
        let cancel = AtomicBool::new(true);
        let error = download_model(&dir, &model, &cancel, &|_| {}).unwrap_err();
        assert_eq!(error, "cancelled");
        assert!(!dir.join("ggml-test.bin.part").exists());
    }
}
