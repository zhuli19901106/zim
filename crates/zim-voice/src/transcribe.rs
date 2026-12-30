//! Speech recognition: local SenseVoiceSmall by default, optional Qwen3-ASR
//! through an OpenAI-compatible HTTP API (SiliconFlow), plus optional meeting
//! note summaries through a chat model.

use crate::recorder::wav_bytes;
use crate::sensevoice::{
    clean_text, decode_and_analyze, normalize_gain, transcribe_samples, NO_SPEECH_MESSAGE,
    TARGET_SAMPLE_RATE,
};
use reqwest::blocking::{multipart, Client};
use serde_json::Value;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use zim_core::config::{Config, VoiceEngineKind};

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Normalize a base URL / full transcription URL for the remote ASR engine.
fn audio_endpoint(config: &Config) -> String {
    let endpoint = config.voice.resolved_endpoint();
    let endpoint = endpoint.trim().trim_end_matches('/');
    if endpoint.contains("/audio/transcriptions") || endpoint.ends_with("/inference") {
        endpoint.to_owned()
    } else if endpoint.ends_with("/v1") {
        format!("{endpoint}/audio/transcriptions")
    } else {
        format!("{endpoint}/v1/audio/transcriptions")
    }
}

/// Transcribe a 16-bit PCM WAV recording. Local SenseVoice runs in-process on
/// CPU; Qwen3-ASR sends a gain-normalized copy to the configured API.
pub fn transcribe_wav(config: &Config, wav: &[u8]) -> Result<String, String> {
    if wav.is_empty() {
        return Err("没有可识别的音频".into());
    }
    let audio = decode_and_analyze(wav)?;
    if !audio.has_speech() {
        return Err(NO_SPEECH_MESSAGE.into());
    }
    let samples = normalize_gain(&audio.samples);
    let raw = match config.voice.engine {
        VoiceEngineKind::SenseVoice => transcribe_samples(&config.voice, &samples)?,
        VoiceEngineKind::QwenApi => {
            let normalized_wav = wav_bytes(&samples, TARGET_SAMPLE_RATE);
            transcribe_qwen_api(config, &normalized_wav)?
        }
    };
    let text = clean_text(&raw);
    if text.is_empty() {
        return Err(NO_SPEECH_MESSAGE.into());
    }
    let text = if config.voice.post_process {
        crate::polish_transcript(&text)
    } else {
        text
    };
    if text.is_empty() {
        return Err(NO_SPEECH_MESSAGE.into());
    }
    Ok(text)
}

fn transcribe_qwen_api(config: &Config, wav: &[u8]) -> Result<String, String> {
    let api_key = config.voice.resolved_api_key();
    if api_key.is_empty() {
        return Err(
            "尚未填写 Qwen3-ASR API Key：请在“语音输入 → 语音识别”中填写 API Key".into(),
        );
    }
    let url = audio_endpoint(config);
    let model = config.voice.resolved_model();
    let part = multipart::Part::bytes(wav.to_vec())
        .file_name("zim-recording.wav")
        .mime_str("audio/wav")
        .map_err(|e| e.to_string())?;
    // SiliconFlow's transcription endpoint only documents `file` and `model`;
    // Qwen3-ASR detects the language itself and rejects OpenAI extras such as
    // `response_format` / `language` with HTTP 400.
    let form = multipart::Form::new().part("file", part).text("model", model);
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| format!("无法创建网络客户端：{e}"))?;
    let response = client
        .post(&url)
        .bearer_auth(api_key)
        .multipart(form)
        .send()
        .map_err(|error| {
            if error.is_timeout() {
                "语音识别服务超时，请检查网络后重试".to_string()
            } else {
                format!("无法连接语音识别服务：{error}")
            }
        })?;
    let status = response.status();
    let body = response.text().unwrap_or_default();
    if !status.is_success() {
        let snippet: String = body.chars().take(200).collect();
        let hint = if status.as_u16() == 401 {
            "（请检查 API Key，或在硅基流动确认已开通该模型）"
        } else {
            ""
        };
        return Err(format!(
            "语音识别服务返回 {}{}：{}",
            status.as_u16(),
            hint,
            snippet
        ));
    }
    let text = parse_transcript(&body);
    if text.is_empty() {
        return Err("语音识别服务返回了空结果".into());
    }
    Ok(text)
}

