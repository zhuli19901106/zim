//! Local SenseVoiceSmall inference through sherpa-onnx, plus lightweight WAV
//! decoding, voice-activity gating and automatic gain normalization.

use sherpa_onnx::{
    OfflineRecognizer, OfflineRecognizerConfig, OfflineSenseVoiceModelConfig,
};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use zim_core::config::VoiceConfig;

pub const TARGET_SAMPLE_RATE: u32 = 16_000;
/// Returned when the recording is silent / too short / only background noise.
pub const NO_SPEECH_MESSAGE: &str = "未检测到有效语音";

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeechStats {
    pub duration_secs: f32,
    pub peak: f32,
    pub rms: f32,
    pub noise_floor: f32,
    pub active_ratio: f32,
    pub active_frames: usize,
    pub total_frames: usize,
}

#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub samples: Vec<f32>,
    pub stats: SpeechStats,
}

impl DecodedAudio {
    pub fn has_speech(&self) -> bool {
        self.stats.duration_secs >= 0.30
            && self.stats.peak >= 0.003
            && self.stats.active_frames >= 6
            && self.stats.active_ratio >= 0.03
    }
}

/// Decode a PCM16 WAV into 16 kHz mono float samples and compute VAD stats.
pub fn decode_and_analyze(wav: &[u8]) -> Result<DecodedAudio, String> {
    if wav.len() < 12 || &wav[0..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err("录音不是有效的 WAV 文件".into());
    }
    let mut format_tag = 0u16;
    let mut channels = 0usize;
    let mut sample_rate = 0u32;
    let mut bits = 0u16;
    let mut data: Option<&[u8]> = None;
    let mut pos = 12usize;
    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let declared = u32::from_le_bytes(wav[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let start = pos + 8;
        let end = start.saturating_add(declared).min(wav.len());
        if id == b"fmt " && end.saturating_sub(start) >= 16 {
            format_tag = u16::from_le_bytes(wav[start..start + 2].try_into().unwrap());
            channels = u16::from_le_bytes(wav[start + 2..start + 4].try_into().unwrap()) as usize;
            sample_rate = u32::from_le_bytes(wav[start + 4..start + 8].try_into().unwrap());
            bits = u16::from_le_bytes(wav[start + 14..start + 16].try_into().unwrap());
        } else if id == b"data" {
            data = Some(&wav[start..end]);
            break;
        }
        pos = start.saturating_add(declared).saturating_add(declared & 1);
    }
    if !matches!(format_tag, 1 | 0xFFFE) || bits != 16 || channels == 0 || sample_rate == 0 {
        return Err("仅支持 16 位 PCM WAV 录音".into());
    }
    let bytes = data.ok_or_else(|| "录音文件缺少音频数据".to_string())?;
    let frame_bytes = channels * 2;
    let frames = bytes.len() / frame_bytes;
    let mut mono = Vec::with_capacity(frames);
    for frame in bytes[..frames * frame_bytes].chunks_exact(frame_bytes) {
        let mut sum = 0.0f32;
        for sample in frame.chunks_exact(2) {
            sum += f32::from(i16::from_le_bytes([sample[0], sample[1]])) / 32768.0;
        }
        mono.push(sum / channels as f32);
    }
    let samples = if sample_rate == TARGET_SAMPLE_RATE {
        mono
    } else {
        resample_linear(&mono, sample_rate, TARGET_SAMPLE_RATE)
    };
    let stats = analyze_samples(&samples);
    Ok(DecodedAudio { samples, stats })
}

fn resample_linear(input: &[f32], in_rate: u32, out_rate: u32) -> Vec<f32> {
    if in_rate == 0 || out_rate == 0 || input.is_empty() {
        return Vec::new();
    }
    if in_rate == out_rate {
        return input.to_vec();
    }
    let ratio = f64::from(in_rate) / f64::from(out_rate);
    let out_len = ((input.len() as f64) * f64::from(out_rate) / f64::from(in_rate)).round() as usize;
    let mut out = Vec::with_capacity(out_len.max(1));
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = pos - idx as f64;
        let a = input.get(idx).copied().unwrap_or(0.0);
        let b = input.get(idx + 1).copied().unwrap_or(a);
        out.push(a + (b - a) * frac as f32);
    }
    out
}

