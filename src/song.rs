//! The parts of a song that matter for its pitches, with the byte position of
//! everything that may have to be rewritten. For TabIt files, which have to be
//! unpacked first, positions refer to the unpacked notes of a track instead.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    /// Guitar Pro 1; the number is the minor version (v1.04 = 4).
    Gp1(u8),
    Gp2,
    Gp3,
    Gp4,
    Gp500,
    Gp510,
    /// The number is the version of the file format.
    TabIt(u8),
    PowerTab,
}

impl Version {
    pub fn is_gtp(self) -> bool {
        matches!(self, Version::Gp1(_) | Version::Gp2)
    }
    pub fn is_gp5(self) -> bool {
        matches!(self, Version::Gp500 | Version::Gp510)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    Normal,
    Tied,
    Dead,
    /// Has no fret of its own; carried along without changes.
    Opaque,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Harmonic {
    /// `None` when the harmonic is a property of the whole beat (GP1-3).
    Natural { type_off: Option<usize> },
    /// Sounds a fixed interval above the fretted note.
    Fixed(i32),
    /// GP5 artificial harmonic with an explicitly stored pitch class.
    Artificial { pitch_off: usize, pitch: i32 },
    /// GP5 tapped harmonic with a stored right-hand fret.
    Tapped { fret_off: usize, fret: i32 },
}

/// A second fret stored with a note, and the position of its byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredFret {
    pub off: usize,
    pub fret: i32,
}

#[derive(Debug, Clone)]
pub struct Bend {
    pub type_off: usize,
    pub kind: u8,
    pub value_off: usize,
    /// (byte offset, value); 50 units are one semitone.
    pub points: Vec<(usize, i32)>,
}

#[derive(Debug, Clone)]
pub struct Note {
    /// String index, 0 = highest string.
    pub string: usize,
    pub kind: NoteKind,
    pub fret: i32,
    pub body: Range<usize>,
    pub flags_off: usize,
    pub type_off: Option<usize>,
    pub fret_off: usize,
    pub fingering_off: Option<usize>,
    /// Start of the effect flags, if the note has effects (GP3-5).
    pub effects_off: Option<usize>,
    pub grace: Option<StoredFret>,
    pub trill: Option<StoredFret>,
    pub slide_off: Option<usize>,
    pub harmonic: Option<Harmonic>,
    pub bend: Option<Bend>,
    /// Hammer-on/pull-off or slide into the next note on this string.
    pub legato: bool,
    /// GP1/2 keep per-string flags for effects and grace notes outside the note.
    pub gtp_has_note: bool,
    pub gtp_has_effect: bool,
    pub gtp_has_grace: bool,
}

impl Note {
    /// A note without any properties yet, stored from byte `off` on.
    pub(crate) fn new(string: usize, off: usize) -> Self {
        Note {
            string,
            kind: NoteKind::Opaque,
            fret: 0,
            body: off..off,
            flags_off: off,
            type_off: None,
            fret_off: off,
            fingering_off: None,
            effects_off: None,
            grace: None,
            trill: None,
            slide_off: None,
            harmonic: None,
            bend: None,
            legato: false,
            gtp_has_note: false,
            gtp_has_effect: false,
            gtp_has_grace: false,
        }
    }

    /// Sounding pitch on a string tuned to `open`.
    pub fn pitch_on(&self, open: i32) -> i32 {
        match self.harmonic {
            Some(Harmonic::Natural { .. }) => open + natural_interval(self.fret),
            _ => open + self.fret,
        }
    }

    /// A grace note can be on a string where no note follows. Then the grace
    /// note is the one whose pitch matters.
    pub(crate) fn adopt_lone_grace(&mut self) {
        if self.kind == NoteKind::Opaque {
            if let Some(grace) = self.grace.take() {
                self.kind = NoteKind::Normal;
                self.fret_off = grace.off;
                self.fret = grace.fret;
            }
        }
    }
}

/// Semitones between an open string and its natural harmonic at `fret`.
pub(crate) fn natural_interval(fret: i32) -> i32 {
    match fret {
        7 | 19 => 19,
        5 | 24 => 24,
        4 | 9 | 16 => 28,
        3 => 31,
        2 => 34,
        f => f,
    }
}

#[derive(Debug, Clone)]
pub struct Beat {
    pub track: usize,
    pub voice: usize,
    pub measure: usize,
    /// Position and length inside the measure, in quarter notes.
    pub start: f64,
    pub duration: f64,
    pub flags_off: usize,
    pub chord: Option<Range<usize>>,
    /// Position of the byte holding a beat-wide natural harmonic (GP1-3).
    pub beat_harmonic_off: Option<usize>,
    /// The string bit mask(s) followed by all note data. Empty if no notes.
    pub notes_span: Range<usize>,
    pub notes: Vec<Note>,
}

#[derive(Debug, Clone)]
pub struct Track {
    pub name: String,
    pub tuning: Vec<i32>,
    pub frets: i32,
    pub capo: i32,
    pub percussion: bool,
}

impl Track {
    /// Sounding pitch of a note on this track, capo included.
    pub fn pitch(&self, n: &Note) -> i32 {
        n.pitch_on(self.tuning[n.string] + self.capo)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct KeySig {
    pub off: usize,
    /// Sharps (positive) or flats (negative).
    pub accidentals: i32,
    pub minor: bool,
    /// Offset of the major/minor byte, where the format has one.
    pub mode_off: Option<usize>,
    /// Whether the value is a 32-bit integer rather than a single byte.
    pub wide: bool,
}

#[derive(Debug, Clone)]
pub struct Song {
    pub version: Version,
    pub title: String,
    pub artist: String,
    pub tracks: Vec<Track>,
    pub key_sigs: Vec<KeySig>,
    pub beats: Vec<Beat>,
    /// Bytes left over after the last measure. Normally zero.
    pub trailing: usize,
}
