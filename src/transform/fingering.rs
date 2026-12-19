//! Finds playable positions for the mirrored notes. Knows nothing about how
//! they are stored in the file.

use std::collections::HashMap;

use super::voice::Voice;
use crate::song::{natural_interval, Harmonic, NoteKind};

/// Strings sounding in the first voice, per measure: (start, end, string).
pub(super) type Busy = HashMap<usize, Vec<(f64, f64, usize)>>;

/// Natural harmonics used when re-fingering: (fret, semitones above open).
const NATURAL_NODES: [(i32, i32); 6] = [(12, 12), (7, 19), (5, 24), (4, 28), (19, 19), (9, 28)];

/// How to play one beat. Empty if the beat has no notes.
#[derive(Default)]
pub(super) struct BeatPlan {
    /// One for every note of the beat, in the same order.
    pub(super) notes: Vec<PlannedNote>,
    /// Whether a beat-wide natural harmonic has to become an artificial one.
    pub(super) to_artificial: bool,
}

pub(super) struct PlannedNote {
    pub(super) placed: Placed,
    /// What a tie that can't be kept is turned into.
    pub(super) restrike: Option<NoteKind>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Placed {
    pub(super) string: usize,
    pub(super) fret: i32,
    /// For harmonics: whether a natural one is still used.
    pub(super) natural: bool,
    cost: f64,
}

/// What is known about the last note on each original string.
#[derive(Clone, Copy)]
struct Origin {
    id: usize,
    kind: NoteKind,
    /// Whether another note will be tied to this one.
    tied_on: bool,
    placed: Placed,
}

/// Plans every beat of a voice. `sums` has the mirror sum of every beat. The
/// first voice of a track has to be planned before the second.
pub(super) fn plan(voice: &Voice, sums: &[i32], busy: &mut Busy) -> Vec<BeatPlan> {
    let strings = voice.neck.open.len();
    let mut plans = Vec::with_capacity(voice.beats.len());
    let mut origins: Vec<Option<Origin>> = vec![None; strings];
    // Id of the last note written on each new string.
    let mut on_string: Vec<Option<usize>> = vec![None; strings];
    let mut next_id = 0;
    let mut hand = 5.0;

    for (bi, beat) in voice.beats.iter().enumerate() {
        if beat.notes.is_empty() {
            plans.push(BeatPlan::default());
            continue;
        }

        let count = beat.notes.len();
        let mut result: Vec<Option<Placed>> = vec![None; count];
        // Ties that can't be kept become new notes of this kind.
        let mut restrike: Vec<Option<NoteKind>> = vec![None; count];
        let mut used = vec![false; strings];
        // Ties first: they must stay exactly where the note started.
        for (i, n) in beat.notes.iter().enumerate() {
            if n.kind != NoteKind::Tied {
                continue;
            }
            if let (Some(o), true) = (origins[n.string], voice.linked[bi][i]) {
                if !used[o.placed.string] && on_string[o.placed.string] == Some(o.id) {
                    used[o.placed.string] = true;
                    result[i] = Some(o.placed);
                } else {
                    let dead = o.kind == NoteKind::Dead;
                    restrike[i] = Some(if dead { NoteKind::Dead } else { NoteKind::Normal });
                }
            } else {
                // Tied to nothing. Left as it is, it could pick up an
                // unrelated note on its new string.
                restrike[i] = Some(NoteKind::Normal);
            }
        }

        let mut avoid = vec![0.0; strings];
        // Keep strings free that still hold a note to be tied later on.
        for (s, o) in origins.iter().enumerate() {
            let Some(o) = o else { continue };
            if o.tied_on
                && on_string[o.placed.string] == Some(o.id)
                && !beat.notes.iter().any(|n| n.string == s)
            {
                avoid[o.placed.string] += 50.0;
            }
        }
        if beat.voice == 1 {
            for &(start, end, s) in busy.get(&beat.measure).into_iter().flatten() {
                if start < beat.start + beat.duration - 1e-6 && end > beat.start + 1e-6 {
                    avoid[s] += 25.0;
                }
            }
        }

        let open: Vec<usize> = (0..count).filter(|&i| result[i].is_none()).collect();
        let search = BeatSearch { voice, sums, bi, used: &used, avoid: &avoid, hand };
        let solve = |technique: Technique| {
            let options: Vec<Vec<Placed>> = open
                .iter()
                .map(|&i| {
                    let held = origins[beat.notes[i].string].map(|o| o.placed.string);
                    search.candidates(i, held, technique)
                })
                .collect();
            assign(options, strings)
        };
        let mut to_artificial = false;
        let solution = if beat.beat_harmonic_off.is_some() {
            // One setting for the whole beat: all natural or none.
            let keeps_artificial = result.iter().flatten().any(|p| !p.natural);
            let all_natural = if keeps_artificial { None } else { solve(Technique::Natural) };
            to_artificial = all_natural.is_none();
            all_natural.or_else(|| solve(Technique::Artificial))
        } else {
            solve(Technique::Any)
        }
        .expect("every pitch class exists on every string");
        for (&i, p) in open.iter().zip(solution) {
            result[i] = Some(p);
        }
        let notes: Vec<PlannedNote> = result
            .into_iter()
            .flatten()
            .zip(restrike)
            .map(|(placed, restrike)| PlannedNote { placed, restrike })
            .collect();

        // Update what later beats need to know.
        let mut fretted = (0, 0.0);
        let mut updates = Vec::with_capacity(count);
        for (i, (n, planned)) in beat.notes.iter().zip(&notes).enumerate() {
            let p = planned.placed;
            let continues = n.kind == NoteKind::Tied && planned.restrike.is_none();
            let id = match origins[n.string] {
                Some(o) if continues => o.id,
                _ => {
                    next_id += 1;
                    next_id
                }
            };
            let kind = match origins[n.string] {
                Some(o) if n.kind == NoteKind::Tied && voice.linked[bi][i] => o.kind,
                _ if n.kind == NoteKind::Tied => NoteKind::Normal,
                _ => n.kind,
            };
            on_string[p.string] = Some(id);
            updates.push((
                n.string,
                Origin {
                    id,
                    kind,
                    tied_on: voice.next[bi][i]
                        .is_some_and(|(b, j)| voice.beats[b].notes[j].kind == NoteKind::Tied),
                    placed: p,
                },
            ));
            if kind == NoteKind::Normal && p.fret > 0 && !p.natural {
                fretted = (fretted.0 + 1, fretted.1 + p.fret as f64);
            }
            if beat.voice == 0 {
                let end = beat.start + beat.duration;
                busy.entry(beat.measure).or_default().push((beat.start, end, p.string));
            }
        }
        for (s, o) in updates {
            origins[s] = Some(o);
        }
        if fretted.0 > 0 {
            hand = (hand + fretted.1 / fretted.0 as f64) / 2.0;
        }
        plans.push(BeatPlan { notes, to_artificial });
    }
    plans
}

/// Fretted pitch that makes a note sound as the mirror image of itself.
fn target(voice: &Voice, bi: usize, ni: usize, sum: i32) -> i32 {
    let n = &voice.beats[bi].notes[ni];
    let mirrored = sum - voice.pitch[bi][ni] - voice.bend[bi][ni];
    let interval = match n.harmonic {
        Some(Harmonic::Fixed(i)) => i,
        Some(Harmonic::Tapped { fret, .. }) => natural_interval(fret - n.fret),
        Some(Harmonic::Artificial { pitch, .. }) => {
            // Only these intervals exist as harmonics. Anything else is left
            // over from editing the fret later and isn't what sounds.
            let i = (pitch - voice.pitch[bi][ni]).rem_euclid(12);
            if matches!(i, 4 | 7 | 10) { i } else { 0 }
        }
        Some(Harmonic::Natural { .. }) | None => 0,
    };
    // It is the harmonic that gets heard, so that is what must be mirrored.
    // Harmonics keep their interval above the fretted note.
    let twice = (2 * interval).rem_euclid(12);
    mirrored - if twice > 6 { twice - 12 } else { twice }
}

/// Ways to play notes that were natural harmonics.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Technique {
    Natural,
    Artificial,
    Any,
}

