pub mod chords;
pub mod gp5;
pub mod harmony;
pub mod parser;
mod powertab;
pub mod song;
mod tabit;
pub mod transform;

pub use gp5::to_gp5;
pub use harmony::{detect_key, Key, Reharm, Transform};
pub use parser::{parse, ParseError, EXTENSIONS};
pub use song::Song;
pub use transform::{harmonize, Register};
