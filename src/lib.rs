pub mod chords;
pub mod harmony;
pub mod parser;
pub mod transform;

pub use harmony::{detect_key, Key, Reharm, Transform};
pub use parser::{parse, ParseError, Song};
pub use transform::{harmonize, Register};
