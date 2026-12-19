pub mod harmony;
pub mod parser;
pub mod transform;

pub use harmony::{detect_key, Key};
pub use parser::{parse, ParseError, Song};
pub use transform::{harmonize, Register};
