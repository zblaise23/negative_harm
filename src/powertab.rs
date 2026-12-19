//! Reads Power Tab files (`.ptb`), versions 1.5 and 1.7.
//!
//! They are MFC archives: lists of objects, each preceded by a tag that either
//! introduces a class by name or refers to one seen before by its number.
//! Classes and objects are numbered together in the order they appear, so
//! removing an object changes the tags that come after it.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::parser::{is_unpitched_program, ParseError, Reader, Res};
use crate::song::{
    Beat, Bend, Harmonic, KeySig, Note, NoteKind, Song, StoredFret, Track, Version,
};

/// Flags of a note.
pub(crate) mod flag {
    pub(crate) const TIED: u16 = 0x01;
    pub(crate) const MUTED: u16 = 0x02;
    /// A tie that started in the system before.
    pub(crate) const TIE_WRAP: u16 = 0x04;
    pub(crate) const HAMMER: u16 = 0x08;
    pub(crate) const PULL: u16 = 0x10;
    /// Turns a hammer-on or pull-off into one from or to nowhere.
    pub(crate) const NOWHERE: u16 = 0x20;
    pub(crate) const NATURAL_HARMONIC: u16 = 0x40;
}

/// Further properties of a note: the top byte of a 32-bit value.
pub(crate) mod symbol {
    pub(crate) const SLIDE: u8 = b'd';
    pub(crate) const BEND: u8 = b'e';
    pub(crate) const TAPPED: u8 = b'f';
    pub(crate) const TRILL: u8 = b'g';
    pub(crate) const ARTIFICIAL: u8 = b'h';
}

/// Bend units (50 per semitone) in one of Power Tab's quarter tones.
pub(crate) const QUARTER_TONE: i32 = 25;

/// For staves without a matching guitar.
const STANDARD_TUNING: [i32; 8] = [64, 59, 55, 50, 45, 40, 35, 30];

pub(crate) fn is_power_tab(data: &[u8]) -> bool {
    data.starts_with(b"ptab")
}

struct Tag {
    range: Range<usize>,
    class: usize,
    introduces: bool,
    is_chord: bool,
}

/// Where the file keeps chord names and diagrams, and what depends on them.
#[derive(Default)]
pub(crate) struct Layout {
    tags: Vec<Tag>,
    chords: Vec<Range<usize>>,
}

impl Layout {
    pub(crate) fn read(data: &[u8]) -> Res<Self> {
        Ok(read(data)?.1)
    }

    /// The edits that remove all chord names and diagrams.
    pub(crate) fn remove_chords(&self) -> Vec<(Range<usize>, Vec<u8>)> {
        if !self.tags.iter().any(|t| t.is_chord) {
            return Vec::new();
        }
        let mut edits: Vec<_> = self.chords.iter().map(|c| (c.clone(), vec![0, 0])).collect();
        let mut numbers = BTreeMap::new();
        let mut next = 1u32;
        for tag in self.tags.iter().filter(|t| !t.is_chord) {
            if tag.introduces {
                numbers.insert(tag.class, next);
                next += 1;
            } else {
                let number = numbers[&tag.class];
                let bytes = if number < 0x7FFF {
                    (0x8000 | number as u16).to_le_bytes().to_vec()
                } else {
                    let mut long = 0x7FFFu16.to_le_bytes().to_vec();
                    long.extend((0x8000_0000 | number).to_le_bytes());
                    long
                };
                edits.push((tag.range.clone(), bytes));
            }
            next += 1;
        }
        edits
    }
}

pub(crate) fn parse(data: &[u8]) -> Res<Song> {
    Ok(read(data)?.0)
}

fn read(data: &[u8]) -> Res<(Song, Layout)> {
    let mut a = Archive {
        r: Reader { data, pos: 4 },
        classes: BTreeMap::new(),
        next: 1,
        layout: Layout::default(),
    };
    let version = a.r.u16()?;
    let (title, artist) = match version {
        3 => a.header_1_5()?,
        4 => a.header_1_7()?,
        1 | 2 => {
            return Err(ParseError(
                "This file is from Power Tab 1.0. Open and save it in Power Tab 1.7 first.".into(),
            ))
        }
        _ => return Err(ParseError(format!("Unknown Power Tab file version ({version})."))),
    };
    let mut song = Song {
        version: Version::PowerTab,
        title,
        artist,
        tracks: Vec::new(),
        key_sigs: Vec::new(),
        beats: Vec::new(),
        trailing: 0,
    };
    a.score(&mut song)?; // guitars
    a.score(&mut song)?; // basses
    for _ in 0..3 {
        a.font()?;
    }
    a.r.skip(4 + 2 * 4)?; // line spacing, fade in and out
    song.trailing = data.len() - a.r.pos;
    Ok((song, a.layout))
}

