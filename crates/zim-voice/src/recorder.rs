//! Microphone capture via cpal, resampled to 16 kHz mono 16-bit WAV.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};
use std::sync::{Arc, Mutex};
use std::time::Instant;

const TARGET_RATE: u32 = 16_000;

pub struct Recording {
    pub wav: Vec<u8>,
    pub duration_secs: f32,
}

pub struct Recorder {
    stream: Option<Stream>,
    samples: Arc<Mutex<Vec<f32>>>,
    level: Arc<Mutex<f32>>,
    input_rate: u32,
    started: Instant,
}

fn build_stream<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    channels: usize,
    samples: Arc<Mutex<Vec<f32>>>,
    level: Arc<Mutex<f32>>,
    convert: fn(T) -> f32,
) -> Result<Stream, String>
where
    T: cpal::SizedSample + 'static,
{
    if channels == 0 {
        return Err("音频输入声道数为 0".into());
    }
    device
        .build_input_stream(
            config,
            move |data: &[T], _: &cpal::InputCallbackInfo| {
                let mut sum_sq = 0.0f32;
                let mut count = 0usize;
                let mut out = match samples.lock() {
                    Ok(g) => g,
                    Err(_) => return,
                };
                for frame in data.chunks(channels) {
                    if frame.is_empty() {
                        continue;
                    }
                    let mono: f32 = frame.iter().map(|&s| convert(s)).sum::<f32>() / frame.len() as f32;
                    let mono = mono.clamp(-1.0, 1.0);
                    sum_sq += mono * mono;
                    count += 1;
                    out.push(mono);
                }
                if count > 0 {
                    let rms = (sum_sq / count as f32).sqrt();
                    if let Ok(mut l) = level.lock() {
                        *l = rms.min(1.0);
                    }
                }
            },
            |err| {
                let _ = err;
            },
            None,
        )
        .map_err(|e| format!("无法打开音频输入设备：{e}"))
}

impl Recorder {
    pub fn start() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host
            .default_input_device()
            .ok_or_else(|| "未找到可用的麦克风输入设备".to_string())?;
        let supported = device
            .default_input_config()
            .map_err(|e| format!("无法读取麦克风配置：{e}"))?;
        let input_rate = supported.sample_rate().0;
        let channels = supported.channels() as usize;
        let config = supported.config();
        let samples = Arc::new(Mutex::new(Vec::<f32>::with_capacity(input_rate as usize * 30)));
        let level = Arc::new(Mutex::new(0.0f32));

        let stream = match supported.sample_format() {
            SampleFormat::F32 => build_stream::<f32>(
                &device,
                &config,
                channels,
                Arc::clone(&samples),
                Arc::clone(&level),
                |s| s,
            )?,
            SampleFormat::I16 => build_stream::<i16>(
                &device,
                &config,
                channels,
                Arc::clone(&samples),
                Arc::clone(&level),
                |s| f32::from(s) / 32768.0,
            )?,
            SampleFormat::U16 => build_stream::<u16>(
                &device,
                &config,
                channels,
                Arc::clone(&samples),
                Arc::clone(&level),
                |s| (f32::from(s) - 32768.0) / 32768.0,
            )?,
            other => return Err(format!("不支持的麦克风采样格式：{other:?}")),
        };
        stream.play().map_err(|e| format!("无法开始录音：{e}"))?;
        Ok(Self {
            stream: Some(stream),
            samples,
            level,
            input_rate,
            started: Instant::now(),
        })
    }

    pub fn level(&self) -> f32 {
        self.level.lock().map(|g| *g).unwrap_or(0.0)
    }

    pub fn elapsed_secs(&self) -> f32 {
        self.started.elapsed().as_secs_f32()
    }

    /// WAV snapshot of everything captured so far (used for live transcription
    /// previews while recording).
    pub fn snapshot_wav(&self) -> Vec<u8> {
        let samples = self
            .samples
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        if samples.is_empty() {
            return Vec::new();
        }
        let resampled = resample_linear(&samples, self.input_rate, TARGET_RATE);
        wav_bytes(&resampled, TARGET_RATE)
    }

    pub fn stop(mut self) -> Result<Recording, String> {
        self.stream.take();
        let raw = match self.samples.lock() {
            Ok(mut g) => std::mem::take(&mut *g),
            Err(_) => return Err("无法读取录音数据".into()),
        };
        if raw.is_empty() {
            return Err("没有采集到音频数据".into());
        }
        let resampled = resample_linear(&raw, self.input_rate, TARGET_RATE);
        let duration_secs = resampled.len() as f32 / TARGET_RATE as f32;
        let wav = wav_bytes(&resampled, TARGET_RATE);
        Ok(Recording { wav, duration_secs })
    }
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

/// Encode mono f32 samples as a 16-bit PCM WAV file.
pub fn wav_bytes(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &sample in samples {
        let value = (sample.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_header_is_valid() {
        let samples = vec![0.0, 0.5, -0.5, 1.0, -1.0];
        let wav = wav_bytes(&samples, 16_000);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(wav.len(), 44 + samples.len() * 2);
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 10);
    }

    #[test]
    fn linear_resampler_keeps_duration() {
        let input = vec![0.1f32; 48_000];
        let out = resample_linear(&input, 48_000, 16_000);
        assert_eq!(out.len(), 16_000);
        assert!((out[0] - 0.1).abs() < 1e-6);
    }
}
