//! Chooses the octave of the mirror, which decides the register of a part.

use super::voice::Voice;
use crate::song::NoteKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Register {
    /// Move the mirror by octaves between phrases so each part stays near its
    /// original register.
    Follow,
    /// One fixed mirror axis per track, or per chord if the axis follows the
    /// chords.
    Strict,
}

/// Picks the mirror axis for every beat. All candidates give the same note
/// names and differ by octaves only. Changing it breaks the melodic
/// contour, so that only happens when it pays off, preferably after rests.
/// `axes` has the mirror sum of every beat, modulo 12. Where it changes, the
/// contour breaks anyway and the octave can be chosen freely.
pub(super) fn choose_mirrors(voice: &Voice, axes: &[i32], register: Register) -> Vec<i32> {
    const STATES: usize = 20;
    let lowest = *voice.neck.open.iter().min().unwrap();
    let highest = *voice.neck.open.iter().max().unwrap() + voice.neck.max_fret;
    let sum_of = |bi: usize, state: usize| axes[bi] + 12 * state as i32;

    let mut total = [0.0f64; STATES];
    let mut back: Vec<[usize; STATES]> = Vec::with_capacity(voice.beats.len());
    let mut after_rest = true;
    for (bi, beat) in voice.beats.iter().enumerate() {
        let pitches: Vec<i32> = (0..beat.notes.len())
            .filter(|&i| matches!(beat.notes[i].kind, NoteKind::Normal | NoteKind::Tied))
            .map(|i| voice.pitch[bi][i])
            .collect();
        let linked = voice.linked[bi].iter().any(|&l| l);
        let switch = match register {
            _ if bi > 0 && axes[bi] != axes[bi - 1] => 0.0,
            Register::Strict => f64::INFINITY,
            Register::Follow if linked => 1000.0,
            Register::Follow if after_rest => 6.0,
            Register::Follow => 20.0,
        };
        let best = (0..STATES).min_by(|&a, &b| total[a].total_cmp(&total[b])).unwrap();
        let mut from = [0; STATES];
        let mut new = [0.0; STATES];
        for s in 0..STATES {
            let stay = total[s];
            let jump = total[best] + switch;
            (new[s], from[s]) = if stay <= jump { (stay, s) } else { (jump, best) };
            if !pitches.is_empty() {
                let mean = pitches.iter().sum::<i32>() as f64 / pitches.len() as f64;
                let shift = sum_of(bi, s) as f64 - 2.0 * mean;
                new[s] += shift * shift / 40.0;
                for p in &pitches {
                    let q = sum_of(bi, s) - p;
                    let outside = (lowest - q).max(q - highest).max(0);
                    if outside > 0 {
                        new[s] += 30.0 + outside as f64;
                    }
                }
            }
        }
        total = new;
        back.push(from);
        after_rest = beat.notes.is_empty();
    }

    let mut state = (0..STATES).min_by(|&a, &b| total[a].total_cmp(&total[b])).unwrap();
    let mut sums = vec![0; voice.beats.len()];
    for bi in (0..voice.beats.len()).rev() {
        sums[bi] = sum_of(bi, state);
        state = back[bi][state];
    }
    sums
}
