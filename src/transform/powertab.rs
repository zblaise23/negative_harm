//! Writes transformed notes into a copy of a Power Tab file.

use std::collections::HashSet;

use super::fingering::BeatPlan;
use super::voice::Voice;
use super::writer::Edits;
use super::Output;
use crate::harmony::mirror_key_signature;
use crate::powertab::{flag, symbol, Layout, QUARTER_TONE};
use crate::song::{natural_interval, Harmonic, KeySig, NoteKind};

/// Most symbols that a note has room for.
const MAX_SYMBOLS: usize = 3;
/// The widest bend, in quarter tones.
const MAX_BEND: i32 = 12;
/// The highest fret Power Tab knows.
const MAX_FRET: i32 = 29;

pub(super) struct Writer<'a> {
    data: &'a [u8],
    edits: Edits<'a>,
}

impl<'a> Writer<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        let mut edits = Edits::new(data);
        let layout = Layout::read(data).expect("the file has been parsed before");
        for (range, bytes) in layout.remove_chords() {
            edits.add(range, bytes);
        }
        Writer { data, edits }
    }

    /// `unfinished` has the notes whose bend must be completed by the note
    /// tied to them.
    fn note(
        &self,
        voice: &Voice,
        plans: &[BeatPlan],
        (bi, ni): (usize, usize),
        unfinished: &mut HashSet<(usize, usize)>,
    ) -> Vec<u8> {
        let n = &voice.beats[bi].notes[ni];
        let planned = &plans[bi].notes[ni];
        let p = planned.placed;
        let body = &self.data[n.body.clone()];
        let mut flags = u16::from_le_bytes([body[1], body[2]]);
        let mut symbols: Vec<[u8; 4]> =
            body[4..].chunks_exact(4).map(|s| [s[0], s[1], s[2], s[3]]).collect();
        let fret = if n.kind == NoteKind::Dead { n.fret } else { p.fret };
        let place = |fret: i32| (p.string as u8) << 5 | fret.clamp(0, 31) as u8;

        // How many frets it is to the next note, if they are connected.
        let next = voice.next[bi][ni].map(|(b, i)| plans[b].notes[i].placed);
        let steps = next.filter(|q| q.string == p.string).map(|q| q.fret - p.fret);

        if flags & (flag::HAMMER | flag::PULL) != 0 {
            let hammer = match steps {
                Some(steps) if steps != 0 && flags & flag::NOWHERE == 0 => steps > 0,
                _ => flags & flag::HAMMER == 0,
            };
            flags &= !(flag::HAMMER | flag::PULL);
            flags |= if hammer { flag::HAMMER } else { flag::PULL };
        }
        if let Some(kind) = planned.restrike {
            flags &= !(flag::TIED | flag::TIE_WRAP);
            if kind == NoteKind::Dead {
                flags |= flag::MUTED;
            }
        }

        let bend = voice.bend[bi][ni];
        let pitch_class = (voice.neck.open[p.string] + p.fret).rem_euclid(12);
        let mut bent = None;
        symbols.retain_mut(|s| {
            match s[3] {
                symbol::SLIDE => {
                    s[2] = match s[2] {
                        into @ 1..=6 => ((into - 1) ^ 1) + 1, // from below <-> above
                        into => into,
                    };
                    s[0] = (s[0] as i8).wrapping_neg() as u8;
                    match s[1] {
                        3 => s[1] = 4, // down <-> up
                        4 => s[1] = 3,
                        1 | 2 => {
                            if let Some(steps) = steps {
                                s[0] = steps as i8 as u8;
                            }
                        }
                        _ => {}
                    }
                }
                symbol::TAPPED => {
                    let distance = s[0] as i32 - n.fret;
                    if p.fret + distance <= MAX_FRET {
                        s[0] = (p.fret + distance).max(0) as u8;
                    } else {
                        // Too high to tap; the same pitch can still be written
                        // as an artificial harmonic.
                        let interval = natural_interval(distance);
                        let octave = if interval >= 24 { 2 } else { 1 };
                        let pitch = (pitch_class + interval).rem_euclid(12) as u8;
                        *s = [pitch, 1, octave, symbol::ARTIFICIAL];
                    }
                }
                symbol::TRILL => {
                    s[2] = voice.neck.fold(p.fret + bend + n.fret - s[2] as i32) as u8;
                }
                symbol::ARTIFICIAL => {
                    if let Some(Harmonic::Artificial { pitch, .. }) = n.harmonic {
                        let interval = pitch - voice.pitch[bi][ni];
                        s[0] = (pitch_class + interval).rem_euclid(12) as u8;
                        s[1] = 1; // the usual spelling
                    }
                }
                symbol::BEND if bend > 0 => bent = Some(s[1]),
                _ => return true,
            }
            s[3] != symbol::BEND
        });
        if let (Some(duration), Some(b)) = (bent, &n.bend) {
            let top = bend * 2;
            let points: Vec<i32> = b.points.iter().map(|q| top - q.1 / QUARTER_TONE).collect();
            // There is no symbol for a pre-bend, release and another bend.
            // The last part is left to the tied note, if there is one.
            if points.len() > 2 && points[2] != points[1] {
                unfinished.insert((bi, ni));
            }
            symbols.extend(bend_symbol(points[0], points[1], duration));
        }
        let held = voice.held_bend[bi][ni] / QUARTER_TONE;
        if held > 0 && unfinished.contains(&(bi, ni)) && symbols.len() < MAX_SYMBOLS {
            symbols.extend(bend_symbol(0, held, 1));
            unfinished.remove(&(bi, ni));
        }
        if unfinished.contains(&(bi, ni)) {
            if let Some(tied) = voice.next[bi][ni] {
                unfinished.insert(tied);
            }
        }

        let natural = matches!(n.harmonic, Some(Harmonic::Natural { .. }));
        if natural && !p.natural && n.kind != NoteKind::Dead {
            // No natural harmonic has this pitch here; fret it instead.
            flags &= !flag::NATURAL_HARMONIC;
            if symbols.len() < MAX_SYMBOLS {
                symbols.push([pitch_class as u8, 1, 1, symbol::ARTIFICIAL]); // an octave up
            }
        }

        let mut out = vec![place(fret)];
        out.extend(flags.to_le_bytes());
        out.push(symbols.len() as u8);
        out.extend(symbols.concat());
        out
    }
}