/// The situation in which the notes of one beat have to be placed.
struct BeatSearch<'a> {
    voice: &'a Voice<'a>,
    sums: &'a [i32],
    bi: usize,
    /// Strings that are already taken.
    used: &'a [bool],
    /// Cost of using each string.
    avoid: &'a [f64],
    /// Fret around which the hand is.
    hand: f64,
}

impl BeatSearch<'_> {
    /// Every way to play one note, at most one per string and technique.
    /// `held` is the string that the note before it was moved to.
    fn candidates(&self, ni: usize, held: Option<usize>, technique: Technique) -> Vec<Placed> {
        let &BeatSearch { voice, sums, bi, used, avoid, hand } = self;
        let neck = voice.neck;
        let n = &voice.beats[bi].notes[ni];
        let free = (0..used.len()).filter(|&s| !used[s]);
        if matches!(n.kind, NoteKind::Dead | NoteKind::Opaque) {
            return free
                .map(|s| Placed {
                    string: s,
                    fret: n.fret,
                    natural: false,
                    cost: 2.0 * s.abs_diff(n.string) as f64 + avoid[s],
                })
                .collect();
        }

        let is_natural = matches!(n.harmonic, Some(Harmonic::Natural { .. }));
        let target = target(voice, bi, ni, sums[bi]);
        let mut chain = Vec::new();
        let mut at = voice.next[bi][ni];
        while let (Some((b, i)), true) = (at, chain.len() < 8) {
            chain.push(self::target(voice, b, i, sums[b]));
            at = voice.next[b][i];
        }

        let mut out = Vec::new();
        for s in free {
            let mut base = avoid[s];
            // Hammer-ons and slides only work along one string.
            if voice.linked[bi][ni] && held.is_some_and(|h| h != s) {
                base += 35.0;
            }
            if is_natural && technique != Technique::Artificial {
                for (fret, interval) in NATURAL_NODES {
                    let off = neck.open[s] + interval - target;
                    if off % 12 == 0 && fret <= neck.max_fret {
                        let cost = base
                            + 3.0 * (off.abs() / 12) as f64
                            + if matches!(fret, 12 | 7 | 5) { 0.0 } else { 3.0 };
                        out.push(Placed { string: s, fret, natural: true, cost });
                    }
                }
            }
            if is_natural && technique == Technique::Natural {
                continue;
            }
            // An artificial harmonic sounds an octave above the fretted note.
            let wanted = if is_natural { target - 12 } else { target };
            let (fret, octaves) = neck.fret_for(s, wanted);
            let mut cost = base + 40.0 * octaves as f64 + 0.1 * fret as f64;
            if fret > 0 {
                cost += 0.5 * (fret as f64 - hand).abs();
            } else if voice.bend[bi][ni] > 0 || n.bend.is_some() {
                cost += 30.0; // can't bend an open string
            }
            if is_natural {
                cost += 8.0;
            }
            let unreachable = chain
                .iter()
                .filter(|&&t| !(0..=neck.max_fret).contains(&(t - neck.open[s])))
                .count();
            cost += 15.0 * unreachable.min(3) as f64;
            for stored in [n.grace, n.trill].into_iter().flatten() {
                let other = fret + voice.bend[bi][ni] + n.fret - stored.fret;
                if !(0..=neck.max_fret).contains(&other) {
                    cost += 15.0;
                }
            }
            out.push(Placed { string: s, fret, natural: false, cost });
        }
        out
    }
}

