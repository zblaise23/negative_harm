//! Finds the major or minor triad underlying each moment of a song, using all
//! pitched tracks together.

use std::collections::{BTreeMap, HashMap};

use crate::parser::{Beat, NoteKind, Song};
use crate::transform::sounding_pitch;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Triad {
    pub root: u8,
    pub minor: bool,
}

impl Triad {
    fn from_index(i: usize) -> Self {
        Triad { root: (i / 2) as u8, minor: i % 2 == 1 }
    }

    /// Root, third and fifth.
    pub fn pitch_classes(self) -> [usize; 3] {
        let root = self.root as usize;
        [root, (root + if self.minor { 3 } else { 4 }) % 12, (root + 7) % 12]
    }
}

/// Measure, and quarter note within it.
type Slot = (usize, usize);

/// The chord in every quarter note of the song in which something sounds.
pub struct ChordMap(BTreeMap<Slot, Triad>);

fn first_quarter(beat: &Beat) -> usize {
    (beat.start + 1e-6) as usize
}

impl ChordMap {
    pub fn new(song: &Song) -> Self {
        const STATES: usize = 24;

        // Duration of each pitch class, and the lowest pitch.
        let mut slots: BTreeMap<Slot, ([f64; 12], i32)> = BTreeMap::new();
        let mut overall = [0.0f64; 12];
        // Last pitch per track, voice and string, for ties.
        let mut last: HashMap<(usize, usize, usize), i32> = HashMap::new();
        for beat in &song.beats {
            let track = &song.tracks[beat.track];
            if track.percussion {
                continue;
            }
            for n in &beat.notes {
                let string = (beat.track, beat.voice, n.string);
                let pitch = match n.kind {
                    NoteKind::Normal => sounding_pitch(track.tuning[n.string] + track.capo, n),
                    NoteKind::Tied => match last.get(&string) {
                        Some(&p) => p,
                        None => continue,
                    },
                    _ => continue,
                };
                last.insert(string, pitch);
                let pc = pitch.rem_euclid(12) as usize;
                overall[pc] += beat.duration;
                let end = beat.start + beat.duration;
                let mut quarter = first_quarter(beat);
                while (quarter as f64) < end - 1e-6 {
                    let overlap = end.min(quarter as f64 + 1.0) - beat.start.max(quarter as f64);
                    let slot =
                        slots.entry((beat.measure, quarter)).or_insert(([0.0; 12], i32::MAX));
                    slot.0[pc] += overlap.max(0.0);
                    slot.1 = slot.1.min(pitch);
                    quarter += 1;
                }
            }
        }
        let overall_sum = overall.iter().sum::<f64>().max(1e-9);

        // Find the best path through the triads, where every change has a cost
        // so that passing notes don't count as chords.
        let mut total = [0.0f64; STATES];
        let mut back: Vec<[usize; STATES]> = Vec::with_capacity(slots.len());
        let mut measure = None;
        for (&(m, _), (weights, lowest)) in &slots {
            let change = if measure == Some(m) { 0.6 } else { 0.3 };
            measure = Some(m);
            let best = lowest_index(&total);
            let sum = weights.iter().sum::<f64>().max(1e-9);
            let mut from = [0; STATES];
            let mut new = [0.0; STATES];
            for s in 0..STATES {
                let jump = total[best] + change;
                (new[s], from[s]) = if total[s] <= jump { (total[s], s) } else { (jump, best) };
                let triad = Triad::from_index(s);
                let tones = triad.pitch_classes();
                let inside = tones.iter().map(|&t| weights[t]).sum::<f64>() / sum;
                let mut fit = inside - 0.5 * (1.0 - inside);
                if lowest.rem_euclid(12) == triad.root as i32 {
                    fit += 0.3;
                }
                // Decides power chords: take the third the song uses more.
                fit += 0.2 * overall[tones[1]] / overall_sum;
                new[s] -= fit;
            }
            total = new;
            back.push(from);
        }

        let mut state = lowest_index(&total);
        let mut chords = BTreeMap::new();
        for (&slot, from) in slots.keys().zip(&back).rev() {
            chords.insert(slot, Triad::from_index(state));
            state = from[state];
        }
        ChordMap(chords)
    }

    /// The chord at the start of a beat. Silence belongs to the chord before it.
    pub fn at(&self, beat: &Beat) -> Triad {
        let slot = (beat.measure, first_quarter(beat));
        self.0
            .range(..=slot)
            .next_back()
            .or_else(|| self.0.iter().next())
            .map_or(Triad { root: 0, minor: false }, |(_, &t)| t)
    }
}

fn lowest_index(costs: &[f64]) -> usize {
    (0..costs.len()).min_by(|&a, &b| costs[a].total_cmp(&costs[b])).unwrap()
}