impl Output for Writer<'_> {
    fn mirror_key_signatures(&mut self, key_sigs: &[KeySig], tonic: u8) {
        for k in key_sigs {
            let (accidentals, minor) = mirror_key_signature(k.accidentals, k.minor, tonic);
            let code = if accidentals < 0 { 7 - accidentals } else { accidentals } as u8;
            let shown = self.data[k.off] & 0x90;
            self.edits.add(k.off..k.off + 1, vec![shown | code | (minor as u8) << 6]);
        }
    }

    fn write_voice(&mut self, voice: &Voice, plans: &[BeatPlan]) {
        let mut unfinished = HashSet::new();
        for (bi, beat) in voice.beats.iter().enumerate() {
            let mut bodies: Vec<Vec<u8>> = (0..beat.notes.len())
                .map(|ni| self.note(voice, plans, (bi, ni), &mut unfinished))
                .collect();
            // Notes are stored from the highest string to the lowest. The tags
            // in between stay where they are.
            bodies.sort_by_key(|b| b[0] >> 5);
            for (n, body) in beat.notes.iter().zip(bodies) {
                self.edits.add(n.body.clone(), body);
            }
        }
    }

    fn finish(self: Box<Self>) -> Vec<u8> {
        self.edits.finish()
    }
}

/// A bend from one height to another, in quarter tones. `None` if there is
/// nothing to bend.
fn bend_symbol(from: i32, to: i32, duration: u8) -> Option<[u8; 4]> {
    const MID: u8 = 1;
    const HIGH: u8 = 2;
    let (from, to) = (from.clamp(0, MAX_BEND) as u8, to.clamp(0, MAX_BEND) as u8);
    // Kind, height, height after the release, and where the arrow goes.
    let (kind, bent, release, start, end) = match (from, to) {
        (0, 0) => return None,
        (a, b) if a == b => (5, a, 0, MID, HIGH),
        (a, b) if a > b => (4, a, b, MID, HIGH),
        (_, b) => (2, b, 0, MID, HIGH),
    };
    Some([bent << 4 | release, duration, kind << 4 | start << 2 | end, symbol::BEND])
}
