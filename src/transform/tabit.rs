//! Writes transformed notes into the cells of a TabIt file.

use super::fingering::{BeatPlan, PlannedNote};
use super::voice::Voice;
use super::Output;
use crate::song::{Harmonic, KeySig, Note, NoteKind};
use crate::tabit::{TabIt, FRET, MUTED, NODES, STOPPED};

pub(super) struct Writer<'a> {
    file: TabIt<'a>,
}

impl<'a> Writer<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        let (file, _) = TabIt::read(data).expect("the file has been parsed before");
        Writer { file }
    }
}

/// The last note that was on one of the original strings.
#[derive(Clone, Copy)]
struct Held {
    /// Where it is now.
    slot: usize,
    fret: i32,
    id: usize,
    rings: bool,
}

impl Output for Writer<'_> {
    /// TabIt has no key signatures.
    fn mirror_key_signatures(&mut self, _: &[KeySig], _: u8) {}

    fn write_voice(&mut self, voice: &Voice, plans: &[BeatPlan]) {
        let Some(first) = voice.beats.first() else { return };
        let (slots, width) = (self.file.slots, self.file.width());
        let strings = self.file.grids[first.track].strings;
        let slot_of: Vec<usize> = (0..strings).map(|s| self.file.slot(strings, s)).collect();
        let grid = &mut self.file.grids[first.track];

        // By original slot.
        let mut held: Vec<Option<Held>> = vec![None; slots];
        // Id of the last note on each new slot.
        let mut sounding: Vec<Option<usize>> = vec![None; slots];
        let mut next_id = 0;
        let mut beats = voice.beats.iter().zip(plans).peekable();
        for (space, cells) in grid.cells.chunks_mut(width).enumerate() {
            let (cells, _) = cells.split_at_mut(2 * slots);
            let old = cells.to_vec();
            if old.iter().all(|&c| c == 0) {
                continue;
            }
            for &slot in &slot_of {
                (cells[slot], cells[slots + slot]) = (0, 0);
            }

            let mut started = Vec::new();
            if let Some((beat, plan)) = beats.next_if(|(b, _)| b.flags_off == space * width) {
                for (n, planned) in beat.notes.iter().zip(&plan.notes) {
                    let (from, to) = (slot_of[n.string], slot_of[planned.placed.string]);
                    let before = held[from].filter(|h| h.slot == to && sounding[to] == Some(h.id));
                    cells[to] = match n.kind {
                        NoteKind::Dead => MUTED,
                        _ => FRET + planned.placed.fret as u8,
                    };
                    cells[slots + to] = effect(old[slots + from], n, planned, before);
                    next_id += 1;
                    let rings = n.kind != NoteKind::Dead;
                    started.push((
                        from,
                        Held { slot: to, fret: planned.placed.fret, id: next_id, rings },
                    ));
                }
            }

            // A note lasts until something else happens on its string. Now
            // that the next one may be on another string, it has to be stopped.
            for &from in &slot_of {
                if old[from] == 0 {
                    continue;
                }
                match held[from].take() {
                    Some(h) if sounding[h.slot] == Some(h.id) => {
                        let needed = !grid.notes_cut_each_other || started.is_empty();
                        if cells[h.slot] == 0 && h.rings && needed {
                            cells[h.slot] = STOPPED;
                        }
                        sounding[h.slot] = None;
                    }
                    _ if old[from] == STOPPED && sounding[from].is_none() && cells[from] == 0 => {
                        cells[from] = STOPPED;
                    }
                    _ => {}
                }
            }
            // Where any event ends all notes, even one on an idle string does.
            let stop = slot_of.iter().find(|&&s| old[s] == STOPPED);
            if let (true, true, Some(&s)) = (grid.notes_cut_each_other, started.is_empty(), stop) {
                if slot_of.iter().all(|&s| cells[s] == 0) {
                    cells[s] = STOPPED;
                }
            }
            for (from, h) in started {
                sounding[h.slot] = Some(h.id);
                held[from] = Some(h);
            }

            // Effects without a note of their own follow the one that sounds.
            for &from in &slot_of {
                let effect = old[slots + from];
                if effect == 0 || old[from] >= FRET || old[from] == MUTED {
                    continue;
                }
                let to = match held[from] {
                    Some(h) if sounding[h.slot] == Some(h.id) => h.slot,
                    _ => from,
                };
                if cells[slots + to] == 0 && cells[to] < FRET && cells[to] != MUTED {
                    cells[slots + to] = flip(effect);
                }
            }
        }
    }

    fn finish(self: Box<Self>) -> Vec<u8> {
        self.file.write()
    }
}

/// The opposite direction.
fn flip(effect: u8) -> u8 {
    match effect {
        b'/' => b'\\',
        b'\\' => b'/',
        b'h' => b'p',
        b'p' => b'h',
        other => other,
    }
}

/// The effect for a note at its new place. `before` is the note that leads to
/// it, if that is still on the same string.
fn effect(old: u8, n: &Note, planned: &PlannedNote, before: Option<Held>) -> u8 {
    let fret = planned.placed.fret;
    let up = before.filter(|h| h.rings && h.fret != fret).map(|h| fret > h.fret);
    match (old, up) {
        (b'h' | b'p', Some(up)) => if up { b'h' } else { b'p' },
        (b'/' | b'\\', Some(up)) => if up { b'/' } else { b'\\' },
        // A bend to a lower pitch can only be the release of an earlier one.
        (b'b' | b'r', Some(up)) => if up { b'b' } else { b'r' },
        // Harmonics look all the same, so a fretted one must not be where it
        // would be taken for a natural one.
        (b'<', _) => {
            let natural = matches!(n.harmonic, Some(Harmonic::Natural { .. }));
            let keeps_natural = natural && planned.placed.natural;
            if keeps_natural || !NODES.contains(&fret) || fret == 12 { b'<' } else { 0 }
        }
        _ => flip(old),
    }
}