/// Finds the cheapest way to put every note on a string of its own.
fn assign(mut options: Vec<Vec<Placed>>, strings: usize) -> Option<Vec<Placed>> {
    struct Search<'a> {
        options: &'a [Vec<Placed>],
        chosen: Vec<Placed>,
        taken: Vec<bool>,
        best: Option<(f64, Vec<Placed>)>,
    }
    impl Search<'_> {
        fn run(&mut self, cost: f64) {
            if self.best.as_ref().is_some_and(|b| cost >= b.0) {
                return;
            }
            let Some(options) = self.options.get(self.chosen.len()) else {
                let cost = cost + shape_cost(&self.chosen);
                if self.best.as_ref().is_none_or(|b| cost < b.0) {
                    self.best = Some((cost, self.chosen.clone()));
                }
                return;
            };
            for p in options {
                if !self.taken[p.string] {
                    self.taken[p.string] = true;
                    self.chosen.push(*p);
                    self.run(cost + p.cost);
                    self.chosen.pop();
                    self.taken[p.string] = false;
                }
            }
        }
    }
    for o in &mut options {
        o.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    }
    let mut search =
        Search { options: &options, chosen: Vec::new(), taken: vec![false; strings], best: None };
    search.run(0.0);
    search.best.map(|b| b.1)
}

