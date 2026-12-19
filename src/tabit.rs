//! Reads TabIt files (`.tbt`). Newer ones are compressed, so nothing can be
//! patched in place: the notes are unpacked into a grid, and the file is put
//! together again from the changed grid.
//!
//! The layout follows Brenton Bostick's description of the format:
//! <https://github.com/bostick/tabit-file-format>

use std::io::{Read, Write};
use std::ops::Range;

use crate::parser::{is_unpitched_program, ParseError, Reader, Res};
use crate::song::{Beat, Harmonic, Note, NoteKind, Song, Track, Version};

const HEADER: usize = 64;
/// More than the largest possible file unpacks to.
const MAX_UNPACKED: u64 = 64 << 20;
/// Most byte pairs in one chunk of packed cells.
const MAX_CHUNK: usize = 0x1000;

/// Values of string cells other than frets, which start at `FRET`.
pub(crate) const MUTED: u8 = 0x11;
pub(crate) const STOPPED: u8 = 0x12;
pub(crate) const FRET: u8 = 0x80;

/// Effects that say how a note is reached from the one before it.
const LINKS: &[u8] = b"hp/\\brw";
/// Frets at which a harmonic can be a natural one.
pub(crate) const NODES: [i32; 10] = [2, 3, 4, 5, 7, 9, 12, 16, 19, 24];

fn damaged(what: &str) -> ParseError {
    ParseError(format!("The {what} can't be read. The file may be damaged."))
}

pub(crate) fn is_tabit(data: &[u8]) -> bool {
    data.starts_with(b"TBT")
}

/// What happens on every string at every moment of a track.
pub(crate) struct Grid {
    /// `TabIt::width` cells for every space: one per string for the note, one
    /// per string for its effect, and four for the whole track.
    pub(crate) cells: Vec<u8>,
    /// The bytes of the body that these cells were unpacked from.
    span: Range<usize>,
    pub(crate) strings: usize,
    /// Whether any note ends all the others, instead of only the one on its
    /// own string.
    pub(crate) notes_cut_each_other: bool,
}

pub(crate) struct TabIt<'a> {
    data: &'a [u8],
    version: u8,
    /// Where the body starts in the file.
    body_start: usize,
    /// Unpacked bar lines, notes, and anything after them.
    body: Vec<u8>,
    /// String cells per space; tracks may use fewer.
    pub(crate) slots: usize,
    pub(crate) grids: Vec<Grid>,
}

impl<'a> TabIt<'a> {
    /// Cells per space.
    pub(crate) fn width(&self) -> usize {
        2 * self.slots + 4
    }

    /// The cell of a string within a space. We count strings from the highest;
    /// files with eight slots start at the lowest.
    pub(crate) fn slot(&self, strings: usize, string: usize) -> usize {
        if self.slots == 8 { strings - 1 - string } else { string }
    }