struct Guitar {
    name: String,
    program: i32,
    capo: i32,
    tuning: Vec<i32>,
}

/// From this point on, a staff is played by other guitars.
struct GuitarIn {
    system: usize,
    staff: usize,
    position: u8,
    /// One bit for each guitar.
    guitars: u8,
}

struct Barline {
    position: u8,
    key: KeySig,
}

struct Position {
    position: u8,
    duration: f64,
    /// Bars that this takes up beyond the one it is in.
    extra_bars: usize,
    span: Range<usize>,
    notes: Vec<Note>,
}

struct Staff {
    strings: usize,
    voices: [Vec<Position>; 2],
}

struct System {
    start: Barline,
    staves: Vec<Staff>,
    bars: Vec<Barline>,
}

struct Archive<'a> {
    r: Reader<'a>,
    /// What we call the objects of each class, by its number.
    classes: BTreeMap<usize, &'static str>,
    next: usize,
    layout: Layout,
}

impl Archive<'_> {
    /// A list of objects of one class.
    fn list<T>(
        &mut self,
        kind: &'static str,
        mut read: impl FnMut(&mut Self) -> Res<T>,
    ) -> Res<Vec<T>> {
        let mut count = self.r.u16()? as usize;
        if count == 0xFFFF {
            count = self.r.count("objects", i32::MAX)?;
        }
        let mut out = Vec::new();
        for _ in 0..count {
            self.tag(kind)?;
            out.push(read(self)?);
        }
        Ok(out)
    }

    fn tag(&mut self, kind: &'static str) -> Res<()> {
        let start = self.r.pos;
        let short = self.r.u16()?;
        let introduces = short == 0xFFFF;
        let class = if introduces {
            self.r.skip(2)?; // schema
            let length = self.r.u16()? as usize;
            self.r.skip(length)?;
            self.classes.insert(self.next, kind);
            self.next += 1;
            self.next - 1
        } else {
            let (number, is_class) = if short == 0x7FFF {
                let long = self.r.i32()? as u32;
                (long & 0x7FFF_FFFF, long >> 31 == 1)
            } else {
                (short as u32 & 0x7FFF, short >> 15 == 1)
            };
            if !is_class || self.classes.get(&(number as usize)) != Some(&kind) {
                return Err(ParseError(format!(
                    "Expected a {kind} at byte {start}. The file may be damaged."
                )));
            }
            number as usize
        };
        self.next += 1; // the object itself
        let is_chord = kind.starts_with("chord");
        self.layout.tags.push(Tag { range: start..self.r.pos, class, introduces, is_chord });
        Ok(())
    }

    fn text(&mut self) -> Res<String> {
        let mut length = self.r.u8()? as usize;
        if length == 0xFF {
            length = self.r.u16()? as usize;
            if length == 0xFFFF {
                length = self.r.count("characters", i32::MAX)?;
            }
        }
        Ok(self.r.bytes(length)?.iter().map(|&b| b as char).collect())
    }

    fn texts(&mut self, count: usize) -> Res<()> {
        (0..count).try_for_each(|_| self.text().map(drop))
    }

    fn header_1_5(&mut self) -> Res<(String, String)> {
        let names = (self.text()?, self.text()?);
        self.r.skip(1)?; // medium
        self.text()?; // release
        self.r.skip(1)?; // live
        self.texts(3)?; // composer, lyricist, arranger
        self.r.skip(2 + 1)?; // year, kind of author
        self.texts(2)?; // copyright, lyrics
        Ok(names)
    }

    fn header_1_7(&mut self) -> Res<(String, String)> {
        if self.r.u8()? != 0 {
            // A lesson.
            let title = self.text()?;
            self.text()?; // subtitle
            self.r.skip(2 + 1)?; // style, level
            let author = self.text()?;
            self.texts(2)?; // notes, copyright
            return Ok((title, author));
        }
        self.r.skip(1)?; // content
        let names = (self.text()?, self.text()?);
        match self.r.u8()? {
            0 => {
                self.r.skip(1)?; // medium
                self.text()?;
                self.r.skip(2 + 1)?; // year, live
            }
            1 => {
                self.text()?;
                self.r.skip(1)?; // live
            }
            2 => {
                self.text()?;
                self.r.skip(2 + 2 + 2)?; // date
            }
            _ => {}
        }
        if self.r.u8()? == 0 {
            self.texts(2)?; // composer, lyricist
        }
        // Arranger, transcribers, copyright, lyrics, notes.
        self.texts(7)?;
        Ok(names)
    }

    fn font(&mut self) -> Res<()> {
        self.text()?;
        self.r.skip(4 + 4 + 3 + 4) // size, weight, styles, color
    }

    fn chord_name(&mut self) -> Res<()> {
        self.r.skip(2 + 1 + 2 + 1)
    }

    fn barline(&mut self) -> Res<Barline> {
        let position = self.r.u8()?;
        self.r.skip(1)?; // kind, number of repeats
        let off = self.r.pos;
        let key = self.r.u8()?;
        let accidentals = match (key & 0x0F) as i32 {
            // A cancellation shows the accidentals that no longer apply.
            _ if key & 0x20 != 0 => 0,
            sharps @ 0..=7 => sharps,
            flats => 7 - flats,
        };
        let minor = key & 0x40 != 0;
        self.r.skip(4 + 1)?; // time signature
        self.r.skip(1)?; // rehearsal sign
        self.text()?;
        let key = KeySig { off, accidentals, minor, mode_off: Some(off), wide: false };
        Ok(Barline { position, key })
    }

    fn guitar(&mut self) -> Res<Guitar> {
        self.r.skip(1)?; // number
        let name = self.text()?;
        let program = self.r.u8()? as i32;
        self.r.skip(6)?; // volume, pan, effects
        let capo = self.r.u8()? as i32;
        self.text()?; // name of the tuning
        self.r.skip(1)?;
        let strings = self.r.u8()? as usize;
        let tuning = self.r.bytes(strings)?.iter().map(|&p| p as i32).collect();
        Ok(Guitar { name, program, capo, tuning })
    }

    fn score(&mut self, song: &mut Song) -> Res<()> {
        let guitars = self.list("guitar", Self::guitar)?;
        let start = self.r.pos;
        self.list("chord diagram", |a| {
            a.chord_name()?;
            a.r.skip(1)?; // top fret
            let strings = a.r.u8()? as usize;
            a.r.skip(strings)
        })?;
        self.layout.chords.push(start..self.r.pos);
        self.list("floating text", |a| {
            a.text()?;
            a.r.skip(4 * 4 + 1)?; // rectangle, flags
            a.font()
        })?;
        let mut guitar_ins = self.list("guitar in", |a| {
            let system = a.r.u16()? as usize;
            let (staff, position) = (a.r.u8()? as usize, a.r.u8()?);
            a.r.skip(1)?; // guitars that play the rhythm slashes
            Ok(GuitarIn { system, staff, position, guitars: a.r.u8()? })
        })?;
        guitar_ins.retain(|g| g.guitars != 0);
        guitar_ins.sort_by_key(|g| (g.system, g.position));
        self.list("tempo marker", |a| {
            a.r.skip(2 + 1 + 4)?;
            a.text()
        })?;
        self.list("dynamic", |a| a.r.skip(2 + 1 + 1 + 2))?;
        self.list("alternate ending", |a| a.r.skip(2 + 1 + 4))?;
        let systems = self.list("system", Self::system)?;

        let mut builder = Builder { song, guitars: &guitars, tracks: BTreeMap::new() };
        let mut measure = 0;
        for (index, system) in systems.iter().enumerate() {
            measure = builder.system(index, system, &guitar_ins, measure);
        }
        Ok(())
    }

    fn system(&mut self) -> Res<System> {
        self.r.skip(4 * 4 + 1 + 4)?; // rectangle, end bar, spacing
        let start = self.barline()?;
        self.list("direction", |a| {
            a.r.skip(1)?;
            let symbols = a.r.u8()? as usize;
            a.r.skip(2 * symbols)
        })?;
        let chords = self.r.pos;
        self.list("chord text", |a| {
            a.r.skip(1)?;
            a.chord_name()
        })?;
        self.layout.chords.push(chords..self.r.pos);
        self.list("rhythm slash", |a| a.r.skip(1 + 1 + 4))?;
        let staves = self.list("staff", |a| {
            let strings = (a.r.u8()? & 0x0F) as usize;
            a.r.skip(4)?; // spacing
            let voices =
                [a.list("position", Self::position)?, a.list("position", Self::position)?];
            Ok(Staff { strings, voices })
        })?;
        let mut bars = self.list("barline", Self::barline)?;
        bars.sort_by_key(|b| b.position);
        Ok(System { start, staves, bars })
    }

    fn position(&mut self) -> Res<Position> {
        let position = self.r.u8()?;
        let beaming = self.r.u16()?;
        let data = self.r.i32()? as u32;
        let mut duration = 4.0 / (data >> 24).max(1) as f64;
        if data & 0x01 != 0 {
            duration *= 1.5;
        } else if data & 0x02 != 0 {
            duration *= 1.75;
        }
        let (played, over) = (((beaming >> 3) & 0x0F) + 1, (beaming & 0x07) + 1);
        duration *= over as f64 / played as f64;
        if data & 0x10000 != 0 {
            duration = 0.0; // a grace note
        }
        let mut extra_bars = 0;
        for _ in 0..self.r.u8()? {
            let symbol = self.r.i32()? as u32;
            if symbol >> 24 == b'j' as u32 {
                extra_bars = (symbol & 0xFF).saturating_sub(1) as usize;
            }
        }
        let start = self.r.pos;
        let mut notes = self.list("note", Self::note)?;
        if data & 0x04 != 0 {
            notes.clear(); // a rest
        }
        Ok(Position { position, duration, extra_bars, span: start..self.r.pos, notes })
    }

    fn note(&mut self) -> Res<Note> {
        let start = self.r.pos;
        let place = self.r.u8()?;
        let flags = self.r.u16()?;
        let mut n = Note::new((place >> 5) as usize, start);
        n.fret = (place & 0x1F) as i32;
        n.kind = if flags & flag::MUTED != 0 {
            NoteKind::Dead
        } else if flags & flag::TIED != 0 {
            NoteKind::Tied
        } else {
            NoteKind::Normal
        };
        n.legato = flags & (flag::HAMMER | flag::PULL) != 0 && flags & flag::NOWHERE == 0;
        for _ in 0..self.r.u8()? {
            let off = self.r.pos;
            let [low, middle, high, kind] = self.r.i32()?.to_le_bytes();
            match kind {
                symbol::SLIDE => n.legato |= matches!(middle, 1 | 2),
                symbol::BEND => {
                    let points = bend_points(high >> 4, low);
                    n.bend = Some(Bend {
                        type_off: off,
                        kind: high >> 4,
                        value_off: off,
                        points: points.iter().map(|&v| (off, v as i32 * QUARTER_TONE)).collect(),
                    });
                }
                symbol::TAPPED => {
                    n.harmonic = Some(Harmonic::Tapped { fret_off: off, fret: low as i32 });
                }
                symbol::TRILL => n.trill = Some(StoredFret { off, fret: high as i32 }),
                symbol::ARTIFICIAL => {
                    n.harmonic = Some(Harmonic::Artificial { pitch_off: off, pitch: low as i32 });
                }
                _ => {}
            }
        }
        if flags & flag::NATURAL_HARMONIC != 0 {
            n.harmonic = Some(Harmonic::Natural { type_off: None });
        }
        n.body.end = self.r.pos;
        Ok(n)
    }
}

