//! Writes transformed notes into a copy of a Guitar Pro file.

use std::ops::Range;

use super::fingering::{BeatPlan, PlannedNote};
use super::voice::{Voice, BEND_SEMITONE};
use super::Output;
use crate::harmony::mirror_key_signature;
use crate::song::{Harmonic, KeySig, Note, NoteKind, Version};

struct Edit {
    range: Range<usize>,
    bytes: Vec<u8>,
}

/// A new file, as a set of changes to the original bytes.
pub(super) struct Edits<'a> {
    data: &'a [u8],
    edits: Vec<Edit>,
}

impl<'a> Edits<'a> {
    pub(super) fn new(data: &'a [u8]) -> Self {
        Edits { data, edits: Vec::new() }
    }

    pub(super) fn add(&mut self, range: Range<usize>, bytes: Vec<u8>) {
        self.edits.push(Edit { range, bytes });
    }

    /// The original file with all edits applied.
    pub(super) fn finish(mut self) -> Vec<u8> {
        self.edits.sort_by_key(|e| e.range.start);
        let mut out = Vec::with_capacity(self.data.len() + 1024);
        let mut pos = 0;
        for e in &self.edits {
            debug_assert!(e.range.start >= pos, "overlapping edits");
            out.extend_from_slice(&self.data[pos..e.range.start]);
            out.extend_from_slice(&e.bytes);
            pos = e.range.end;
        }
        out.extend_from_slice(&self.data[pos..]);
        out
    }
}

pub(super) struct Writer<'a> {
    data: &'a [u8],
    version: Version,
    edits: Edits<'a>,
}

impl Output for Writer<'_> {
    fn mirror_key_signatures(&mut self, key_sigs: &[KeySig], tonic: u8) {
        for k in key_sigs {
            let (acc, minor) = mirror_key_signature(k.accidentals, k.minor, tonic);
            let bytes = if k.wide { acc.to_le_bytes().to_vec() } else { vec![acc as i8 as u8] };
            self.edit(k.off..k.off + bytes.len(), bytes);
            if let Some(off) = k.mode_off {
                self.edit(off..off + 1, vec![minor as u8]);
            }
        }
    }

    fn write_voice(&mut self, voice: &Voice, plans: &[BeatPlan]) {
        for (bi, (beat, plan)) in voice.beats.iter().zip(plans).enumerate() {
            if let Some(chord) = &beat.chord {
                // The diagram shows the old chord; drop it.
                self.edit(chord.clone(), Vec::new());
                let flags = self.data[beat.flags_off] & !0x02;
                self.edit(beat.flags_off..beat.flags_off + 1, vec![flags]);
            }
            if plan.notes.is_empty() {
                continue;
            }
            if let (true, Some(off)) = (plan.to_artificial, beat.beat_harmonic_off) {
                let byte = if self.version.is_gtp() { 9 } else { self.data[off] & !0x04 | 0x08 };
                self.edit(off..off + 1, vec![byte]);
            }
            let bytes = self.notes(voice, bi, &plan.notes);
            self.edit(beat.notes_span.clone(), bytes);
        }
    }

    fn finish(self: Box<Self>) -> Vec<u8> {
        self.edits.finish()
    }
}

impl<'a> Writer<'a> {
    pub(super) fn new(data: &'a [u8], version: Version) -> Self {
        Writer { data, version, edits: Edits::new(data) }
    }

    fn edit(&mut self, range: Range<usize>, bytes: Vec<u8>) {
        self.edits.add(range, bytes);
    }

    /// The string bit mask(s) and all notes of a beat.
    fn notes(&self, voice: &Voice, bi: usize, notes: &[PlannedNote]) -> Vec<u8> {
        let (data, version) = (self.data, self.version);
        let beat = voice.beats[bi];
        let strings = voice.neck.open.len();
        let mut order: Vec<usize> = (0..notes.len()).collect();
        order.sort_by_key(|&i| notes[i].placed.string);

        let mut out = Vec::new();
        if version.is_gtp() {
            let mask = |wanted: &dyn Fn(&Note) -> bool| {
                order
                    .iter()
                    .filter(|&&i| wanted(&beat.notes[i]))
                    .fold(0u8, |m, &i| m | 1 << (strings - 1 - notes[i].placed.string))
            };
            out.push(mask(&|n| n.gtp_has_note));
            out.push(mask(&|n| n.gtp_has_effect));
            if version == Version::Gp2 {
                out.push(mask(&|n| n.gtp_has_grace));
            }
        } else {
            let known = (0..strings).fold(0u8, |m, s| m | 0x40 >> s);
            let mask = order.iter().fold(0u8, |m, &i| m | 0x40 >> notes[i].placed.string);
            out.push(data[beat.notes_span.start] & !known | mask);
        }
        for i in order {
            self.note(voice, bi, i, &notes[i], &mut out);
        }
        out
    }

