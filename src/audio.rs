//! Dictation: microphone capture → 16 kHz mono → tinyasr streaming recognition.
//!
//! Everything audio-related lives on one dedicated thread (cpal streams are not `Send`
//! everywhere); the GUI talks to it through a command channel and receives events on another.
//! Models are downloaded once into `~/.learningharness/models/`.

use crate::config::{models_dir, DictationSettings};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use futures::channel::mpsc::UnboundedSender;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

pub const TINYASR_SAMPLE_RATE: u32 = 16_000;
const PACK_URL: &str = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models/";
const PACK_FALLBACK_URL: &str = "https://raw.githubusercontent.com/dkaraush/tinyasr/main/models/";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DictationEvent {
    /// Not-yet-final text of the current utterance.
    Partial(String),
    /// Final text appended since the last event.
    Committed(String),
    /// The speaker seems to have finished (end-of-turn probability at a pause).
    EndOfTurn,
    Recording(bool),
    /// Model download progress `(bytes_done, total_or_zero)`.
    Download(u64, u64),
    /// The models are being downloaded or loaded into memory (first use).
    Loading,
    ModelsReady,
    Error(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DictationState {
    Idle,
    Loading,
    Recording,
}

enum Command {
    Start,
    Stop,
}

struct Shared {
    queue: Mutex<Vec<f32>>,
    recording: Arc<AtomicBool>,
}

/// Owns the worker thread; cheap to clone.
#[derive(Clone)]
pub struct Dictation {
    tx: mpsc::Sender<Command>,
    pub state: Arc<Mutex<DictationState>>,
}

impl Dictation {
    /// Spawn the worker. It loads models in the background so the first dictation is quick.
    pub fn spawn(settings: DictationSettings, events: UnboundedSender<DictationEvent>) -> Dictation {
        let (tx, rx) = mpsc::channel::<Command>();
        let state = Arc::new(Mutex::new(DictationState::Idle));
        let state2 = state.clone();
        std::thread::Builder::new()
            .name("dictation".into())
            .spawn(move || worker(settings, rx, events, state2))
            .expect("spawn dictation thread");
        Dictation { tx, state }
    }

    pub fn start(&self) -> Result<(), String> {
        self.tx.send(Command::Start).map_err(|_| "dictation thread stopped".to_string())
    }

    pub fn stop(&self) -> Result<(), String> {
        self.tx.send(Command::Stop).map_err(|_| "dictation thread stopped".to_string())
    }
}

// ---------------------------------------------------------------------------
// Models
// ---------------------------------------------------------------------------

pub struct ModelPaths {
    pub asr: PathBuf,
    pub vad: PathBuf,
}

pub fn model_paths(pack: &str) -> ModelPaths {
    let dir = models_dir();
    ModelPaths { asr: dir.join(format!("{pack}.tzf")), vad: dir.join("silero_vad.onnx") }
}

/// Make sure the pack and the VAD model exist locally, reporting download progress.
pub fn ensure_models(pack: &str, mut progress: impl FnMut(u64, u64)) -> Result<ModelPaths, String> {
    let paths = model_paths(pack);
    std::fs::create_dir_all(models_dir()).map_err(|e| e.to_string())?;
    let items = [
        (dir(models_dir()).join(format!("{pack}.tzf.gz")), format!("{PACK_URL}{pack}.tzf.gz"), format!("{PACK_FALLBACK_URL}{pack}.tzf.gz"), &paths.asr),
        (dir(models_dir()).join("silero_vad.onnx.gz"), format!("{PACK_URL}silero_vad.onnx.gz"), format!("{PACK_FALLBACK_URL}silero_vad.onnx.gz"), &paths.vad),
    ];
    for (gz, url, fallback, final_path) in items {
        if final_path.exists() {
            continue;
        }
        if !gz.exists() {
            let bytes = download_with_fallback(&[&url, &fallback], &mut progress)?;
            std::fs::write(&gz, bytes).map_err(|e| format!("cannot save model: {e}"))?;
        }
        decompress(&gz, final_path)?;
        let _ = std::fs::remove_file(&gz);
    }
    Ok(paths)
}

fn dir(p: PathBuf) -> PathBuf {
    p
}

fn download_with_fallback(urls: &[&str], progress: &mut impl FnMut(u64, u64)) -> Result<Vec<u8>, String> {
    let mut last = String::new();
    for url in urls {
        match download(url, progress) {
            Ok(bytes) => return Ok(bytes),
            Err(e) => last = e,
        }
    }
    Err(format!("download failed: {last}"))
}

fn download(url: &str, progress: &mut impl FnMut(u64, u64)) -> Result<Vec<u8>, String> {
    let agent = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(600))
        .build()
        .map_err(|e| e.to_string())?;
    let mut response = agent.get(url).send().and_then(|r| r.error_for_status()).map_err(|e| format!("{url}: {e}"))?;
    let total = response.content_length().unwrap_or(0);
    let mut buffer = Vec::with_capacity(total as usize);
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let n = response.read(&mut chunk).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..n]);
        progress(buffer.len() as u64, total);
    }
    if buffer.is_empty() {
        return Err(format!("{url}: empty response"));
    }
    Ok(buffer)
}

