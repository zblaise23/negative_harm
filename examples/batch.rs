//! Converts every Guitar Pro file in a folder:
//! cargo run --release --example batch -- <input folder> <output folder> [strict]

use negative_harm::{detect_key, harmonize, parse, Register};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, rest @ ..] = &args[..] else {
        return Err("usage: batch <input folder> <output folder> [strict]".into());
    };
    let register = if rest.is_empty() { Register::Follow } else { Register::Strict };
    std::fs::create_dir_all(output)?;
    let mut failed = 0;
    for entry in std::fs::read_dir(input)? {
        let path = entry?.path();
        let ext = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        if !["gtp", "gp3", "gp4", "gp5"].contains(&ext.as_str()) {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let data = std::fs::read(&path)?;
        match parse(&data) {
            Ok(song) => {
                let key = detect_key(&song);
                let out = harmonize(&data, &song, key.tonic, register);
                std::fs::write(std::path::Path::new(output).join(&name), out)?;
                println!("{}\t{}\t{}\t{:?}\ttrailing={}", name, key.tonic, key, song.version, song.trailing);
            }
            Err(e) => {
                failed += 1;
                println!("{name}\tFAILED\t{e}");
            }
        }
    }
    if failed > 0 {
        return Err(format!("{failed} file(s) failed").into());
    }
    Ok(())
}
