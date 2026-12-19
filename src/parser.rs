//! Reads Guitar Pro 1-5 files, recording the byte position of everything that
//! depends on pitch. The rest of the file is only skipped over, so the writer
//! can copy it through untouched.

use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ParseError {}

type Res<T> = Result<T, ParseError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    /// Guitar Pro 1; the number is the minor version (v1.04 = 4).
    Gp1(u8),
    Gp2,
    Gp3,
    Gp4,
    Gp500,
    Gp510,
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
    Artificial { pitch_off: usize },
    /// GP5 tapped harmonic with a stored right-hand fret.
    Tapped { fret_off: usize },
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
    pub grace_fret_off: Option<usize>,
    pub trill_fret_off: Option<usize>,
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
    /// A grace note can be on a string where no note follows. Then the grace
    /// note is the one whose pitch matters.
    fn adopt_lone_grace(&mut self, data: &[u8]) {
        if self.kind == NoteKind::Opaque {
            if let Some(off) = self.grace_fret_off.take() {
                self.kind = NoteKind::Normal;
                self.fret_off = off;
                self.fret = data[off] as i32;
            }
        }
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

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn skip(&mut self, n: usize) -> Res<()> {
        match self.pos.checked_add(n) {
            Some(p) if p <= self.data.len() => {
                self.pos = p;
                Ok(())
            }
            _ => Err(ParseError(format!(
                "The file ends unexpectedly (at byte {}). It may be damaged.",
                self.pos
            ))),
        }
    }
    fn u8(&mut self) -> Res<u8> {
        self.skip(1)?;
        Ok(self.data[self.pos - 1])
    }
    fn i8(&mut self) -> Res<i32> {
        Ok(self.u8()? as i8 as i32)
    }
    fn i16(&mut self) -> Res<i32> {
        self.skip(2)?;
        let b = &self.data[self.pos - 2..];
        Ok(i16::from_le_bytes([b[0], b[1]]) as i32)
    }
    fn i32(&mut self) -> Res<i32> {
        self.skip(4)?;
        let b = &self.data[self.pos - 4..];
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn count(&mut self, what: &str, max: i32) -> Res<usize> {
        let at = self.pos;
        let n = self.i32()?;
        if (0..=max).contains(&n) {
            Ok(n as usize)
        } else {
            Err(ParseError(format!(
                "Invalid number of {what} ({n}) at byte {at}. The file may be damaged."
            )))
        }
    }
    /// Length byte followed by text stored in a field of `size` bytes, or in
    /// exactly as many bytes as needed when `size` is zero.
    fn text(&mut self, size: usize) -> Res<String> {
        let len = self.u8()? as usize;
        let field = if size > 0 { size } else { len };
        let start = self.pos;
        self.skip(field)?;
        Ok(self.data[start..start + len.min(field)]
            .iter()
            .map(|&b| b as char)
            .collect())
    }
    fn int_text(&mut self) -> Res<String> {
        let size = self.i32()?.saturating_sub(1).max(0) as usize;
        self.text(size)
    }
    fn byte_text(&mut self) -> Res<String> {
        let size = self.u8()?.saturating_sub(1) as usize;
        self.text(size)
    }
}

pub fn parse(data: &[u8]) -> Res<Song> {
    if data.starts_with(b"PK") || data.starts_with(b"BCF") {
        return Err(ParseError(
            "This is a Guitar Pro 6 or newer file. Only Guitar Pro 5 and below are supported; \
             export it as .gp5 first."
                .into(),
        ));
    }
    let mut r = Reader { data, pos: 0 };
    let version = r
        .text(30)
        .ok()
        .and_then(|v| detect_version(&v))
        .ok_or_else(|| {
            ParseError("This doesn't look like a Guitar Pro 1-5 file (.gtp, .gp3, .gp4, .gp5).".into())
        })?;
    let parser = Parser {
        r,
        v: version,
        tracks: Vec::new(),
        key_sigs: Vec::new(),
        beats: Vec::new(),
    };
    if version.is_gtp() {
        parser.gtp_song()
    } else {
        parser.song()
    }
}

fn detect_version(text: &str) -> Option<Version> {
    if !text.starts_with("FICHIER GUITAR") {
        return None;
    }
    let digits = &text[text.find(|c: char| c.is_ascii_digit())?..];
    let mut parts = digits.trim().splitn(2, '.');
    let major = parts.next()?;
    let minor: u8 = parts.next().unwrap_or("0").trim().parse().unwrap_or(0);
    match major {
        "1" => Some(Version::Gp1(minor)),
        "2" => Some(Version::Gp2),
        "3" => Some(Version::Gp3),
        "4" => Some(Version::Gp4),
        "5" if minor == 0 => Some(Version::Gp500),
        "5" => Some(Version::Gp510),
        _ => None,
    }
}

struct Parser<'a> {
    r: Reader<'a>,
    v: Version,
    tracks: Vec<Track>,
    key_sigs: Vec<KeySig>,
    beats: Vec<Beat>,
}