fn decompress(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    let file = std::fs::File::open(src).map_err(|e| e.to_string())?;
    let mut decoder = flate2::read::GzDecoder::new(file);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).map_err(|e| format!("model archive is corrupt: {e}"))?;
    let tmp = dst.with_extension("tmp");
    std::fs::write(&tmp, &out).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dst).map_err(|e| e.to_string())?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Resampling (mono f32, any ratio)
// ---------------------------------------------------------------------------

/// Windowed-sinc resampler. Keeps a sliding window of input around the current output position.
pub struct Resampler {
    ratio: f64,
    cutoff: f64,
    pos: f64,
    buf: Vec<f32>,
    /// Index in `buf` that `pos` is relative to (absolute input sample index of buf[0]).
    base: f64,
}

const TAPS_HALF: usize = 16;

impl Resampler {
    pub fn new(input_rate: u32, output_rate: u32) -> Self {
        let ratio = input_rate as f64 / output_rate as f64;
        Self { ratio, cutoff: ratio.min(1.0), pos: 0.0, buf: Vec::new(), base: 0.0 }
    }

    pub fn input_rate_of(rate: u32) -> f64 {
        rate as f64
    }

    /// Push interleaved-or-mono input frames and append output samples to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.buf.extend_from_slice(input);
        let end = self.base + self.buf.len() as f64;
        while self.pos + (TAPS_HALF as f64) < end {
            let mut sum = 0.0f32;
            let center = self.pos.floor() as i64;
            for k in -(TAPS_HALF as i64)..=(TAPS_HALF as i64) {
                let idx = center + k;
                if idx < self.base as i64 {
                    continue;
                }
                let x = (self.pos - idx as f64) * self.cutoff;
                let s = if x.abs() < 1e-9 { 1.0 } else { (x * std::f64::consts::PI).sin() / (x * std::f64::consts::PI) };
                let w = 0.5 + 0.5 * (std::f64::consts::PI * (k as f64 / TAPS_HALF as f64)).cos();
                let sample = self.buf[(idx - self.base as i64) as usize];
                sum += sample * (s * w * self.cutoff) as f32;
            }
            out.push(sum);
            self.pos += self.ratio;
        }
        // Drop input that no future output can touch.
        let keep_from = ((self.pos - self.base) as usize).saturating_sub(TAPS_HALF);
        if keep_from > 0 {
            self.buf.drain(..keep_from);
            self.base += keep_from as f64;
        }
    }
}

#[cfg(test)]
mod resample_tests {
    use super::*;