/// Energy-based VAD using 20 ms frames. Thresholds adapt to the recording's
/// noise floor, so quiet microphones still pass while steady noise does not.
fn analyze_samples(samples: &[f32]) -> SpeechStats {
    let frame_len = (TARGET_SAMPLE_RATE as usize / 50).max(1); // 20 ms
    let total_frames = samples.len() / frame_len;
    let peak = samples.iter().fold(0.0f32, |acc, s| acc.max(s.abs()));
    if total_frames == 0 {
        return SpeechStats {
            duration_secs: samples.len() as f32 / TARGET_SAMPLE_RATE as f32,
            peak,
            rms: 0.0,
            noise_floor: 0.0,
            active_ratio: 0.0,
            active_frames: 0,
            total_frames: 0,
        };
    }
    let mut frame_rms = Vec::with_capacity(total_frames);
    let mut sum_sq = 0.0f64;
    for frame in samples.chunks_exact(frame_len) {
        let sq: f64 = frame.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
        frame_rms.push((sq / frame_len as f64).sqrt() as f32);
        sum_sq += sq;
    }
    let mut sorted = frame_rms.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let noise_floor = sorted[(sorted.len() as f32 * 0.2) as usize];
    let max_frame = *sorted.last().unwrap_or(&0.0);
    let threshold = (noise_floor * 2.5).max(max_frame * 0.06).max(0.0010);
    let active_frames = frame_rms.iter().filter(|r| **r > threshold).count();
    SpeechStats {
        duration_secs: samples.len() as f32 / TARGET_SAMPLE_RATE as f32,
        peak,
        rms: (sum_sq / (total_frames * frame_len) as f64).sqrt() as f32,
        noise_floor,
        active_ratio: active_frames as f32 / total_frames as f32,
        active_frames,
        total_frames,
    }
}

/// Lift quiet recordings toward a comfortable level before ASR. Gain is capped
/// at 12x so pure silence is never blown up into noise.
pub fn normalize_gain(samples: &[f32]) -> Vec<f32> {
    let peak = samples.iter().fold(0.0f32, |acc, s| acc.max(s.abs()));
    if peak <= 1e-5 {
        return samples.to_vec();
    }
    let gain = (0.5 / peak).clamp(1.0, 12.0);
    if (gain - 1.0).abs() < 0.02 {
        return samples.to_vec();
    }
    samples
        .iter()
        .map(|s| (s * gain).clamp(-0.98, 0.98))
        .collect()
}

/// Remove SenseVoice control tags such as `<|zh|>` if the runtime leaves any.
pub fn clean_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(start) = rest.find("<|") {
            out.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            if let Some(end) = after.find("|>") {
                rest = &after[end + 2..];
                continue;
            }
            out.push_str(&rest[start..]);
            break;
        }
        out.push_str(rest);
        break;
    }
    out.trim().to_owned()
}

fn dir_model(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let tokens = dir.join("tokens.txt");
    if !tokens.is_file() {
        return None;
    }
    for name in ["model.int8.onnx", "model.onnx"] {
        let model = dir.join(name);
        if model.is_file() {
            return Some((model, tokens));
        }
    }
    None
}

fn configured_model(value: &str) -> Option<(PathBuf, PathBuf)> {
    let path = PathBuf::from(value);
    if path.is_dir() {
        return dir_model(&path);
    }
    if path.is_file() {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if name.ends_with(".onnx") {
            let tokens = path.with_file_name("tokens.txt");
            if tokens.is_file() {
                return Some((path, tokens));
            }
        } else if name == "tokens.txt" {
            for model_name in ["model.int8.onnx", "model.onnx"] {
                let model = path.with_file_name(model_name);
                if model.is_file() {
                    return Some((model, path));
                }
            }
        }
    }
    None
}