    pub(crate) fn read(data: &'a [u8]) -> Res<(Self, Song)> {
        let mut r = Reader { data, pos: 0 };
        r.skip(HEADER)?;
        let version = data[3];
        if !matches!(version, 0x65..=0x6b | 0x6e..=0x72) {
            return Err(ParseError(format!("Unknown TabIt file version ({version:#x}).")));
        }
        let count = data[5] as usize;
        let short = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]) as usize;
        let compressed = version >= 0x6e;

        let info;
        let mut m = if compressed {
            let mut sizes = Reader { data, pos: 0x30 };
            r.skip(sizes.count("metadata bytes", i32::MAX)?)?;
            info = inflate(&data[HEADER..r.pos], "song information")?;
            Reader { data: &info, pos: 0 }
        } else {
            Reader { data, pos: HEADER }
        };

        // The metadata has one property after the other, each for all tracks.
        let spaces: Vec<usize> = match version {
            0x70.. => (0..count).map(|_| m.count("spaces", 0xFFFF)).collect::<Res<_>>()?,
            0x6f => vec![short(0x2a); count],
            _ => vec![4000; count],
        };
        let strings = m.bytes(count)?;
        let programs = m.bytes(count)?;
        m.skip(2 * count)?; // muted guitar, volume
        if version >= 0x71 {
            m.skip(3 * count)?; // modulation, pitch bend
        }
        let mut transpose: &[u8] = &vec![0; count];
        if version >= 0x6e {
            transpose = m.bytes(count)?;
            m.skip(3 * count)?; // bank, reverb, chorus
        }
        let mut highest: &[u8] = &vec![24; count];
        if version >= 0x6b {
            m.skip(count)?; // pan
            highest = m.bytes(count)?;
        }
        let mut channels: &[u8] = &vec![0xFF; count];
        if version >= 0x6a {
            m.skip(count)?; // whether to show MIDI note numbers
            channels = m.bytes(count)?;
        }
        m.skip(2 * count)?; // whether there is text above and below
        let slots = if version >= 0x6b { 8 } else { 6 };
        let tunings = m.bytes(slots * count)?;
        let drums = m.bytes(count)?;
        let (title, artist) = if compressed {
            (m.short_text()?, m.short_text()?)
        } else {
            let names = (m.text(0)?, m.text(0)?);
            m.text(0)?; // comment
            names
        };

        let body_start = if compressed { r.pos } else { m.pos };
        let body = if compressed {
            inflate(&data[body_start..], "notes")?
        } else {
            data[body_start..].to_vec()
        };
        let mut file = TabIt { data, version, body_start, body, slots, grids: Vec::new() };

        let mut b = Reader { data: &file.body, pos: 0 };
        let bars = bar_lengths(&mut b, version, short(0x28), short(0x2a))?;
        let width = file.width();
        for t in 0..count {
            let start = b.pos;
            let cells = unpack(&mut b, width * spaces[t])?;
            let changes_program =
                cells.chunks(width).any(|space| space[2 * slots] == b'I');
            file.grids.push(Grid {
                cells,
                span: start..b.pos,
                strings: strings[t] as usize,
                notes_cut_each_other: programs[t] & 0x80 != 0 && !changes_program,
            });
        }
        // Tuplets: every space can last a fraction of its normal length.
        let mut lengths: Vec<Vec<f64>> = Vec::new();
        for &n in &spaces {
            lengths.push(if version >= 0x70 && data[0x0b] & 0x10 != 0 {
                let ratios = unpack(&mut b, 2 * n)?;
                ratios.chunks(2).map(|r| 0.25 * r[0].max(1) as f64 / r[1].max(1) as f64).collect()
            } else {
                vec![0.25; n]
            });
        }
        if version >= 0x71 {
            for grid in &mut file.grids {
                let size = b.count("effect changes", i32::MAX)?;
                if b.bytes(size)?.chunks_exact(8).any(|change| change[2] == 4) {
                    grid.notes_cut_each_other = false; // the instrument changes
                }
            }
        }
        let trailing = b.data.len() - b.pos;

        let open = if slots == 8 {
            [40, 45, 50, 55, 59, 64, 0, 0]
        } else {
            [64, 59, 55, 50, 45, 40, 0, 0]
        };
        let mut tracks = Vec::new();
        for t in 0..count {
            let strings = strings[t] as usize;
            if strings > slots {
                return Err(damaged("number of strings"));
            }
            let pitch = |string: usize| {
                let slot = file.slot(strings, string);
                open[slot] + (tunings[t * slots + slot] as i8 as i32) + (transpose[t] as i8 as i32)
            };
            tracks.push(Track {
                name: format!("Track {}", t + 1),
                tuning: (0..strings).map(pitch).collect(),
                // A limit like 99 only means that nobody set one.
                frets: if highest[t] <= 36 { highest[t] as i32 } else { 24 },
                capo: 0,
                percussion: drums[t] != 0
                    || channels[t] == 9
                    || is_unpitched_program((programs[t] & 0x7F) as i32),
            });
        }
        let mut beats = Vec::new();
        for (t, lengths) in lengths.iter().enumerate() {
            file.beats(t, lengths, &bars, &mut beats);
        }
        let version = Version::TabIt(version);
        let key_sigs = Vec::new();
        Ok((file, Song { version, title, artist, tracks, key_sigs, beats, trailing }))
    }

    /// Turns the cells of a track into beats. Positions in the resulting beats
    /// and notes are indices into the cells.
    fn beats(&self, track: usize, lengths: &[f64], bars: &[f64], out: &mut Vec<Beat>) {
        let grid = &self.grids[track];
        let first = out.len();
        // Last note on each string, as indices of beat and note.
        let mut last: Vec<Option<(usize, usize)>> = vec![None; grid.strings];
        let (mut time, mut measure, mut bar_start) = (0.0, 0, 0.0);
        for (s, length) in lengths.iter().enumerate() {
            while bars.get(measure).is_some_and(|bar| time >= bar_start + bar - 1e-6) {
                bar_start += bars[measure];
                measure += 1;
            }
            let start = time - bar_start;
            time += length;
            let base = s * self.width();
            let cells = &grid.cells[base..base + self.width()];
            if cells[..self.slots].iter().all(|&c| c == 0) {
                continue;
            }
            if out.len() > first {
                close(out.last_mut().unwrap(), Some((measure, start)), bars);
            }
            let mut notes = Vec::new();
            for string in 0..grid.strings {
                let slot = self.slot(grid.strings, string);
                let (cell, effect) = (cells[slot], cells[self.slots + slot]);
                if cell < FRET && cell != MUTED {
                    continue;
                }
                let mut n = Note::new(string, base + slot);
                n.body.end += 1;
                n.kind = NoteKind::Dead;
                if cell >= FRET {
                    n.kind = NoteKind::Normal;
                    n.fret = (cell - FRET) as i32;
                    if effect == b'<' {
                        n.harmonic = Some(if NODES.contains(&n.fret) {
                            Harmonic::Natural { type_off: None }
                        } else {
                            Harmonic::Fixed(12)
                        });
                    }
                }
                if let (true, Some((b, i))) = (LINKS.contains(&effect), last[string]) {
                    let previous: &mut Beat = &mut out[b];
                    previous.notes[i].legato = true;
                }
                last[string] = Some((out.len(), notes.len()));
                notes.push(n);
            }
            // Where strings are only stopped, this is a rest.
            out.push(Beat {
                track,
                voice: 0,
                measure,
                start,
                duration: 0.0,
                flags_off: base,
                chord: None,
                beat_harmonic_off: None,
                notes_span: base..base + self.slots,
                notes,
            });
        }
        if out.len() > first {
            close(out.last_mut().unwrap(), None, bars);
        }
    }

    /// The file with the current contents of the grids.
    pub(crate) fn write(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(self.body.len() + 1024);
        let mut pos = 0;
        for grid in &self.grids {
            body.extend_from_slice(&self.body[pos..grid.span.start]);
            pack(&grid.cells, &mut body);
            pos = grid.span.end;
        }
        body.extend_from_slice(&self.body[pos..]);

        let mut out = self.data[..self.body_start].to_vec();
        if self.version >= 0x6e {
            let mut z = flate2::write::ZlibEncoder::new(out, flate2::Compression::best());
            z.write_all(&body).expect("writing to memory can't fail");
            out = z.finish().expect("writing to memory can't fail");
        } else {
            out.extend(body);
        }
        if self.version >= 0x68 {
            let checksum = crc32fast::hash(&out[HEADER..]);
            out[0x34..0x38].copy_from_slice(&checksum.to_le_bytes());
            let size = out.len() as u32;
            out[0x38..0x3c].copy_from_slice(&size.to_le_bytes());
            let checksum = crc32fast::hash(&out[..0x3c]);
            out[0x3c..0x40].copy_from_slice(&checksum.to_le_bytes());
        }
        out
    }
}