    #[test]
    fn downsampling_preserves_tone_and_length() {
        let mut r = Resampler::new(48_000, 16_000);
        let mut out = Vec::new();
        let input: Vec<f32> = (0..48_000).map(|i| (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() as f32).collect();
        r.process(&input, &mut out);
        assert!((out.len() as i64 - 16_000).abs() < 64, "len {}", out.len());
        // Compare against the ideal 16 kHz sine in the steady-state region.
        let mut err = 0.0f32;
        for (i, s) in out.iter().enumerate().skip(64).take(8000) {
            let ideal = (2.0 * std::f64::consts::PI * 440.0 * i as f64 / 16_000.0).sin() as f32;
            err += (s - ideal).abs();
        }
        assert!(err / 8000.0 < 0.02, "mean abs error {}", err / 8000.0);
    }
}

// ---------------------------------------------------------------------------
// Worker
// ---------------------------------------------------------------------------

fn worker(settings: DictationSettings, commands: mpsc::Receiver<Command>, events: UnboundedSender<DictationEvent>, state: Arc<Mutex<DictationState>>) {
    let mut engine: Option<Recogniser> = None;
    let mut recording = false;
    let mut eou_since: Option<Instant> = None;
    let mut pending_start = false;
    loop {
        // Models are loaded lazily on the first Start: the app itself stays light and the
        // ~40 MB download happens only when dictation is actually used.
        if engine.is_none() && !pending_start {
            match commands.recv_timeout(Duration::from_secs(3600)) {
                Ok(Command::Start) => pending_start = true,
                Ok(Command::Stop) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            }
            *state.lock().unwrap() = DictationState::Loading;
            let _ = events.unbounded_send(DictationEvent::Loading);
            let loaded = ensure_models(&settings.pack, |done, total| {
                let _ = events.unbounded_send(DictationEvent::Download(done, total));
            })
            .and_then(|paths| Recogniser::load(paths, &settings.language));
            match loaded {
                Ok(rec) => {
                    engine = Some(rec);
                    let _ = events.unbounded_send(DictationEvent::ModelsReady);
                    // Honour a Stop that arrived while the models were loading (hold-to-talk released early).
                    while let Ok(Command::Stop) = commands.try_recv() {
                        pending_start = false;
                    }
                }
                Err(e) => {
                    let _ = events.unbounded_send(DictationEvent::Error(format!("Диктовка недоступна: {e}")));
                    // Do not spin on a missing network: wait for the next command, then retry.
                    match commands.recv_timeout(Duration::from_secs(10)) {
                        Ok(Command::Start) => {
                            let _ = events.unbounded_send(DictationEvent::Error("Модель распознавания ещё не готова, повторите".into()));
                        }
                        Ok(Command::Stop) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                    continue;
                }
            }
        }
        *state.lock().unwrap() = if recording { DictationState::Recording } else { DictationState::Idle };
        let timeout = if recording { Duration::from_millis(80) } else { Duration::from_millis(500) };
        let command = if pending_start { pending_start = false; Ok(Command::Start) } else { commands.recv_timeout(timeout) };
        match command {
            Ok(Command::Start) => {
                if recording {
                    continue;
                }
                let started = engine.as_mut().map(Recogniser::start);
                match started {
                    Some(Ok(())) => {
                        recording = true;
                        eou_since = None;
                        *state.lock().unwrap() = DictationState::Recording;
                        let _ = events.unbounded_send(DictationEvent::Recording(true));
                    }
                    Some(Err(e)) => {
                        let _ = events.unbounded_send(DictationEvent::Error(e));
                    }
                    None => {}
                }
            }
            Ok(Command::Stop) => {
                if !recording {
                    continue;
                }
                if let Some(rec) = engine.as_mut() {
                    rec.stop(&events);
                }
                recording = false;
                eou_since = None;
                *state.lock().unwrap() = DictationState::Idle;
                let _ = events.unbounded_send(DictationEvent::Recording(false));
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if recording {
            let Some(rec) = engine.as_mut() else { continue };
            let (partial, _committed, eou) = rec.pump(&events);
            if !partial.is_empty() {
                let _ = events.unbounded_send(DictationEvent::Partial(partial));
            }
            if settings.auto_stop {
                if eou && rec.has_text() {
                    eou_since.get_or_insert(Instant::now());
                }
                if eou_since.is_some_and(|t| t.elapsed() > Duration::from_millis(350)) {
                    rec.stop(&events);
                    recording = false;
                    eou_since = None;
                    *state.lock().unwrap() = DictationState::Idle;
                    let _ = events.unbounded_send(DictationEvent::Recording(false));
                }
            }
        }
    }
}

/// A loaded tinyasr session over the microphone.
struct Recogniser {
    models: &'static tinyasr::Models,
    lang: String,
    session: Option<tinyasr::Session<'static>>,
    stream: Option<cpal::Stream>,
    shared: Arc<Shared>,
    committed: String,
    partial: String,
}

impl Recogniser {
    fn load(paths: ModelPaths, lang: &str) -> Result<Recogniser, String> {
        let asr_bytes = std::fs::read(&paths.asr).map_err(|e| format!("cannot read {}: {e}", paths.asr.display()))?;
        let vad_bytes = std::fs::read(&paths.vad).map_err(|e| format!("cannot read {}: {e}", paths.vad.display()))?;
        let mut models = tinyasr::Models::load(tinyasr::Files { asr: &asr_bytes, vad: &vad_bytes }).map_err(|e| format!("cannot load speech model: {e}"))?;
        models.set_threads(2);
        // The models live for the whole process; leaking them gives the sessions a static lifetime.
        let models: &'static mut tinyasr::Models = Box::leak(Box::new(models));
        let available = models.langs();
        let lang = if available.iter().any(|l| *l == lang) { lang.to_string() } else { available.first().map(|s| s.to_string()).ok_or("model has no languages")? };
        Ok(Recogniser { models, lang, session: None, stream: None, shared: Arc::new(Shared { queue: Mutex::new(Vec::new()), recording: Arc::new(AtomicBool::new(false)) }), committed: String::new(), partial: String::new() })
    }

    fn start(&mut self) -> Result<(), String> {
        let langs: Vec<&str> = vec![self.lang.as_str()];
        let session = tinyasr::Session::new(self.models, &langs, tinyasr::Options { start_lang: self.lang.clone(), ..Default::default() });
        self.session = Some(session);
        self.committed.clear();
        self.partial.clear();
        self.shared.queue.lock().unwrap().clear();
        self.shared.recording.store(true, Ordering::SeqCst);
        let host = cpal::default_host();
        let device = host.default_input_device().ok_or("Микрофон не найден: подключите устройство ввода звука")?;
        let supported = device.default_input_config().map_err(|e| format!("Не удалось открыть микрофон: {e}"))?;
        let config: cpal::StreamConfig = supported.clone().into();
        let rate = config.sample_rate;
        let channels = config.channels as usize;
        let shared = self.shared.clone();
        let mut resampler = Resampler::new(rate, TINYASR_SAMPLE_RATE);
        let mut converted = Vec::new();
        let stream = device
            .build_input_stream(
                config,
                move |data: &[f32], _| {
                    if !shared.recording.load(Ordering::SeqCst) {
                        return;
                    }
                    let mono: Vec<f32> = data.chunks(channels.max(1)).map(|frame| frame.iter().sum::<f32>() / frame.len() as f32).collect();
                    converted.clear();
                    resampler.process(&mono, &mut converted);
                    shared.queue.lock().unwrap().extend_from_slice(&converted);
                },
                |err| log::warn!("audio input error: {err}"),
                Some(Duration::from_secs(2)),
            )
            .map_err(|e| format!("cannot open microphone: {e}"))?;
        stream.play().map_err(|e| format!("cannot start microphone: {e}"))?;
        self.stream = Some(stream);
        Ok(())
    }

    /// Feed queued audio to the recogniser; returns (partial text, committed delta, end-of-turn).
    fn pump(&mut self, events: &UnboundedSender<DictationEvent>) -> (String, String, bool) {
        let mut audio = std::mem::take(&mut *self.shared.queue.lock().unwrap());
        let mut eou = false;
        if audio.is_empty() {
            return (String::new(), String::new(), false);
        }
        let Some(session) = self.session.as_mut() else { return (String::new(), String::new(), false) };
        let mut pending: Vec<f32> = Vec::new();
        pending.append(&mut audio);
        let mut committed_delta = String::new();
        for event in session.push(&pending) {
            match event {
                tinyasr::Event::Commit(words) => {
                    let text = join_words(&words, !self.committed.is_empty());
                    self.committed.push_str(&text);
                    committed_delta.push_str(&text);
                    self.partial.clear();
                }
                tinyasr::Event::Partial { open, tail } => {
                    self.partial = join_words(&open, false) + &join_words(&tail, false);
                }
                tinyasr::Event::Eou { p, .. } => eou |= p >= 0.5,
                tinyasr::Event::Language(_) => {}
                tinyasr::Event::Replace(words) => {
                    self.committed = join_words(&words, false);
                }
            }
        }
        if !committed_delta.is_empty() {
            let _ = events.unbounded_send(DictationEvent::Committed(committed_delta.clone()));
        }
        (self.partial.clone(), committed_delta, eou)
    }

    fn has_text(&self) -> bool {
        !self.committed.is_empty() || !self.partial.is_empty()
    }

    fn stop(&mut self, events: &UnboundedSender<DictationEvent>) {
        self.shared.recording.store(false, Ordering::SeqCst);
        self.stream = None;
        self.pump(events);
        if let Some(mut session) = self.session.take() {
            for event in session.finish() {
                if let tinyasr::Event::Commit(words) = event {
                    let text = join_words(&words, !self.committed.is_empty());
                    self.committed.push_str(&text);
                    let _ = events.unbounded_send(DictationEvent::Committed(text));
                }
            }
        }
        let _ = events.unbounded_send(DictationEvent::EndOfTurn);
    }
}

fn join_words(words: &[tinyasr::Word], with_leading_space: bool) -> String {
    let mut out = String::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0 && !w.join {
            out.push(' ');
        } else if i == 0 && with_leading_space {
            out.push(' ');
        }
        out.push_str(&w.text);
    }
    out
}

/// Whether an input device exists at all (for disabling the button gracefully).
pub fn microphone_available() -> bool {
    cpal::default_host().default_input_device().is_some()
}