/// Locate the SenseVoice model directory: explicit config first, then the
/// installed location, then development assets.
pub fn resolve_model(config: &VoiceConfig) -> Result<(PathBuf, PathBuf), String> {
    let configured = config.runtime_path.trim();
    if !configured.is_empty() {
        return configured_model(configured).ok_or_else(|| {
            format!(
                "本地 SenseVoice 模型目录无效：{configured}（需要 model.int8.onnx / model.onnx 和 tokens.txt）"
            )
        });
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("ZIM_SENSEVOICE_DIR") {
        if !dir.trim().is_empty() {
            candidates.push(PathBuf::from(dir));
        }
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        candidates.push(PathBuf::from(&appdata).join("zim").join("models").join("sensevoice"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(&local).join("zim").join("sensevoice"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("sensevoice"));
            candidates.push(dir.join("models").join("sensevoice"));
            for ancestor in dir.ancestors().skip(1).take(4) {
                candidates.push(ancestor.join("assets").join("sensevoice"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("assets").join("sensevoice"));
    }
    candidates
        .into_iter()
        .find_map(|dir| dir_model(&dir))
        .ok_or_else(|| {
            "未找到本地 SenseVoice 模型，请重新运行 install-tsf.cmd 部署本地语音模型".into()
        })
}

fn sense_language(language: &str) -> &'static str {
    let value = language.trim().to_ascii_lowercase();
    let head = value.split(['-', '_']).next().unwrap_or("");
    match head {
        "zh" | "cmn" | "chinese" => "zh",
        "en" | "english" => "en",
        "yue" | "cantonese" => "yue",
        "ja" | "japanese" => "ja",
        "ko" | "korean" => "ko",
        _ => "auto",
    }
}

struct CachedRecognizer {
    model: PathBuf,
    tokens: PathBuf,
    language: &'static str,
    recognizer: OfflineRecognizer,
}

static RECOGNIZER: OnceLock<Mutex<Option<CachedRecognizer>>> = OnceLock::new();

/// Transcribe already decoded, gain-normalized 16 kHz mono samples locally.
pub fn transcribe_samples(
    config: &VoiceConfig,
    samples: &[f32],
) -> Result<String, String> {
    if samples.is_empty() {
        return Err(NO_SPEECH_MESSAGE.into());
    }
    let (model, tokens) = resolve_model(config)?;
    let language = sense_language(&config.language);
    let mut guard = RECOGNIZER
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let needs_reload = match guard.as_ref() {
        Some(cached) => {
            cached.model != model || cached.tokens != tokens || cached.language != language
        }
        None => true,
    };
    if needs_reload {
        *guard = None;
        let mut recognizer_config = OfflineRecognizerConfig::default();
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(4) as i32)
            .unwrap_or(4)
            .max(1);
        recognizer_config.model_config.sense_voice = OfflineSenseVoiceModelConfig {
            model: Some(model.to_string_lossy().into_owned()),
            language: Some(language.to_owned()),
            use_itn: true,
        };
        recognizer_config.model_config.tokens = Some(tokens.to_string_lossy().into_owned());
        recognizer_config.model_config.num_threads = threads;
        recognizer_config.model_config.provider = Some("cpu".into());
        let recognizer = OfflineRecognizer::create(&recognizer_config).ok_or_else(|| {
            "无法加载本地 SenseVoice 模型，请重新运行 install-tsf.cmd 或检查模型文件".to_string()
        })?;
        *guard = Some(CachedRecognizer {
            model,
            tokens,
            language,
            recognizer,
        });
    }
    let cached = guard.as_ref().expect("recognizer loaded above");
    let stream = cached.recognizer.create_stream();
    stream.accept_waveform(TARGET_SAMPLE_RATE as i32, samples);
    cached.recognizer.decode(&stream);
    let text = stream
        .get_result()
        .map(|result| result.text)
        .unwrap_or_default();
    Ok(clean_text(&text))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::wav_bytes;

    fn speech_like(seconds: f32) -> Vec<f32> {
        let rate = TARGET_SAMPLE_RATE as f32;
        let total = (rate * seconds) as usize;
        (0..total)
            .map(|i| {
                let t = i as f32 / rate;
                // Speech-like syllable envelope with gaps between words.
                let syllable = (t * 14.0).sin().abs().powf(0.7);
                let gap = if (t * 2.0).fract() > 0.72 { 0.02 } else { 1.0 };
                let tone = 0.7 * (2.0 * std::f32::consts::PI * 180.0 * t).sin()
                    + 0.3 * (2.0 * std::f32::consts::PI * 900.0 * t).sin();
                tone * syllable * gap * 0.04
            })
            .collect()
    }

    #[test]
    fn silence_and_short_taps_are_rejected() {
        let silent = wav_bytes(&vec![0.0f32; 16_000 * 2], TARGET_SAMPLE_RATE);
        let decoded = decode_and_analyze(&silent).unwrap();
        assert!(!decoded.has_speech());

        let tap = wav_bytes(&speech_like(0.2), TARGET_SAMPLE_RATE);
        let decoded = decode_and_analyze(&tap).unwrap();
        assert!(!decoded.has_speech(), "{:?}", decoded.stats);
    }

    #[test]
    fn steady_noise_is_rejected_but_quiet_speech_passes() {
        let noise: Vec<f32> = (0..16_000 * 2)
            .map(|i| {
                let t = i as f32 / TARGET_SAMPLE_RATE as f32;
                0.004 * (2.0 * std::f32::consts::PI * 120.0 * t).sin()
            })
            .collect();
        let noise = decode_and_analyze(&wav_bytes(&noise, TARGET_SAMPLE_RATE)).unwrap();
        assert!(!noise.has_speech(), "{:?}", noise.stats);

        let quiet = speech_like(2.0);
        let speech = decode_and_analyze(&wav_bytes(&quiet, TARGET_SAMPLE_RATE)).unwrap();
        assert!(speech.has_speech(), "{:?}", speech.stats);
    }

    #[test]
    fn gain_supports_quiet_recordings_and_leaves_loud_ones_alone() {
        let quiet: Vec<f32> = (0..1000).map(|i| 0.01 * (i as f32).sin()).collect();
        let lifted = normalize_gain(&quiet);
        let peak = lifted.iter().fold(0.0f32, |a, s| a.max(s.abs()));
        assert!((peak - 0.12).abs() < 0.01, "peak {peak}");
        let loud: Vec<f32> = vec![0.8, -0.8];
        assert_eq!(normalize_gain(&loud), loud);
    }

    #[test]
    fn strips_sense_voice_control_tags() {
        assert_eq!(clean_text("<|zh|><|NEUTRAL|>你好世界"), "你好世界");
        assert_eq!(clean_text(" 你好 <|Speech|> 世界 "), "你好  世界");
    }
}
