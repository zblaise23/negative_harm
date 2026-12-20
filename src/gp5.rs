//! Writes a song as a new Guitar Pro 5 file, for songs read from formats that
//! can't be patched into Guitar Pro. Only what `Song` knows is kept: tracks,
//! tuning, rhythm, notes, ties, dead notes, hammer-ons, bends, harmonics,
//! trills and the first key signature. Tempo is always 120, and measure
//! lengths are taken from the notes in them.

use std::collections::BTreeMap;

use crate::song::{Beat, Harmonic, Note, NoteKind, Song, Track};

/// Ticks per quarter note: divisible by every tuplet Guitar Pro has, down to
/// dotted 64ths.
const TPQ: i64 = 128 * 9 * 5 * 7 * 11 * 13;
/// Guitar Pro 5 has room for this many strings.
const MAX_STRINGS: usize = 7;

fn ticks(quarters: f64) -> i64 {
    (quarters * TPQ as f64).round() as i64
}

/// A length Guitar Pro can write in one beat.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Dur {
    /// -2 = whole note ... 4 = 64th.
    value: i8,
    dotted: bool,
    /// 1 = no tuplet.
    tuplet: i32,
    len: i64,
}

fn all_durations() -> Vec<Dur> {
    let mut out = Vec::new();
    for value in -2i8..=4 {
        let base = (TPQ * 4) >> (value + 2);
        for dotted in [false, true] {
            let len = if dotted { base * 3 / 2 } else { base };
            for tuplet in [1, 3, 5, 7, 9, 11, 13] {
                let (num, den) = match tuplet {
                    1 => (1, 1),
                    3 => (2, 3),
                    5 | 7 => (4, tuplet as i64),
                    _ => (8, tuplet as i64),
                };
                out.push(Dur { value, dotted, tuplet, len: len * num / den });
            }
        }
    }
    out
}

/// Beat lengths adding up to `len`, tied together by the caller. A remainder
/// shorter than any note is dropped.
fn split(len: i64, durations: &[Dur]) -> Vec<Dur> {
    // Plain lengths over tuplets, then undotted over dotted.
    let simplest = |d: &&Dur| (d.tuplet != 1, d.dotted);
    let mut out = Vec::new();
    let mut rest = len;
    loop {
        if let Some(d) = durations.iter().filter(|d| d.len == rest).min_by_key(simplest) {
            out.push(*d);
            return out;
        }
        let fits = durations.iter().filter(|d| d.len <= rest);
        let Some(d) = fits.max_by_key(|d| (d.tuplet == 1, d.len)) else { return out };
        out.push(*d);
        rest -= d.len;
    }
}

/// The time signature closest to a measure of `len` ticks.
fn time_signature(len: i64) -> (u8, u8) {
    for den in [4, 8, 16, 32] {
        let n = len * den;
        if n % (4 * TPQ) == 0 && (1..=255).contains(&(n / (4 * TPQ))) {
            return ((n / (4 * TPQ)) as u8, den as u8);
        }
    }
    (((len * 16 + 2 * TPQ) / (4 * TPQ)).clamp(1, 255) as u8, 16)
}

#[derive(Default)]
struct Out(Vec<u8>);

impl Out {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn i8(&mut self, v: i32) {
        self.0.push(v.clamp(-128, 127) as i8 as u8);
    }
    fn i16(&mut self, v: i16) {
        self.0.extend(v.to_le_bytes());
    }
    fn i32(&mut self, v: i32) {
        self.0.extend(v.to_le_bytes());
    }
    fn zeros(&mut self, n: usize) {
        self.0.resize(self.0.len() + n, 0);
    }
    /// Length byte and text in a field of `size` bytes.
    fn text(&mut self, text: &str, size: usize) {
        let bytes = latin1(text);
        let len = bytes.len().min(size);
        self.u8(len as u8);
        self.0.extend(&bytes[..len]);
        self.zeros(size - len);
    }
    /// Text preceded by its size plus one, and its length.
    fn int_text(&mut self, text: &str) {
        let bytes = latin1(text);
        let len = bytes.len().min(255);
        self.i32(len as i32 + 1);
        self.u8(len as u8);
        self.0.extend(&bytes[..len]);
    }
}

