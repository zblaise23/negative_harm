pub mod chords;
pub mod harmony;
pub mod parser;
pub mod song;
pub mod transform;

pub use harmony::{detect_key, Key, Reharm, Transform};
pub use parser::{parse, ParseError, EXTENSIONS};
pub use song::Song;
pub use transform::{harmonize, Register};
