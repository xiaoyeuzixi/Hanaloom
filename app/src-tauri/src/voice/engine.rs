//! 对应 sherpa-onnx v2.0.4 的 c-api.h。使用运行时绑定，使主程序在没有语音包时也能独立启动。
use super::pack;
use hanaloom_core::AppError;
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_SYSTEM32, Library};
use std::{
    ffi::{CStr, CString, c_char, c_void},
    fs::File,
    path::Path,
};

type Str = *const c_char;
type Handle = *const c_void;

#[repr(C)]
#[derive(Default)]
struct Model {
    transducer: [Str; 3],
    paraformer: [Str; 2],
    zipformer_ctc: Str,
    tokens: Str,
    threads: i32,
    provider: Str,
    debug: i32,
    model_type: Str,
    modeling_unit: Str,
    bpe_vocab: Str,
    tokens_buf: Str,
    tokens_buf_size: i32,
    nemo_ctc: Str,
    tone_ctc: Str,
    kaldi: Str,
}

#[repr(C)]
#[derive(Default)]
struct Config {
    sample_rate: i32,
    feature_dim: i32,
    model: Model,
    decoding_method: Str,
    max_active_paths: i32,
    enable_endpoint: i32,
    rule1_silence: f32,
    rule2_silence: f32,
    rule3_length: f32,
    hotwords_file: Str,
    hotwords_score: f32,
    ctc_graph: Str,
    ctc_max_active: i32,
    rule_fsts: Str,
    rule_fars: Str,
    blank_penalty: f32,
    hotwords_buf: Str,
    hotwords_buf_size: i32,
    homophone_replacer: [Str; 3],
}

fn engine_error() -> AppError {
    AppError::new("voice_engine", "无法加载本地语音引擎，请重新下载语音包。")
}

pub(super) struct Recognizer {
    recognizer: Handle,
    stream: Handle,
    accept: unsafe extern "C" fn(Handle, i32, *const f32, i32),
    ready: unsafe extern "C" fn(Handle, Handle) -> i32,
    decode: unsafe extern "C" fn(Handle, Handle),
    result: unsafe extern "C" fn(Handle, Handle) -> *const Str,
    free_result: unsafe extern "C" fn(*const Str),
    endpoint: unsafe extern "C" fn(Handle, Handle) -> i32,
    reset: unsafe extern "C" fn(Handle, Handle),
    finish: unsafe extern "C" fn(Handle),
    free_stream: unsafe extern "C" fn(Handle),
    free_recognizer: unsafe extern "C" fn(Handle),
    committed: String,
    text: String,
    // 保证函数指针的生命周期短于库，先卸载 C API，再卸载它引用的运行库。
    _api: Library,
    _runtime: Library,
    _files: Vec<File>,
}

impl Recognizer {
    pub(super) fn open(dir: &Path) -> Result<Self, AppError> {
        let files = pack::lock_files(dir)?;
        let path = |name| {
            CString::new(dir.join(name).to_string_lossy().as_bytes()).map_err(|_| engine_error())
        };
        let encoder = path("encoder.int8.onnx")?;
        let decoder = path("decoder.onnx")?;
        let joiner = path("joiner.int8.onnx")?;
        let tokens = path("tokens.txt")?;
        let config = Config {
            sample_rate: 16000,
            feature_dim: 80,
            model: Model {
                transducer: [encoder.as_ptr(), decoder.as_ptr(), joiner.as_ptr()],
                tokens: tokens.as_ptr(),
                threads: 2,
                provider: c"cpu".as_ptr(),
                ..Model::default()
            },
            decoding_method: c"greedy_search".as_ptr(),
            enable_endpoint: 1,
            rule1_silence: 2.4,
            rule2_silence: 1.2,
            rule3_length: 30.0,
            ..Config::default()
        };
        // 只打开已锁定和验证的绝对路径。其余系统依赖只从 System32 解析。
        unsafe {
            let load = |name| {
                Library::load_with_flags(dir.join(name), LOAD_LIBRARY_SEARCH_SYSTEM32)
                    .map_err(|_| engine_error())
            };
            let runtime = load("onnxruntime.dll")?;
            let api = load("sherpa-onnx-c-api.dll")?;
            macro_rules! symbol {
                ($name:literal) => {
                    *api.get(concat!("SherpaOnnx", $name))
                        .map_err(|_| engine_error())?
                };
            }
            let create: unsafe extern "C" fn(*const Config) -> Handle =
                symbol!("CreateOnlineRecognizer");
            let stream: unsafe extern "C" fn(Handle) -> Handle = symbol!("CreateOnlineStream");
            let mut instance = Self {
                recognizer: std::ptr::null(),
                stream: std::ptr::null(),
                accept: symbol!("OnlineStreamAcceptWaveform"),
                ready: symbol!("IsOnlineStreamReady"),
                decode: symbol!("DecodeOnlineStream"),
                result: symbol!("GetOnlineStreamResult"),
                free_result: symbol!("DestroyOnlineRecognizerResult"),
                endpoint: symbol!("OnlineStreamIsEndpoint"),
                reset: symbol!("OnlineStreamReset"),
                finish: symbol!("OnlineStreamInputFinished"),
                free_stream: symbol!("DestroyOnlineStream"),
                free_recognizer: symbol!("DestroyOnlineRecognizer"),
                committed: String::new(),
                text: String::new(),
                _api: api,
                _runtime: runtime,
                _files: files,
            };
            instance.recognizer = create(&config);
            if instance.recognizer.is_null() {
                return Err(engine_error());
            }
            instance.stream = stream(instance.recognizer);
            if instance.stream.is_null() {
                return Err(engine_error());
            }
            Ok(instance)
        }
    }