/// The readers keep text one byte per character.
fn latin1(text: &str) -> Vec<u8> {
    text.chars().map(|c| u8::try_from(c).unwrap_or(b'?')).collect()
}

/// A new Guitar Pro 5 file with the contents of `song`.
pub fn to_gp5(song: &Song) -> Vec<u8> {
    let mut o = Out::default();
    o.text("FICHIER GUITAR PRO v5.00", 30);
    for text in [&song.title, "", &song.artist, "", "", "", "", "", ""] {
        o.int_text(text);
    }
    o.i32(0); // notice lines
    o.i32(0); // lyrics track
    for _ in 0..5 {
        o.i32(0);
        o.i32(0);
    }
    // Page setup: A4 size, margins, score size, and what the header shows.
    for v in [210, 297, 10, 10, 15, 10, 100] {
        o.i32(v);
    }
    o.i16(0x01FF);
    for text in [
        "%TITLE%",
        "%SUBTITLE%",
        "%ARTIST%",
        "%ALBUM%",
        "Words by %WORDS%",
        "Music by %MUSIC%",
        "Words & Music by %WORDSMUSIC%",
        "Copyright %COPYRIGHT%",
        "All Rights Reserved - International Copyright Secured",
        "Page %N%/%P%",
    ] {
        o.int_text(text);
    }
    o.int_text("Moderate");
    o.i32(120);
    let key = song.key_sigs.first();
    o.i8(key.map_or(0, |k| k.accidentals));
    o.zeros(4);

    // Tracks take channels 1, 3, 5... on ports 1-4; percussion takes 10.
    let channel = |t: usize, track: &Track| {
        if track.percussion { (1 + t / 8 % 4, 10) } else { (1 + t / 8 % 4, t % 8 * 2 + 1) }
    };
    for i in 0..64 {
        o.i32(if i % 16 == 9 { 0 } else { 25 }); // steel string guitar
        for v in [13, 8, 0, 0, 0, 0, 0, 0] {
            o.u8(v); // volume, balance, chorus, reverb, phaser, tremolo
        }
    }
    for _ in 0..19 {
        o.i16(-1); // directions
    }
    o.i32(0); // master reverb

    // Beats by measure, track and voice.
    let mut cells: BTreeMap<(usize, usize, usize), Vec<&Beat>> = BTreeMap::new();
    for b in &song.beats {
        if b.track < song.tracks.len() && b.voice < 2 {
            cells.entry((b.measure, b.track, b.voice)).or_default().push(b);
        }
    }
    let measures = song.beats.iter().map(|b| b.measure + 1).max().unwrap_or(1);
    let mut lengths = vec![0; measures];
    for b in &song.beats {
        let end = ticks(b.start + b.duration);
        lengths[b.measure] = lengths[b.measure].max(end);
    }
    // Empty measures, such as long rests, keep the length before them.
    let mut previous = 4 * TPQ;
    for len in &mut lengths {
        if *len == 0 {
            *len = previous;
        }
        previous = *len;
    }

    o.i32(measures as i32);
    o.i32(song.tracks.len() as i32);
    let mut last_sig = None;
    for (m, &len) in lengths.iter().enumerate() {
        if m > 0 {
            o.u8(0);
        }
        let sig = time_signature(len);
        let key = key.filter(|_| m == 0);
        let mut flags = if last_sig == Some(sig) { 0 } else { 0x03 };
        if key.is_some() {
            flags |= 0x40;
        }
        o.u8(flags);
        if flags & 0x03 != 0 {
            o.u8(sig.0);
            o.u8(sig.1);
        }
        if let Some(k) = key {
            o.i8(k.accidentals);
            o.u8(k.minor as u8);
        }
        if flags & 0x03 != 0 {
            o.0.extend([2, 2, 2, 2]); // beaming
        }
        o.u8(0); // filler, as there's no alternate ending; comes after beaming
        o.u8(0); // triplet feel
        last_sig = Some(sig);
    }

    for (t, track) in song.tracks.iter().enumerate() {
        o.u8(0);
        o.u8(0x08 | track.percussion as u8); // visible, drums
        o.text(&track.name, 40);
        let strings = track.tuning.len().min(MAX_STRINGS);
        o.i32(strings as i32);
        for s in 0..MAX_STRINGS {
            o.i32(if s < strings { track.tuning[s] } else { 0 });
        }
        let (port, ch) = channel(t, track);
        for v in [port, ch, ch] {
            o.i32(v as i32);
        }
        o.i32(track.frets.clamp(1, 99));
        o.i32(track.capo.clamp(0, 99));
        o.0.extend([255, 0, 0, 0]); // color
        o.i16(0x0003); // show tablature and notation
        o.u8(0); // auto accentuation
        o.u8(0); // bank
        o.u8(0); // humanize
        for v in [0, 0, 100] {
            o.i32(v);
        }
        o.zeros(12);
        // No RSE instrument.
        for _ in 0..3 {
            o.i32(-1);
        }
        o.i16(-1);
        o.u8(0);
    }
    o.zeros(2);

    let durations = all_durations();
    for (m, &len) in lengths.iter().enumerate() {
        for (t, track) in song.tracks.iter().enumerate() {
            for voice in 0..2 {
                let beats = cells.get(&(m, t, voice)).map_or(&[][..], |b| &b[..]);
                let w = VoiceWriter { track, durations: &durations, out: Out::default(), count: 0 };
                w.write(beats, len, voice == 0, &mut o);
            }
            o.u8(0); // line break
        }
    }
    o.0
}

