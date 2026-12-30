//! Voice recording + transcription support for Zim (meeting note style).

pub mod postprocess;
pub mod recorder;
pub mod sensevoice;
pub mod store;
pub mod transcribe;

pub use postprocess::polish_transcript;
pub use recorder::{wav_bytes, Recorder};
pub use sensevoice::{NO_SPEECH_MESSAGE, DecodedAudio, SpeechStats};
pub use store::{now_secs, VoiceSession, VoiceStore};
pub use transcribe::{summarize, transcribe_wav};