/// Penalizes wide stretches and skipped strings within a chord.
fn shape_cost(notes: &[Placed]) -> f64 {
    let fretted = || notes.iter().filter(|p| p.fret > 0 && !p.natural).map(|p| p.fret);
    let span = match (fretted().min(), fretted().max()) {
        (Some(lo), Some(hi)) => hi - lo,
        _ => 0,
    };
    let low = notes.iter().map(|p| p.string).min().unwrap_or(0);
    let high = notes.iter().map(|p| p.string).max().unwrap_or(0);
    let skipped = (high - low + 1).saturating_sub(notes.len().max(1));
    6.0 * (span - 3).max(0) as f64 + 8.0 * (span - 4).max(0) as f64 + 3.0 * skipped as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::{Beat, Note, Track};
    use crate::transform::voice::Neck;

    fn beat(index: usize, notes: &[(usize, NoteKind, i32)]) -> Beat {
        let notes = notes.iter().map(|&(string, kind, fret)| {
            let mut n = Note::new(string, 0);
            (n.kind, n.fret) = (kind, fret);
            n
        });
        Beat {
            track: 0,
            voice: 0,
            measure: 0,
            start: index as f64,
            duration: 1.0,
            flags_off: 0,
            chord: None,
            beat_harmonic_off: None,
            notes_span: 0..0,
            notes: notes.collect(),
        }
    }

    #[test]
    fn chords_are_playable_and_ties_stay_put() {
        use NoteKind::{Normal, Tied};
        let track = Track {
            name: String::new(),
            tuning: vec![64, 59, 55, 50, 45, 40],
            frets: 24,
            capo: 0,
            percussion: false,
        };
        // A C major chord whose top note is held.
        let chord = [(0, Normal, 0), (1, Normal, 1), (2, Normal, 0), (3, Normal, 2), (4, Normal, 3)];
        let beats = [beat(0, &chord), beat(1, &[(0, Tied, 0)])];
        let beats: Vec<&Beat> = beats.iter().collect();
        let neck = Neck::new(&track, &[beats.clone(), vec![]]);
        let voice = Voice::new(&neck, &beats);
        let sum = 115; // C <-> G
        let plans = plan(&voice, &[sum, sum], &mut Busy::new());

        let placed: Vec<Placed> = plans[0].notes.iter().map(|n| n.placed).collect();
        for (p, pitch) in placed.iter().zip(&voice.pitch[0]) {
            assert_eq!((neck.open[p.string] + p.fret - (sum - pitch)) % 12, 0);
        }
        let mut strings: Vec<usize> = placed.iter().map(|p| p.string).collect();
        strings.sort();
        strings.dedup();
        assert_eq!(strings.len(), chord.len());

        let tied = &plans[1].notes[0];
        assert_eq!(tied.restrike, None);
        assert_eq!((tied.placed.string, tied.placed.fret), (placed[0].string, placed[0].fret));
    }
}
