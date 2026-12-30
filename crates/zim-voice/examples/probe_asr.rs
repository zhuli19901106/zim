use std::fs;
use zim_core::config::Config;

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: probe_asr <wav-file>");
        return;
    };
    let wav = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("cannot read {path}: {error}");
            return;
        }
    };
    let config = Config::load().normalized();
    match zim_voice::transcribe_wav(&config, &wav) {
        Ok(text) => println!("{text}"),
        Err(error) => eprintln!("ERROR: {error}"),
    }
}