    fn note(&self, voice: &Voice, bi: usize, ni: usize, planned: &PlannedNote, out: &mut Vec<u8>) {
        let (data, version) = (self.data, self.version);
        let p = planned.placed;
        let n = &voice.beats[bi].notes[ni];
        let bend = voice.bend[bi][ni];
        // (offset, number of bytes replaced, replacement)
        let mut patches: Vec<(usize, usize, Vec<u8>)> = Vec::new();
        let mut flags = data.get(n.flags_off).copied().unwrap_or(0);
        if let Some(off) = n.fingering_off {
            // Fingerings no longer match the new positions.
            flags &= !0x80;
            patches.push((off, 2, vec![]));
        }
        let held_bend = voice.held_bend[bi][ni];
        if held_bend > 0 {
            let mut bend = vec![4]; // pre-bend
            bend.extend(held_bend.to_le_bytes());
            bend.extend(2i32.to_le_bytes());
            for position in [0i32, 60] {
                bend.extend(position.to_le_bytes());
                bend.extend(held_bend.to_le_bytes());
                bend.push(0);
            }
            let flag_bytes = if version == Version::Gp3 { 1 } else { 2 };
            if let Some(off) = n.effects_off {
                patches.push((off, 1, vec![data[off] | 0x01]));
                patches.push((off + flag_bytes, 0, bend));
            } else {
                flags |= 0x08;
                let mut effects = vec![0; flag_bytes];
                effects[0] = 0x01;
                effects.extend(bend);
                patches.push((n.body.end, 0, effects));
            }
        }
        if !version.is_gtp() {
            patches.push((n.flags_off, 1, vec![flags]));
        }
        if matches!(n.kind, NoteKind::Normal | NoteKind::Tied) {
            // Notes tied to a dead note have no fret to speak of.
            if (0..100).contains(&p.fret) {
                patches.push((n.fret_off, 1, vec![p.fret as u8]));
            }
            if let (Some(kind), Some(off)) = (planned.restrike, n.type_off) {
                patches.push((off, 1, vec![if kind == NoteKind::Dead { 3 } else { 1 }]));
            }
            for stored in [n.grace, n.trill].into_iter().flatten() {
                let other = voice.neck.fold(p.fret + bend + n.fret - stored.fret);
                patches.push((stored.off, 1, vec![other as u8]));
            }
            if let (Some(b), true) = (&n.bend, bend > 0) {
                let flip = |v: i32| bend * BEND_SEMITONE - v;
                let kind = match b.kind {
                    1 => 5, // bend <-> pre-bend and release
                    5 => 1,
                    k => k,
                };
                patches.push((b.type_off, 1, vec![kind]));
                let max = b.points.iter().map(|q| flip(q.1)).max().unwrap_or(0);
                patches.push((b.value_off, 4, max.to_le_bytes().to_vec()));
                for &(off, v) in &b.points {
                    patches.push((off, 4, flip(v).to_le_bytes().to_vec()));
                }
            }
            match n.harmonic {
                Some(Harmonic::Natural { type_off: Some(off) }) if !p.natural => {
                    // No natural harmonic has this pitch here; fret it instead.
                    let bytes = if version.is_gp5() { vec![3, p.fret as u8 + 12] } else { vec![22] };
                    patches.push((off, 1, bytes));
                }
                Some(Harmonic::Tapped { fret_off, fret }) => {
                    let fret = p.fret + fret - n.fret;
                    patches.push((fret_off, 1, vec![fret as u8]));
                }
                Some(Harmonic::Artificial { pitch_off, pitch }) => {
                    let interval = pitch - voice.pitch[bi][ni];
                    let pc = (voice.neck.open[p.string] + p.fret + interval).rem_euclid(12);
                    // Stored as a natural note plus an accidental.
                    let sharp = matches!(pc, 1 | 3 | 6 | 8 | 10);
                    let letter = pc as u8 - sharp as u8;
                    patches.push((pitch_off, 2, vec![letter, sharp as u8]));
                }
                _ => {}
            }
        }
        if let Some(off) = n.slide_off {
            patches.push((off, 1, vec![flip_slide(data[off], version)]));
        }

        patches.sort_by_key(|q| q.0);
        let mut pos = n.body.start;
        for (off, len, bytes) in patches {
            out.extend_from_slice(&data[pos..off]);
            out.extend_from_slice(&bytes);
            pos = off + len;
        }
        out.extend_from_slice(&data[pos..n.body.end]);
    }
}

/// Slides into or out of nowhere change direction; slides between two notes
/// follow the notes by themselves.
fn flip_slide(byte: u8, version: Version) -> u8 {
    if version.is_gp5() {
        let swap = |a: u8, b: u8| {
            (if byte & a != 0 { b } else { 0 }) | (if byte & b != 0 { a } else { 0 })
        };
        byte & 0xC3 | swap(0x04, 0x08) | swap(0x10, 0x20)
    } else {
        match byte as i8 {
            3 => 4,
            4 => 3,
            -1 => -2i8 as u8,
            -2 => -1i8 as u8,
            _ => byte,
        }
    }
}