/// Ends a beat where the next one starts, or at the end of its bar.
fn close(beat: &mut Beat, next: Option<(usize, f64)>, bars: &[f64]) {
    let end = match next {
        Some((measure, start)) if measure == beat.measure => start,
        _ => bars.get(beat.measure).copied().unwrap_or(beat.start + 1.0),
    };
    beat.duration = (end - beat.start).max(0.0);
}

fn inflate(data: &[u8], what: &str) -> Res<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .take(MAX_UNPACKED)
        .read_to_end(&mut out)
        .map_err(|_| damaged(what))?;
    Ok(out)
}

/// The length of every bar in quarter notes.
fn bar_lengths(b: &mut Reader, version: u8, count: usize, spaces: usize) -> Res<Vec<f64>> {
    let mut bars = Vec::new();
    if version >= 0x70 {
        for _ in 0..count {
            bars.push(b.count("spaces in a bar", 0xFFFF)? as f64 * 0.25);
            b.skip(2)?; // kind of bar line, number of repeats
        }
        return Ok(bars);
    }
    let spaces = if version == 0x6f { spaces } else { 4000 };
    let mut length = 0;
    for cell in unpack(b, spaces)? {
        let kind = cell & 0x0F;
        // Opening repeats are in front of their space, other lines behind it.
        if kind == 3 && length > 0 {
            bars.push(length as f64 * 0.25);
            length = 0;
        }
        length += 1;
        if matches!(kind, 1 | 2 | 4) {
            bars.push(length as f64 * 0.25);
            length = 0;
        }
    }
    bars.push(length as f64 * 0.25);
    Ok(bars)
}

/// Reads run-length encoded cells, which may be spread over several chunks.
fn unpack(r: &mut Reader, size: usize) -> Res<Vec<u8>> {
    let mut out = Vec::new();
    while out.len() < size {
        let pairs = r.u16()? as usize;
        let end = r.pos + 2 * pairs;
        while r.pos < end {
            let mut run = r.u8()? as usize;
            if run == 0 {
                run = r.u16()? as usize;
            }
            let value = r.u8()?;
            if run > size - out.len() {
                return Err(damaged("notes"));
            }
            out.resize(out.len() + run, value);
        }
        if r.pos != end {
            return Err(damaged("notes"));
        }
    }
    Ok(out)
}

fn pack(cells: &[u8], out: &mut Vec<u8>) {
    let mut chunk: Vec<u8> = Vec::new();
    let mut flush = |chunk: &mut Vec<u8>| {
        out.extend(((chunk.len() / 2) as u16).to_le_bytes());
        out.append(chunk);
    };
    for same in cells.chunk_by(|a, b| a == b) {
        for run in same.chunks(0xFFFF) {
            let long = run.len() > 0xFF;
            if chunk.len() / 2 + 1 + long as usize > MAX_CHUNK {
                flush(&mut chunk);
            }
            if long {
                chunk.push(0);
                chunk.extend((run.len() as u16).to_le_bytes());
            } else {
                chunk.push(run.len() as u8);
            }
            chunk.push(run[0]);
        }
    }
    if !chunk.is_empty() {
        flush(&mut chunk);
    }
}