fn parse_transcript(body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        if let Some(text) = value.get("text").and_then(Value::as_str) {
            return text.trim().to_owned();
        }
        if let Some(text) = value
            .get("result")
            .and_then(|r| r.get("text"))
            .and_then(Value::as_str)
        {
            return text.trim().to_owned();
        }
        if let Some(segments) = value.get("segments").and_then(Value::as_array) {
            let joined: Vec<&str> = segments
                .iter()
                .filter_map(|s| s.get("text").and_then(Value::as_str))
                .collect();
            return joined.join("").trim().to_owned();
        }
    }
    body.trim().trim_matches('"').trim().to_owned()
}

fn chat_endpoint(config: &Config) -> String {
    let endpoint = config.llm.endpoint.trim().trim_end_matches('/');
    if endpoint.is_empty() {
        return String::new();
    }
    if endpoint.contains("/chat/completions") {
        endpoint.to_owned()
    } else if endpoint.ends_with("/v1") {
        format!("{endpoint}/chat/completions")
    } else {
        format!("{endpoint}/v1/chat/completions")
    }
}

/// Summarize a transcript into meeting-note style bullet points using the
/// configured OpenAI-compatible chat model.
pub fn summarize(config: &Config, transcript: &str) -> Result<String, String> {
    if !config.llm.enabled {
        return Err("请先启用大模型整理".into());
    }
    let url = chat_endpoint(config);
    if url.is_empty() {
        return Err("请先填写大模型服务地址".into());
    }
    let transcript = transcript.trim();
    if transcript.is_empty() {
        return Err("没有可总结的转写内容".into());
    }
    let model = config.llm.model.trim();
    if model.is_empty() {
        return Err("请先填写大模型名称".into());
    }
    let payload = serde_json::json!({
        "model": model,
        "messages": [
            {
                "role": "system",
                "content": "你是一名会议记录助手。请用简洁的中文要点总结以下转写内容，按“结论 / 要点 / 待办”组织；没有提到待办时不要编造。"
            },
            { "role": "user", "content": transcript }
        ],
        "temperature": 0.2
    });
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(90))
        .build()
        .map_err(|e| format!("无法创建网络客户端：{e}"))?;
    let mut request = client.post(&url).json(&payload);
    if !config.llm.api_key.trim().is_empty() {
        request = request.bearer_auth(config.llm.api_key.trim());
    }
    let response = request
        .send()
        .map_err(|e| format!("无法连接大模型服务（{}）：{e}", url))?;
    let status = response.status();
    let body = response.text().unwrap_or_default();
    if !status.is_success() {
        let snippet: String = body.chars().take(200).collect();
        return Err(format!("大模型服务返回 {}：{}", status.as_u16(), snippet));
    }
    let value: Value = serde_json::from_str(&body).map_err(|e| format!("无法解析大模型响应：{e}"))?;
    let content = value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .ok_or_else(|| "大模型响应中没有文本内容".to_string())?;
    Ok(content.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use zim_core::config::{QWEN_API_DEFAULT_ENDPOINT, QWEN_API_DEFAULT_MODEL};

    fn speech_wav() -> Vec<u8> {
        let rate = TARGET_SAMPLE_RATE as f32;
        let samples: Vec<f32> = (0..(rate * 1.5) as usize)
            .map(|i| {
                let t = i as f32 / rate;
                let syllable = (t * 14.0).sin().abs().powf(0.7);
                let gap = if (t * 2.0).fract() > 0.72 { 0.02 } else { 1.0 };
                (2.0 * std::f32::consts::PI * 180.0 * t).sin() * syllable * gap * 0.04
            })
            .collect();
        wav_bytes(&samples, TARGET_SAMPLE_RATE)
    }

    #[test]
    fn endpoints_are_normalized() {
        let mut config = Config::default();
        config.voice.engine = VoiceEngineKind::QwenApi;
        config.voice.endpoint.clear();
        assert_eq!(
            audio_endpoint(&config),
            format!("{QWEN_API_DEFAULT_ENDPOINT}/audio/transcriptions")
        );
        assert_eq!(config.voice.resolved_model(), QWEN_API_DEFAULT_MODEL);
        config.voice.endpoint = "https://api.example.com/v1/".into();
        assert_eq!(
            audio_endpoint(&config),
            "https://api.example.com/v1/audio/transcriptions"
        );
        config.voice.endpoint = "http://localhost:8080/inference".into();
        assert_eq!(audio_endpoint(&config), "http://localhost:8080/inference");
        config.voice.endpoint = "https://api.siliconflow.cn/v1/audio/transcriptions".into();
        assert_eq!(
            audio_endpoint(&config),
            "https://api.siliconflow.cn/v1/audio/transcriptions"
        );

        config.llm.endpoint = "https://api.example.com/v1".into();
        assert_eq!(
            chat_endpoint(&config),
            "https://api.example.com/v1/chat/completions"
        );
    }

    #[test]
    fn transcript_parsers_handle_common_shapes() {
        assert_eq!(parse_transcript(r#"{"text":"你好 世界"}"#), "你好 世界");
        assert_eq!(
            parse_transcript(r#"{"segments":[{"text":"你好"},{"text":"世界"}]}"#),
            "你好世界"
        );
        assert_eq!(parse_transcript("  plain transcript \n"), "plain transcript");
    }

    #[test]
    fn transcribe_rejects_empty_audio() {
        let config = Config::default();
        assert!(transcribe_wav(&config, &[]).is_err());
    }

    #[test]
    fn silence_is_gated_before_local_or_remote_asr() {
        let silent = wav_bytes(&vec![0.0f32; TARGET_SAMPLE_RATE as usize * 2], TARGET_SAMPLE_RATE);
        for engine in [VoiceEngineKind::SenseVoice, VoiceEngineKind::QwenApi] {
            let mut config = Config::default();
            config.voice.engine = engine;
            // No model files and no API key are needed: VAD must reject first.
            config.voice.runtime_path = "Z:\\missing-sensevoice".into();
            config.voice.api_key = "not-used".into();
            assert_eq!(transcribe_wav(&config, &silent), Err(NO_SPEECH_MESSAGE.into()));
        }
    }

    #[test]
    fn qwen_api_request_uses_siliconflow_multipart_contract() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buf = [0u8; 4096];
            let mut expected = None;
            loop {
                let n = stream.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
                if expected.is_none() {
                    if let Some(pos) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..pos]).to_ascii_lowercase();
                        let length = headers
                            .lines()
                            .find_map(|line| line.strip_prefix("content-length:"))
                            .and_then(|value| value.trim().parse::<usize>().ok())
                            .unwrap_or(0);
                        expected = Some(pos + 4 + length);
                    }
                }
                if expected.is_some_and(|total| request.len() >= total) {
                    break;
                }
            }
            let response = r#"{"text":"床前明月光，疑是地上霜。"}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response.len(),
                response
            )
            .unwrap();
            request
        });

        let mut config = Config::default();
        config.voice.engine = VoiceEngineKind::QwenApi;
        config.voice.endpoint = format!("http://127.0.0.1:{port}/v1");
        config.voice.model = "Qwen/Qwen3-ASR-0.6B".into();
        config.voice.api_key = "sk-test-key".into();
        config.voice.language = "zh".into();
        config.voice.post_process = false;
        let text = transcribe_wav(&config, &speech_wav()).unwrap();
        assert_eq!(text, "床前明月光，疑是地上霜。");

        let request = handle.join().unwrap();
        let header_end = request.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let headers = String::from_utf8_lossy(&request[..header_end]);
        let body = String::from_utf8_lossy(&request[header_end + 4..]);
        assert!(headers.starts_with("POST /v1/audio/transcriptions HTTP/1.1"));
        assert!(headers.to_ascii_lowercase().contains("authorization: bearer sk-test-key"));
        assert!(headers.to_ascii_lowercase().contains("multipart/form-data"));
        assert!(body.contains("name=\"model\""));
        assert!(body.contains("Qwen/Qwen3-ASR-0.6B"));
        assert!(!body.contains("name=\"language\""));
        assert!(!body.contains("name=\"response_format\""));
        assert!(body.contains("name=\"file\""));
        assert!(body.contains("RIFF"));
    }

    #[test]
    fn qwen_api_requires_api_key() {
        let mut config = Config::default();
        config.voice.engine = VoiceEngineKind::QwenApi;
        config.voice.api_key.clear();
        // Temporarily hide any environment fallback for this check.
        let saved = std::env::var_os("SILICONFLOW_API_KEY");
        std::env::remove_var("SILICONFLOW_API_KEY");
        let result = transcribe_wav(&config, &speech_wav());
        if let Some(value) = saved {
            std::env::set_var("SILICONFLOW_API_KEY", value);
        }
        let error = result.unwrap_err();
        assert!(error.contains("API Key"), "{error}");
    }
}
