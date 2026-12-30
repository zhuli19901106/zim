use std::fs;
use zim_core::engine::{EngineSettings, PinyinEngine};

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(out) = args.next() else {
        eprintln!("usage: probe <out-file> <input>...");
        return;
    };
    let mut engine = PinyinEngine::new(EngineSettings {
        page_size: 9,
        ..EngineSettings::default()
    });
    if let Some(path) = std::env::var_os("ZIM_USER_MODEL") {
        engine = engine.with_user_model(zim_core::user_model::UserModel::load(
            std::path::Path::new(&path),
        ));
    }
    let mut lines = Vec::new();
    for input in args {
        let candidates = engine.candidates(&input, Some(9));
        let rendered: Vec<String> = candidates
            .iter()
            .map(|c| format!("{}[{:?},w={},s={}]", c.text, c.quality, c.weight, c.score))
            .collect();
        lines.push(format!("{input} => {}", rendered.join(", ")));
    }
    fs::write(out, lines.join("\n") + "\n").unwrap();
}