struct VoiceWriter<'a> {
    track: &'a Track,
    durations: &'a [Dur],
    out: Out,
    count: i32,
}

impl VoiceWriter<'_> {
    fn write(mut self, beats: &[&Beat], len: i64, fill: bool, o: &mut Out) {
        let mut cursor = 0;
        for b in beats {
            let start = ticks(b.start).max(cursor);
            let end = ticks(b.start + b.duration).min(len);
            if end <= start {
                continue; // grace notes, or overlapping beats in damaged files
            }
            cursor += self.rest(start - cursor);
            let pieces = split(end - start, self.durations);
            for (i, d) in pieces.iter().enumerate() {
                self.beat(*d, &b.notes, i > 0, i + 1 == pieces.len());
                cursor += d.len;
            }
        }
        if self.count > 0 || fill {
            self.rest(len - cursor);
        } else {
            // Guitar Pro leaves an unused voice with one empty beat.
            self.out.0.extend([0x40, 0, 0, 0]);
            self.out.i16(0);
            self.count = 1;
        }
        o.i32(self.count);
        o.0.extend(self.out.0);
    }

    fn rest(&mut self, len: i64) -> i64 {
        if len <= 0 {
            return 0;
        }
        let pieces = split(len, self.durations);
        for d in &pieces {
            self.beat(*d, &[], false, false);
        }
        pieces.iter().map(|d| d.len).sum()
    }

    /// `tied` for the pieces after the first of a split beat; `last` for the
    /// final piece.
    fn beat(&mut self, d: Dur, notes: &[Note], tied: bool, last: bool) {
        let strings = self.track.tuning.len().min(MAX_STRINGS);
        // shortcut: notes on an eighth string are dropped; GP5 has seven at most.
        let mut notes: Vec<&Note> = notes.iter().filter(|n| n.string < strings).collect();
        notes.sort_by_key(|n| n.string);
        notes.dedup_by_key(|n| n.string);

        let o = &mut self.out;
        let rest = notes.is_empty();
        let mut flags = d.dotted as u8;
        if d.tuplet != 1 {
            flags |= 0x20;
        }
        if rest {
            flags |= 0x40;
        }
        o.u8(flags);
        if rest {
            o.u8(2);
        }
        o.i8(d.value as i32);
        if d.tuplet != 1 {
            o.i32(d.tuplet);
        }
        o.u8(notes.iter().fold(0, |m, n| m | 0x40 >> n.string));
        for n in notes {
            note(o, self.track, n, tied, last);
        }
        o.i16(0);
        self.count += 1;
    }
}

