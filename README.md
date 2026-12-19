# Negative Harmony for Guitar Pro

A small desktop app that reharmonizes Guitar Pro tabs. Open a file, pick a style, and save a new tab with every pitched part transformed and re-fingered for the same tuning.

It offers negative harmony and six neo-Riemannian transformations, and reads Guitar Pro 1-5 files (`.gtp`, `.gp3`, `.gp4`, `.gp5`).

## Usage

1. Open a Guitar Pro file with the button, or drop it on the window.
2. Choose a **style**.
3. For negative harmony, check the **key center**. It is detected from the music, but you can change it.
4. Choose a **register**:
   - **Stay close to the original octave** moves the mirror by octaves, preferably between phrases, to keep each part near where it was.
   - **Strict mirror** keeps one fixed axis per track (or per chord, for neo-Riemannian styles), so melodies are inverted exactly, as far as the instrument's range allows.
5. Click **Harmonize and save as...**. The result is saved in the same format as the original.

## Styles

### Negative harmony

Every pitch is mirrored around the axis halfway between the tonic and its fifth. In C, that swaps C/G, D/F, E/Eb, A/Bb, B/Ab and F#/Db:

| Original | C  | Dm | Em | F  | G  | G7  | Am |
|----------|----|----|----|----|----|-----|----|
| Negative | Cm | Bb | Ab | Gm | Fm | Fm6 | Eb |

### Neo-Riemannian transformations

These are mirrors too, but the axis follows the current chord instead of the key. The app estimates the underlying major or minor triad from all pitched tracks together, and melodies are mirrored along with their chord.

| Style | Name                  | Example    |
|-------|-----------------------|------------|
| P     | Parallel              | C <-> Cm   |
| R     | Relative              | C <-> Am   |
| L     | Leading-tone exchange | C <-> Em   |
| N     | Nebenverwandt         | C <-> Fm   |
| S     | Slide                 | C <-> C#m  |
| H     | Hexatonic pole        | C <-> Abm  |

## What happens to the tab

- Notes get new strings and frets, chosen to limit stretches and hand movement.
- Bends of a semitone or more are inverted. Slides into or out of a note change direction.
- Grace notes, trills and harmonics are adjusted to match. Natural harmonics with no equivalent become artificial ones.
- Chord diagrams and fingering hints are removed, since they no longer apply.
- Key signatures are updated for negative harmony if the file appears to use them. Neo-Riemannian styles leave them alone.
- Percussion tracks are left unchanged.

## Building

You need [Rust](https://rustup.rs) 1.86 or later.

```sh
git clone https://github.com/zblaise23/negative_harm.git
cd negative_harm
cargo run --release
```

The executable ends up in `target/release`. With the MSVC toolchain on Windows, the C runtime is linked in, so `negative_harm.exe` can be copied and run on its own.

Run the tests with `cargo test`.

## Converting a whole folder

```sh
cargo run --release --example batch -- <input folder> <output folder> [strict] [P|R|L|N|S|H]
```

This uses negative harmony with the detected key of each file, unless you pass the letter of a neo-Riemannian style. Use a separate output folder: files keep their names and overwrite any that already exist there.

## Using it as a library

```rust,no_run
use negative_harm::{detect_key, harmonize, parse, Register, Reharm};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let data = std::fs::read("song.gp5")?;
    let song = parse(&data)?;
    let tonic = detect_key(&song).tonic;
    let out = harmonize(&data, &song, Reharm::Negative { tonic }, Register::Follow);
    std::fs::write("song (negative).gp5", out)?;
    Ok(())
}
```

## Limitations

- Guitar Pro 6 and newer files (`.gpx`, `.gp`) are not supported. Export them as `.gp5` first.
- Key and chord detection are estimates. Chords are reduced to major or minor triads, so ambiguous passages may not transform as you expect.

## License

[MIT](LICENSE)
