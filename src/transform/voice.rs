//! What the steps of the transformation know about an instrument and the notes
//! of one voice on it.

use crate::song::{Beat, Note, NoteKind, Track};

/// A tie whose previous note is further back than this is a leftover.
const MAX_TIE_MEASURES: usize = 3;

/// Bend units (as stored in the file) per semitone.
pub(super) const BEND_SEMITONE: i32 = 50;

pub(super) struct Neck {
    /// Sounding pitch of each open string, capo included.
    pub(super) open: Vec<i32>,
    pub(super) max_fret: i32,
}

impl Neck {
    pub(super) fn new(track: &Track, voices: &[Vec<&Beat>; 2]) -> Self {
        let used = voices
            .iter()
            .flatten()
            .flat_map(|b| &b.notes)
            .filter(|n| n.kind == NoteKind::Normal)
            .map(|n| n.fret)
            .max()
            .unwrap_or(0);
        Neck {
            open: track.tuning.iter().map(|t| t + track.capo).collect(),
            // At least an octave, so that every pitch class exists on every string.
            max_fret: (track.frets - track.capo).clamp(12, 36).max(used),
        }
    }

    pub(super) fn pitch(&self, n: &Note) -> i32 {
        n.pitch_on(self.open[n.string])
    }

    /// Nearest fret on `string` giving the pitch or an octave of it, and how
    /// many octaves away that is.
    pub(super) fn fret_for(&self, string: usize, pitch: i32) -> (i32, i32) {
        let want = pitch - self.open[string];
        let fret = self.fold(want);
        (fret, (fret - want).abs() / 12)
    }

    pub(super) fn fold(&self, mut fret: i32) -> i32 {
        if fret < 0 {
            fret = fret.rem_euclid(12);
        }
        while fret > self.max_fret {
            fret -= 12;
        }
        fret
    }
}

/// How far (in semitones) a note and the notes tied to it have to be bent to
/// play their bends upside down. A string can only be bent upwards, so the
/// mirror image of a bend starts bent by this much and is released.
fn bend_total(chain: &[&Note]) -> i32 {
    let values = || chain.iter().filter_map(|n| n.bend.as_ref()).flat_map(|b| &b.points).map(|p| p.1);
    let (Some(max), Some(min)) = (values().max(), values().min()) else { return 0 };
    if max < BEND_SEMITONE || min < 0 {
        return 0; // just a quarter-tone inflection
    }
    // A held pre-bend stays a held pre-bend.
    let held = min == max && chain.iter().all(|n| n.bend.is_some());
    let total = if held { 2 * max } else { max };
    (total + BEND_SEMITONE - 1) / BEND_SEMITONE
}

pub(super) struct Voice<'a> {
    pub(super) neck: &'a Neck,
    pub(super) beats: &'a [&'a Beat],
    /// For every note: position of the next linked note (tie, hammer, slide)
    /// as (beat, note), and whether it is itself linked to an earlier one.
    pub(super) next: Vec<Vec<Option<(usize, usize)>>>,
    pub(super) linked: Vec<Vec<bool>>,
    /// Pitches with ties resolved to the note they continue.
    pub(super) pitch: Vec<Vec<i32>>,
    /// Semitones of inverted bend, shared by all notes of a tie.
    pub(super) bend: Vec<Vec<i32>>,
    /// Constant bend to add to notes that continue an inverted bend.
    pub(super) held_bend: Vec<Vec<i32>>,
}

impl<'a> Voice<'a> {
    pub(super) fn new(neck: &'a Neck, beats: &'a [&'a Beat]) -> Self {
        let mut v = Voice {
            neck,
            beats,
            next: beats.iter().map(|b| vec![None; b.notes.len()]).collect(),
            linked: beats.iter().map(|b| vec![false; b.notes.len()]).collect(),
            pitch: beats
                .iter()
                .map(|b| b.notes.iter().map(|n| neck.pitch(n)).collect())
                .collect(),
            bend: beats.iter().map(|b| vec![0; b.notes.len()]).collect(),
            held_bend: beats.iter().map(|b| vec![0; b.notes.len()]).collect(),
        };
        let mut last: Vec<Option<(usize, usize)>> = vec![None; neck.open.len()];
        for (bi, beat) in beats.iter().enumerate() {
            for (ni, n) in beat.notes.iter().enumerate() {
                if let Some((pb, pn)) = last[n.string] {
                    let tied = n.kind == NoteKind::Tied
                        && beat.measure - beats[pb].measure <= MAX_TIE_MEASURES;
                    if tied {
                        v.pitch[bi][ni] = v.pitch[pb][pn];
                    }
                    let legato = beats[pb].notes[pn].legato && n.kind == NoteKind::Normal;
                    if tied || (legato && bi == pb + 1) {
                        v.next[pb][pn] = Some((bi, ni));
                        v.linked[bi][ni] = true;
                    }
                }
                last[n.string] = Some((bi, ni));
            }
        }
        // Tied notes share one fret, so they must agree on the bend offset.
        for bi in 0..beats.len() {
            for ni in 0..beats[bi].notes.len() {
                if beats[bi].notes[ni].kind == NoteKind::Tied && v.linked[bi][ni] {
                    continue; // handled together with the note that started it
                }
                let mut chain = vec![(bi, ni)];
                let mut at = v.next[bi][ni];
                while let Some((b, n)) = at.filter(|&(b, n)| beats[b].notes[n].kind == NoteKind::Tied) {
                    chain.push((b, n));
                    at = v.next[b][n];
                }
                let notes: Vec<&Note> = chain.iter().map(|&(b, n)| &beats[b].notes[n]).collect();
                let total = bend_total(&notes);
                if total == 0 {
                    continue;
                }
                let mut last = 0;
                for (&(b, n), note) in chain.iter().zip(&notes) {
                    v.bend[b][n] = total;
                    match &note.bend {
                        Some(bend) => last = bend.points.last().map_or(last, |p| p.1),
                        None => v.held_bend[b][n] = total * BEND_SEMITONE - last,
                    }
                }
            }
        }
        v
    }
}
