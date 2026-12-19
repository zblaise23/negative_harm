//! Converts every Guitar Pro file in a folder:
//! cargo run --release --example batch -- <input folder> <output folder> [strict] [P|R|L|N|S|H]
//! A letter selects a neo-Riemannian transformation instead of negative harmony.

use negative_harm::{detect_key, harmonize, parse, Register, Reharm, Transform};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [input, output, rest @ ..] = &args[..] else {
        return Err("usage: batch <input folder> <output folder> [strict] [P|R|L|N|S|H]".into());
    };
    let mut register = Register::Follow;
    let mut transform = None;
    for arg in rest {
        if arg == "strict" {
            register = Register::Strict;
        } else if let Some(t) = Transform::ALL.into_iter().find(|t| *arg == t.letter().to_string()) {
            transform = Some(t);
        } else {
            return Err(format!("unknown option: {arg}").into());
        }
    }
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
                let reharm = match transform {
                    Some(t) => Reharm::NeoRiemannian(t),
                    None => Reharm::Negative { tonic: key.tonic },
                };
                let out = harmonize(&data, &song, reharm, register);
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