/// General MIDI programs without a definite pitch: woodblock, drums, reverse
/// cymbal, and the sound effects.
fn is_unpitched_program(program: i32) -> bool {
    (115..=127).contains(&program)
}

fn tuplet_ratio(n: i32) -> f64 {
    match n {
        3 => 2.0 / 3.0,
        5..=7 => 4.0 / n as f64,
        9..=13 => 8.0 / n as f64,
        _ => 1.0,
    }
}

impl Parser<'_> {
    fn finish(self, title: String, artist: String) -> Song {
        Song {
            version: self.v,
            title,
            artist,
            tracks: self.tracks,
            key_sigs: self.key_sigs,
            beats: self.beats,
            trailing: self.r.data.len() - self.r.pos,
        }
    }

    // ---- Guitar Pro 3, 4 and 5 ----

    fn song(mut self) -> Res<Song> {
        let v = self.v;
        let gp5 = v.is_gp5();
        let title = self.r.int_text()?;
        self.r.int_text()?;
        let artist = self.r.int_text()?;
        for _ in 0..if gp5 { 6 } else { 5 } {
            self.r.int_text()?;
        }
        for _ in 0..self.r.count("notice lines", 100_000)? {
            self.r.int_text()?;
        }
        if !gp5 {
            self.r.skip(1)?; // triplet feel
        }
        if v != Version::Gp3 {
            self.r.skip(4)?; // lyrics track
            for _ in 0..5 {
                self.r.skip(4)?;
                let n = self.r.count("lyric characters", 10_000_000)?;
                self.r.skip(n)?;
            }
        }
        if v == Version::Gp510 {
            self.r.skip(4 + 4 + 11)?; // RSE master effect
        }
        if gp5 {
            self.r.skip(7 * 4 + 2)?; // page setup
            for _ in 0..10 {
                self.r.int_text()?;
            }
            self.r.int_text()?; // tempo name
        }
        self.r.skip(4)?; // tempo
        if v == Version::Gp510 {
            self.r.skip(1)?; // hide tempo
        }
        let off = self.r.pos;
        let accidentals = if gp5 { self.r.i8()? } else { self.r.i32()? };
        self.key_sigs.push(KeySig { off, accidentals, minor: false, mode_off: None, wide: !gp5 });
        match v {
            Version::Gp3 => {}
            Version::Gp4 => self.r.skip(1)?,
            _ => self.r.skip(4)?,
        }
        let mut programs = Vec::with_capacity(64);
        for _ in 0..64 {
            programs.push(self.r.i32()?);
            self.r.skip(8)?;
        }
        if gp5 {
            self.r.skip(19 * 2 + 4)?; // directions, master reverb
        }
        let measures = self.r.count("measures", 100_000)?;
        let tracks = self.r.count("tracks", 1_000)?;
        for i in 0..measures {
            self.measure_header(i)?;
        }
        for i in 0..tracks {
            self.track(i, &programs)?;
        }
        match v {
            Version::Gp500 => self.r.skip(2)?,
            Version::Gp510 => self.r.skip(1)?,
            _ => {}
        }
        for m in 0..measures {
            for t in 0..tracks {
                for voice in 0..if gp5 { 2 } else { 1 } {
                    let n = self.r.count("beats", 10_000)?;
                    let mut start = 0.0;
                    for _ in 0..n {
                        start += self.beat(t, voice, m, start)?;
                    }
                }
                // Line break marker; some files omit the very last one.
                if gp5 && self.r.pos < self.r.data.len() {
                    self.r.skip(1)?;
                }
            }
        }
        Ok(self.finish(title, artist))
    }

    fn measure_header(&mut self, index: usize) -> Res<()> {
        let gp5 = self.v.is_gp5();
        if gp5 && index > 0 {
            self.r.skip(1)?;
        }
        let flags = self.r.u8()?;
        for bit in [0x01, 0x02, 0x08] {
            if flags & bit != 0 {
                self.r.skip(1)?;
            }
        }
        if !gp5 && flags & 0x10 != 0 {
            self.r.skip(1)?; // alternate ending
        }
        if flags & 0x20 != 0 {
            self.r.int_text()?; // marker
            self.r.skip(4)?;
        }
        if flags & 0x40 != 0 {
            let off = self.r.pos;
            let accidentals = self.r.i8()?;
            let minor = self.r.u8()? != 0;
            self.key_sigs.push(KeySig {
                off,
                accidentals,
                minor,
                mode_off: Some(off + 1),
                wide: false,
            });
        }
        if gp5 {
            // Alternate ending or a filler byte: one byte either way.
            self.r.skip(1)?;
            if flags & 0x03 != 0 {
                self.r.skip(4)?; // beaming
            }
            self.r.skip(1)?; // triplet feel
        }
        Ok(())
    }

    fn track(&mut self, index: usize, programs: &[i32]) -> Res<()> {
        let gp5 = self.v.is_gp5();
        if gp5 && (index == 0 || self.v == Version::Gp500) {
            self.r.skip(1)?;
        }
        let flags = self.r.u8()?;
        let name = self.r.text(40)?;
        let strings = self.r.count("strings", 7)?;
        let mut tuning = Vec::new();
        for i in 0..7 {
            let pitch = self.r.i32()?;
            if i < strings {
                tuning.push(pitch);
            }
        }
        self.r.skip(4)?; // port
        let channel = self.r.i32()? - 1;
        self.r.skip(4)?; // effect channel
        let frets = self.r.i32()?;
        let capo = self.r.i32()?;
        self.r.skip(4)?; // color
        if gp5 {
            self.r.skip(2 + 3 + 4 + 4 + 4 + 12)?;
            self.rse_instrument()?;
            if self.v == Version::Gp510 {
                self.r.skip(4)?; // equalizer
                self.r.int_text()?;
                self.r.int_text()?;
            }
        }
        let program = usize::try_from(channel)
            .ok()
            .and_then(|c| programs.get(c))
            .copied()
            .unwrap_or(0);
        let percussion =
            flags & 0x01 != 0 || channel.rem_euclid(16) == 9 || is_unpitched_program(program);
        self.tracks.push(Track { name, tuning, frets, capo, percussion });
        Ok(())
    }

    fn rse_instrument(&mut self) -> Res<()> {
        self.r.skip(if self.v == Version::Gp500 { 15 } else { 16 })
    }

    fn beat(&mut self, track: usize, voice: usize, measure: usize, start: f64) -> Res<f64> {
        let v = self.v;
        let flags_off = self.r.pos;
        let flags = self.r.u8()?;
        let status = if flags & 0x40 != 0 { self.r.u8()? } else { 1 };
        let mut duration = 2f64.powi(-self.r.i8()?.clamp(-4, 8));
        if flags & 0x01 != 0 {
            duration *= 1.5;
        }
        if flags & 0x20 != 0 {
            duration *= tuplet_ratio(self.r.i32()?);
        }
        let chord_start = self.r.pos;
        let mut chord = None;
        if flags & 0x02 != 0 {
            self.chord()?;
            chord = Some(chord_start..self.r.pos);
        }
        if flags & 0x04 != 0 {
            self.r.int_text()?;
        }
        let mut beat_harmonic = None;
        let mut beat_harmonic_off = None;
        if flags & 0x08 != 0 {
            let off = self.r.pos;
            let f1 = self.r.u8()?;
            if v == Version::Gp3 {
                if f1 & 0x20 != 0 {
                    self.r.skip(5)?; // tremolo bar or slap/pop
                }
                if f1 & 0x40 != 0 {
                    self.r.skip(2)?; // stroke
                }
                if f1 & 0x04 != 0 {
                    beat_harmonic = Some(Harmonic::Natural { type_off: None });
                    beat_harmonic_off = Some(off);
                } else if f1 & 0x08 != 0 {
                    beat_harmonic = Some(Harmonic::Fixed(12));
                }
            } else {
                let f2 = self.r.u8()?;
                if f1 & 0x20 != 0 {
                    self.r.skip(1)?; // tapping, slapping, popping
                }
                if f2 & 0x04 != 0 {
                    self.bend()?; // tremolo bar
                }
                if f1 & 0x40 != 0 {
                    self.r.skip(2)?; // stroke
                }
                if f2 & 0x02 != 0 {
                    self.r.skip(1)?; // pick stroke
                }
            }
        }
        if flags & 0x10 != 0 {
            self.mix_table()?;
        }

        let span_start = self.r.pos;
        let mask = self.r.u8()?;
        let mut notes = Vec::new();
        for string in 0..self.tracks[track].tuning.len() {
            if mask & (0x40 >> string) != 0 {
                notes.push(self.note(string, beat_harmonic)?);
            }
        }
        let notes_span = span_start..self.r.pos;
        if v.is_gp5() {
            let f = self.r.i16()?;
            if f & 0x0800 != 0 {
                self.r.skip(1)?;
            }
        }
        self.beats.push(Beat {
            track,
            voice,
            measure,
            start,
            duration,
            flags_off,
            chord,
            beat_harmonic_off,
            notes_span,
            notes,
        });
        Ok(if status == 0 { 0.0 } else { duration })
    }

    fn chord(&mut self) -> Res<()> {
        if self.r.u8()? == 0 {
            self.r.int_text()?;
            if self.r.i32()? != 0 {
                self.r.skip(6 * 4)?;
            }
            return Ok(());
        }
        // Newer layout; only the sizes matter since diagrams are never kept.
        if self.v == Version::Gp3 {
            self.r.skip(4 + 5 * 4 + 1 + 23 + 3 * 4 + 4 + 6 * 4 + 7 * 4 + 7 + 1)
        } else {
            self.r.skip(4 + 3 + 2 * 4 + 1 + 23 + 3 + 4 + 7 * 4 + 16 + 7 + 1 + 7 + 1)
        }
    }

    fn mix_table(&mut self) -> Res<()> {
        let gp5 = self.v.is_gp5();
        self.r.skip(1)?; // instrument
        if gp5 {
            self.rse_instrument()?;
            if self.v == Version::Gp500 {
                self.r.skip(1)?;
            }
        }
        let mut changed = 0;
        for _ in 0..6 {
            if self.r.i8()? >= 0 {
                changed += 1;
            }
        }
        if gp5 {
            self.r.int_text()?;
        }
        let tempo = self.r.i32()? >= 0;
        self.r.skip(changed)?;
        if tempo {
            self.r.skip(if self.v == Version::Gp510 { 2 } else { 1 })?;
        }
        if self.v != Version::Gp3 {
            self.r.skip(1)?; // apply to all tracks
        }
        if gp5 {
            self.r.skip(1)?; // wah
        }
        if self.v == Version::Gp510 {
            self.r.int_text()?;
            self.r.int_text()?;
        }
        Ok(())
    }

    fn bend(&mut self) -> Res<Bend> {
        let type_off = self.r.pos;
        let kind = self.r.u8()?;
        let value_off = self.r.pos;
        self.r.skip(4)?;
        let mut points = Vec::new();
        for _ in 0..self.r.count("bend points", 1_000)? {
            self.r.skip(4)?;
            let off = self.r.pos;
            points.push((off, self.r.i32()?));
            self.r.skip(1)?;
        }
        Ok(Bend { type_off, kind, value_off, points })
    }

    fn note(&mut self, string: usize, beat_harmonic: Option<Harmonic>) -> Res<Note> {
        let v = self.v;
        let start = self.r.pos;
        let flags = self.r.u8()?;
        let mut n = Note {
            string,
            kind: NoteKind::Opaque,
            fret: 0,
            body: start..start,
            flags_off: start,
            type_off: None,
            fret_off: start,
            fingering_off: None,
            effects_off: None,
            grace_fret_off: None,
            trill_fret_off: None,
            slide_off: None,
            harmonic: beat_harmonic,
            bend: None,
            legato: false,
            gtp_has_note: false,
            gtp_has_effect: false,
            gtp_has_grace: false,
        };
        if flags & 0x20 != 0 {
            n.type_off = Some(self.r.pos);
            n.kind = match self.r.u8()? {
                2 => NoteKind::Tied,
                3 => NoteKind::Dead,
                _ => NoteKind::Normal,
            };
        }
        if !v.is_gp5() && flags & 0x01 != 0 {
            self.r.skip(2)?; // independent duration
        }
        if flags & 0x10 != 0 {
            self.r.skip(1)?; // dynamics
        }
        if flags & 0x20 != 0 {
            n.fret_off = self.r.pos;
            n.fret = self.r.i8()?;
            if n.kind == NoteKind::Normal && !(0..100).contains(&n.fret) {
                n.kind = NoteKind::Dead;
            }
        }
        if flags & 0x80 != 0 {
            n.fingering_off = Some(self.r.pos);
            self.r.skip(2)?;
        }
        if v.is_gp5() {
            if flags & 0x01 != 0 {
                self.r.skip(8)?; // duration percent
            }
            self.r.skip(1)?;
        }
        if flags & 0x08 != 0 {
            self.note_effects(&mut n)?;
        }
        n.adopt_lone_grace(self.r.data);
        n.body.end = self.r.pos;
        Ok(n)
    }

    fn note_effects(&mut self, n: &mut Note) -> Res<()> {
        let v = self.v;
        n.effects_off = Some(self.r.pos);
        let f1 = self.r.u8()?;
        let f2 = if v == Version::Gp3 { 0 } else { self.r.u8()? };
        n.legato = f1 & 0x02 != 0 || (v == Version::Gp3 && f1 & 0x04 != 0);
        if f1 & 0x01 != 0 {
            n.bend = Some(self.bend()?).filter(|b| !b.points.is_empty());
        }
        if f1 & 0x10 != 0 {
            let off = self.r.pos;
            let fret = self.r.u8()?;
            self.r.skip(3)?;
            let dead = v.is_gp5() && self.r.u8()? & 0x01 != 0;
            if !dead && fret < 100 {
                n.grace_fret_off = Some(off);
            }
        }
        if f2 & 0x04 != 0 {
            self.r.skip(1)?; // tremolo picking
        }
        if f2 & 0x08 != 0 {
            n.slide_off = Some(self.r.pos);
            let s = self.r.i8()?;
            n.legato |= if v.is_gp5() { s & 0x03 != 0 } else { s == 1 || s == 2 };
        }
        if f2 & 0x10 != 0 {
            let off = self.r.pos;
            n.harmonic = Some(match self.r.u8()? {
                1 => Harmonic::Natural { type_off: Some(off) },
                2 if v.is_gp5() => {
                    self.r.skip(3)?;
                    Harmonic::Artificial { pitch_off: off + 1 }
                }
                3 if v.is_gp5() => {
                    self.r.skip(1)?;
                    Harmonic::Tapped { fret_off: off + 1 }
                }
                // Artificial harmonic a fifth up, an octave higher.
                17 => Harmonic::Fixed(19),
                15 => Harmonic::Fixed(24),
                _ => Harmonic::Fixed(12),
            });
        }
        if f2 & 0x20 != 0 {
            n.trill_fret_off = Some(self.r.pos);
            self.r.skip(2)?;
        }
        Ok(())
    }

    // ---- Guitar Pro 1 and 2 ----

    fn gtp_song(mut self) -> Res<Song> {
        // Before v1.03 there was a single track and no key signature.
        let (early, has_string_count) = match self.v {
            Version::Gp1(minor) => (minor < 3, minor > 1),
            _ => (false, true),
        };
        let track_count = if early { 1 } else { 8 };
        let title = self.r.byte_text()?;
        let artist = self.r.byte_text()?;
        self.r.byte_text()?;
        self.r.skip(8)?; // tempo, triplet feel
        if !early {
            let off = self.r.pos;
            let accidentals = self.r.i32()?;
            self.key_sigs.push(KeySig { off, accidentals, minor: false, mode_off: None, wide: true });
        }
        let mut tunings = Vec::new();
        for _ in 0..track_count {
            let strings = if has_string_count { self.r.count("strings", 6)? } else { 6 };
            let tuning = (0..strings).map(|_| self.r.i32()).collect::<Res<Vec<_>>>()?;
            tunings.push(tuning);
        }
        let measures = self.r.count("measures", 100_000)?;
        for (i, tuning) in tunings.into_iter().enumerate() {
            let program = self.r.i32()?;
            let mut t = Track {
                name: format!("Track {}", i + 1),
                tuning,
                frets: 24,
                capo: 0,
                percussion: i == 7 || is_unpitched_program(program),
            };
            if !early {
                t.frets = self.r.i32()?;
                t.name = self.r.byte_text()?;
                self.r.skip(1 + 4 * 4)?;
                t.capo = self.r.i32()?;
            }
            self.tracks.push(t);
        }
        if !early {
            self.r.skip(10)?;
        }
        for m in 0..measures {
            self.r.skip(2 + 6)?; // time signature
            let mut counts = Vec::new();
            for _ in 0..track_count {
                self.r.skip(2)?;
                let n = self.r.u8()?;
                counts.push(if n > 127 { 0 } else { n });
                self.r.skip(9)?;
            }
            self.r.skip(2)?;
            let flags = self.r.u8()?;
            if flags & 0x02 != 0 {
                self.r.skip(1)?;
            }
            if flags & 0x04 != 0 {
                self.r.skip(1)?;
            }
            for (t, &n) in counts.iter().enumerate() {
                let mut start = 0.0;
                for _ in 0..n {
                    start += self.gtp_beat(t, m, start)?;
                }
            }
        }
        Ok(self.finish(title, artist))
    }

    fn gtp_beat(&mut self, track: usize, measure: usize, start: f64) -> Res<f64> {
        let gp2 = self.v == Version::Gp2;
        self.r.skip(4)?;
        let mut duration = 2f64.powi(-self.r.i8()?.clamp(-4, 8));
        let flags_off = self.r.pos;
        let flags = self.r.u8()?;
        if gp2 {
            let flags2 = self.r.u8()?;
            if flags2 & 0x02 != 0 {
                let mix = self.r.u8()?;
                for (bit, size) in [(0x20, 5), (0x10, 2), (0x08, 2), (0x04, 2), (0x02, 2), (0x01, 1)] {
                    if mix & bit != 0 {
                        self.r.skip(size)?;
                    }
                }
            }
            if flags2 & 0x01 != 0 {
                self.r.skip(2)?; // stroke
            }
        }
        if flags & 0x10 != 0 {
            duration *= 1.5;
        }
        if flags & 0x20 != 0 {
            duration *= 2.0 / 3.0;
            self.r.skip(1)?;
        }
        let mut harmonic = None;
        let mut beat_harmonic_off = None;
        if flags & 0x04 != 0 {
            let off = self.r.pos;
            match self.r.u8()? {
                3 => self.r.skip(8)?, // bend
                8 => {
                    harmonic = Some(Harmonic::Natural { type_off: None });
                    beat_harmonic_off = Some(off);
                }
                9 => harmonic = Some(Harmonic::Fixed(12)),
                _ => {}
            }
        }
        let chord_start = self.r.pos;
        let mut chord = None;
        if flags & 0x02 != 0 {
            if gp2 || self.v == Version::Gp1(4) {
                self.r.text(0)?;
                self.r.skip(1)?;
                if self.r.i32()? < 12 {
                    self.r.skip(32)?;
                }
                if self.r.i32()? != 0 {
                    self.r.skip(6 * 4)?;
                }
            } else {
                self.r.byte_text()?;
            }
            chord = Some(chord_start..self.r.pos);
        }
        if flags & 0x01 != 0 {
            self.r.text(0)?;
        }

        let span_start = self.r.pos;
        let mut notes = Vec::new();
        // 0x40 repeats the previous beat's notes as ties, 0x08 is a rest.
        // Neither stores any notes.
        if flags & 0x48 == 0 {
            let strings = self.r.u8()?;
            let effects = self.r.u8()?;
            let graces = if gp2 { self.r.u8()? } else { 0 };
            let count = self.tracks[track].tuning.len();
            for bit in (0..6usize).rev() {
                let has = |mask: u8| mask & (1 << bit) != 0;
                if !has(strings) && !has(graces) {
                    continue;
                }
                let Some(string) = count.checked_sub(bit + 1) else {
                    return Err(ParseError("A note is on a string that doesn't exist.".into()));
                };
                let off = self.r.pos;
                let mut n = Note {
                    string,
                    kind: NoteKind::Opaque,
                    fret: 0,
                    body: off..off,
                    flags_off: off,
                    type_off: None,
                    fret_off: off,
                    fingering_off: None,
                    effects_off: None,
                    grace_fret_off: None,
                    trill_fret_off: None,
                    slide_off: None,
                    harmonic,
                    bend: None,
                    legato: false,
                    gtp_has_note: has(strings),
                    gtp_has_effect: has(strings) && has(effects),
                    gtp_has_grace: has(graces),
                };
                if has(strings) {
                    n.fret = self.r.u8()? as i32;
                    n.kind = if n.fret < 100 { NoteKind::Normal } else { NoteKind::Dead };
                    if gp2 {
                        self.r.skip(1)?; // dynamics
                    }
                    if has(effects) {
                        match self.r.u8()? {
                            1..=4 => n.legato = true,
                            5 | 6 => self.r.skip(8)?, // bend
                            _ => {}
                        }
                    }
                }
                if has(graces) {
                    if self.r.data.get(self.r.pos).is_some_and(|&f| f < 100) {
                        n.grace_fret_off = Some(self.r.pos);
                    }
                    self.r.skip(3)?;
                }
                n.adopt_lone_grace(self.r.data);
                n.body.end = self.r.pos;
                notes.push(n);
            }
        }
        let notes_span = span_start..self.r.pos;
        self.beats.push(Beat {
            track,
            voice: 0,
            measure,
            start,
            duration,
            flags_off,
            chord,
            beat_harmonic_off,
            notes_span,
            notes,
        });
        Ok(duration)
    }
}