fn note(o: &mut Out, track: &Track, n: &Note, tied: bool, last: bool) {
    let bend = n.bend.as_ref().filter(|b| !tied && !b.points.is_empty());
    let hammer = last && n.legato;
    let trill = n.trill.filter(|_| !tied);
    let harmonic = n.harmonic.filter(|_| n.kind != NoteKind::Dead);
    let effects = bend.is_some() || hammer || trill.is_some() || harmonic.is_some();

    o.u8(0x20 | if effects { 0x08 } else { 0 });
    o.u8(match n.kind {
        NoteKind::Dead => 3,
        _ if tied || n.kind == NoteKind::Tied => 2,
        _ => 1,
    });
    o.i8(if n.kind == NoteKind::Dead { 0 } else { n.fret.clamp(0, 99) });
    o.u8(0);
    if !effects {
        return;
    }

    let f1 = if bend.is_some() { 0x01 } else { 0 } | if hammer { 0x02 } else { 0 };
    let f2 = if harmonic.is_some() { 0x10 } else { 0 } | if trill.is_some() { 0x20 } else { 0 };
    o.u8(f1);
    o.u8(f2);
    if let Some(b) = bend {
        let values: Vec<i32> = b.points.iter().map(|p| p.1).collect();
        let (first, last) = (values[0], *values.last().unwrap());
        let max = values.iter().copied().max().unwrap_or(0);
        o.u8(match () {
            _ if first > 0 && last < first => 5, // pre-bend and release
            _ if first > 0 => 4,                 // pre-bend
            _ if last < max => 2,                // bend and release
            _ => 1,
        });
        o.i32(max);
        // Positions are lost on reading; spread the points out evenly.
        let points = if values.len() == 1 { vec![first, first] } else { values };
        o.i32(points.len() as i32);
        for (i, v) in points.iter().enumerate() {
            o.i32((i * 60 / (points.len() - 1)) as i32);
            o.i32(*v);
            o.u8(0);
        }
    }
    if let Some(h) = harmonic {
        let fretted = track.tuning[n.string] + track.capo + n.fret;
        // Artificial harmonics are written as a pitch class and an octave up.
        let artificial = |pitch: i32, octave: u8, o: &mut Out| {
            let pc = pitch.rem_euclid(12);
            let sharp = matches!(pc, 1 | 3 | 6 | 8 | 10);
            o.0.extend([2, (pc - sharp as i32) as u8, sharp as u8, octave]);
        };
        match h {
            Harmonic::Natural { .. } => o.u8(1),
            Harmonic::Fixed(interval) => {
                artificial(fretted + interval, if interval >= 24 { 2 } else { 1 }, o)
            }
            Harmonic::Artificial { pitch, .. } => artificial(pitch, 1, o),
            Harmonic::Tapped { fret, .. } => o.0.extend([3, fret.clamp(0, 99) as u8]),
        }
    }
    if let Some(t) = trill {
        o.u8(t.fret.clamp(0, 99) as u8);
        o.u8(1); // sixteenths
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_split_into_beats() {
        let d = all_durations();
        let lens = |q: f64| split(ticks(q), &d).iter().map(|d| d.len).collect::<Vec<_>>();
        assert_eq!(lens(1.25), [TPQ, TPQ / 4]);
        assert_eq!(lens(0.75), [TPQ * 3 / 4]);
        assert_eq!(lens(1.0 / 3.0), [TPQ / 3]);
        assert_eq!(lens(4.0 / 3.0), [TPQ * 4 / 3]);
        assert_eq!(lens(5.0), [TPQ * 4, TPQ]);
        assert_eq!(time_signature(ticks(4.0)), (4, 4));
        assert_eq!(time_signature(ticks(3.0)), (3, 4));
        assert_eq!(time_signature(ticks(3.5)), (7, 8));
    }
}