    pub(super) fn feed(&mut self, rate: i32, audio: &[f32]) -> Result<Option<&str>, AppError> {
        // 上游会把不同采样率的单声道输入重采样到模型的 16 kHz。
        unsafe { (self.accept)(self.stream, rate, audio.as_ptr(), audio.len() as i32) };
        self.drain()
    }

    fn drain(&mut self) -> Result<Option<&str>, AppError> {
        let mut changed = false;
        let (r, s) = (self.recognizer, self.stream);
        // 结果的首字段是 UTF-8 文本指针，只在释放该次结果之前借用。
        unsafe {
            while (self.ready)(r, s) != 0 {
                (self.decode)(r, s);
                let result = (self.result)(r, s);
                if result.is_null() {
                    return Err(engine_error());
                }
                if !(*result).is_null() {
                    let partial = CStr::from_ptr(*result).to_string_lossy();
                    self.text.clone_from(&self.committed);
                    append(&mut self.text, partial.trim());
                    changed = true;
                }
                (self.free_result)(result);
                if (self.endpoint)(r, s) != 0 {
                    self.committed.clone_from(&self.text);
                    (self.reset)(r, s);
                }
            }
        }
        Ok(changed.then_some(self.text.as_str()))
    }

    pub(super) fn complete(&mut self, rate: i32) -> Result<String, AppError> {
        // 为末尾尚不足一个解码块的词补静音，避免停下时吞掉最后一个词。
        self.feed(rate, &vec![0.0; rate as usize * 4 / 5])?;
        unsafe { (self.finish)(self.stream) };
        self.drain()?;
        Ok(std::mem::take(&mut self.text))
    }
}

fn append(text: &mut String, next: &str) {
    if text.ends_with(|c: char| c.is_ascii_alphanumeric() || ".!?,".contains(c))
        && next.starts_with(|c: char| c.is_ascii_alphanumeric())
    {
        text.push(' ');
    }
    text.push_str(next);
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        unsafe {
            if !self.stream.is_null() {
                (self.free_stream)(self.stream);
            }
            if !self.recognizer.is_null() {
                (self.free_recognizer)(self.recognizer);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints_preserve_english_spacing_and_chinese_punctuation() {
        let mut text = String::from("Hello.");
        for next in ["Next", "line.", "你好", "世界。"] {
            append(&mut text, next);
        }
        assert_eq!(text, "Hello. Next line.你好世界。");
    }

    #[test]
    #[ignore = "本机真实模型与合成语音，16 kHz 单声道 PCM，测试不采集麦克风"]
    fn offline_bilingual_streams() {
        let dir = std::path::PathBuf::from(std::env::var_os("HANALOOM_VOICE_FIXTURES").unwrap());
        for (language, rate, required) in [
            ("zh", 16000, &["你好", "语音"][..]),
            ("en", 16000, &["hello", "world"]),
            ("mixed", 16000, &["你好", "world"]),
            ("mixed", 48000, &["你好", "world"]),
            ("silence", 16000, &[]),
        ] {
            let bytes = std::fs::read(dir.join(format!("{language}.pcm"))).unwrap();
            let samples = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .flat_map(|s| {
                    std::iter::repeat_n(
                        i16::from_le_bytes(*s) as f32 / 32768.,
                        rate as usize / 16000,
                    )
                })
                .collect::<Vec<_>>();
            let mut recognizer = Recognizer::open(&dir.join("zh-en")).unwrap();
            let mut preview = false;
            for chunk in samples.chunks(640) {
                preview |= recognizer
                    .feed(rate, chunk)
                    .unwrap()
                    .is_some_and(|p| !p.is_empty());
            }
            let text = recognizer.complete(rate).unwrap();
            println!("{language} {rate} Hz: {text}");
            assert_eq!(preview, !required.is_empty());
            assert_eq!(text.is_empty(), required.is_empty());
            for word in required {
                assert!(text.to_lowercase().contains(word), "{text}");
            }
        }
    }
}