/// The quarter tones that a bend passes through. Gradual releases start from
/// wherever the string was held, which `resolve_releases` fills in.
fn bend_points(kind: u8, pitches: u8) -> Vec<u8> {
    let (bent, release) = (pitches >> 4, pitches & 0x0F);
    match kind {
        0 | 2 => vec![0, bent],
        1 => vec![0, bent, release],
        3 | 5 => vec![bent, bent],
        4 => vec![bent, release],
        _ => vec![release, release],
    }
}

/// Lets gradual releases start where the string was held before.
fn resolve_releases(notes: &mut [Note], held: &mut [i32; 8]) {
    for n in notes {
        let held = &mut held[n.string];
        match &mut n.bend {
            Some(bend) => {
                if bend.kind == 6 {
                    bend.points[0].1 = *held;
                }
                *held = bend.points.last().map_or(0, |p| p.1);
            }
            None if n.kind == NoteKind::Tied => {}
            None => *held = 0,
        }
    }
}

/// Puts the staves of a score together into continuous tracks.
struct Builder<'a> {
    song: &'a mut Song,
    guitars: &'a [Guitar],
    /// Track for each staff, its number of strings, and the guitar playing it.
    tracks: BTreeMap<(usize, usize, Option<usize>), usize>,
}

impl Builder<'_> {
    /// Adds a system whose first bar has the number `first`, and returns the
    /// number of the bar after it.
    fn system(
        &mut self,
        index: usize,
        system: &System,
        guitar_ins: &[GuitarIn],
        first: usize,
    ) -> usize {
        self.song.key_sigs.push(system.start.key);
        self.song.key_sigs.extend(system.bars.iter().map(|b| b.key));
        let bar_at = |position: u8| {
            system.bars.iter().filter(|b| b.position > 0 && b.position <= position).count()
        };
        // Bars that pass during long rests, by the bar they are in.
        let mut extra = vec![0; bar_at(u8::MAX) + 1];
        for p in system.staves.iter().flat_map(|s| s.voices.iter().flatten()) {
            let bar = &mut extra[bar_at(p.position)];
            *bar = p.extra_bars.max(*bar);
        }
        let number = |bar: usize| first + bar + extra[..bar].iter().sum::<usize>();

        for (s, staff) in system.staves.iter().enumerate() {
            for (voice, positions) in staff.voices.iter().enumerate() {
                let (mut bar, mut start) = (0, 0.0);
                // How far each string is bent.
                let mut held = [0; 8];
                for p in positions {
                    // Positions only go backwards in damaged files.
                    if bar_at(p.position) > bar {
                        (bar, start) = (bar_at(p.position), 0.0);
                    }
                    let guitar = guitar_ins
                        .iter()
                        .rfind(|g| g.staff == s && (g.system, g.position) <= (index, p.position))
                        .map(|g| g.guitars.trailing_zeros() as usize);
                    let track = self.track(s, staff, guitar);
                    let mut notes = p.notes.clone();
                    resolve_releases(&mut notes, &mut held);
                    self.song.beats.push(Beat {
                        track,
                        voice,
                        measure: number(bar),
                        start,
                        duration: p.duration,
                        flags_off: p.span.start,
                        chord: None,
                        beat_harmonic_off: None,
                        notes_span: p.span.clone(),
                        notes,
                    });
                    start += p.duration;
                }
            }
        }
        number(extra.len() - 1) + 1 + extra.last().unwrap()
    }

    fn track(&mut self, s: usize, staff: &Staff, guitar: Option<usize>) -> usize {
        // Staves may disagree with their guitar about the number of strings.
        let highest = staff.voices.iter().flatten().flat_map(|p| &p.notes).map(|n| n.string + 1);
        let needed = highest.max().unwrap_or(0).max(staff.strings).clamp(1, 8);
        let guitar = guitar
            .filter(|&g| self.guitars.get(g).is_some_and(|g| g.tuning.len() >= needed))
            .or_else(|| self.guitars.iter().position(|g| g.tuning.len() == needed));
        *self.tracks.entry((s, needed, guitar)).or_insert_with(|| {
            self.song.tracks.push(match guitar.map(|g| &self.guitars[g]) {
                Some(g) => Track {
                    name: g.name.clone(),
                    tuning: g.tuning[..needed].to_vec(),
                    frets: 24,
                    capo: g.capo,
                    percussion: is_unpitched_program(g.program),
                },
                None => Track {
                    name: format!("Staff {}", s + 1),
                    tuning: STANDARD_TUNING[..needed].to_vec(),
                    frets: 24,
                    capo: 0,
                    percussion: false,
                },
            });
            self.song.tracks.len() - 1
        })
    }
}
