//! Rewrites a parsed song: mirrors the pitches, finds playable positions for
//! them, and produces the new file as a set of edits to the original bytes.

use std::collections::HashMap;
use std::ops::Range;

use crate::chords::ChordMap;
use crate::harmony::{key_signatures_meaningful, mirror_key_signature, mirror_sum, Reharm};
use crate::parser::{Beat, Harmonic, Note, NoteKind, Song, Track, Version};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Register {
    /// Move the mirror by octaves between phrases so each part stays near its
    /// original register.
    Follow,
    /// One fixed mirror axis per track, or per chord if the axis follows the
    /// chords.
    Strict,
}

struct Edit {
    range: Range<usize>,
    bytes: Vec<u8>,
}

/// A tie whose previous note is further back than this is a leftover.
const MAX_TIE_MEASURES: usize = 3;

/// Bend units (as stored in the file) per semitone.
const BEND_SEMITONE: i32 = 50;

pub fn harmonize(data: &[u8], song: &Song, reharm: Reharm, register: Register) -> Vec<u8> {
    let mut edits = Vec::new();
    let axis: Box<dyn Fn(&Beat) -> i32> = match reharm {
        Reharm::Negative { tonic } => {
            if key_signatures_meaningful(&song.key_sigs, tonic) {
                mirror_key_signatures(song, tonic, &mut edits);
            }
            Box::new(move |_| mirror_sum(tonic))
        }
        // The axis moves with the chords, so there is no single new key.
        Reharm::NeoRiemannian(transform) => {
            let chords = ChordMap::new(song);
            Box::new(move |beat| transform.mirror_sum(chords.at(beat)))
        }
    };

    // Beats are stored measure by measure; regroup them into continuous voices.
    let mut voices = vec![[Vec::new(), Vec::new()]; song.tracks.len()];
    for beat in &song.beats {
        voices[beat.track][beat.voice].push(beat);
    }
    for (track, voices) in song.tracks.iter().zip(&voices) {
        if track.percussion || track.tuning.is_empty() {
            continue;
        }
        let neck = Neck::new(track, voices);
        let mut busy = Busy::new();
        for beats in voices {
            let voice = Voice::new(&neck, beats);
            let axes: Vec<i32> = beats.iter().map(|b| axis(b)).collect();
            let sums = voice.choose_mirrors(&axes, register);
            voice.rewrite(data, song.version, &sums, &mut busy, &mut edits);
        }
    }

    edits.sort_by_key(|e| e.range.start);
    let mut out = Vec::with_capacity(data.len() + 1024);
    let mut pos = 0;
    for e in &edits {
        debug_assert!(e.range.start >= pos, "overlapping edits");
        out.extend_from_slice(&data[pos..e.range.start]);
        out.extend_from_slice(&e.bytes);
        pos = e.range.end;
    }
    out.extend_from_slice(&data[pos..]);
    out
}

fn mirror_key_signatures(song: &Song, tonic: u8, edits: &mut Vec<Edit>) {
    for k in &song.key_sigs {
        let (acc, minor) = mirror_key_signature(k.accidentals, k.minor, tonic);
        let bytes = if k.wide { acc.to_le_bytes().to_vec() } else { vec![acc as i8 as u8] };
        edits.push(Edit { range: k.off..k.off + bytes.len(), bytes });
        if let Some(off) = k.mode_off {
            edits.push(Edit { range: off..off + 1, bytes: vec![minor as u8] });
        }
    }
}

/// Strings sounding in the first voice, per measure: (start, end, string).
type Busy = HashMap<usize, Vec<(f64, f64, usize)>>;

struct Neck {
    /// Sounding pitch of each open string, capo included.
    open: Vec<i32>,
    max_fret: i32,
}

impl Neck {
    fn new(track: &Track, voices: &[Vec<&Beat>; 2]) -> Self {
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

    fn pitch(&self, n: &Note) -> i32 {
        sounding_pitch(self.open[n.string], n)
    }

    /// Nearest fret on `string` giving the pitch or an octave of it, and how
    /// many octaves away that is.
    fn fret_for(&self, string: usize, pitch: i32) -> (i32, i32) {
        let want = pitch - self.open[string];
        let fret = self.fold(want);
        (fret, (fret - want).abs() / 12)
    }

    fn fold(&self, mut fret: i32) -> i32 {
        if fret < 0 {
            fret = fret.rem_euclid(12);
        }
        while fret > self.max_fret {
            fret -= 12;
        }
        fret
    }
}

/// Pitch of a note on a string tuned to `open`.
pub(crate) fn sounding_pitch(open: i32, n: &Note) -> i32 {
    match n.harmonic {
        Some(Harmonic::Natural { .. }) => open + natural_interval(n.fret),
        _ => open + n.fret,
    }
}

/// Natural harmonics used when re-fingering: (fret, semitones above open).
const NATURAL_NODES: [(i32, i32); 6] = [(12, 12), (7, 19), (5, 24), (4, 28), (19, 19), (9, 28)];

fn natural_interval(fret: i32) -> i32 {
    match fret {
        7 | 19 => 19,
        5 | 24 => 24,
        4 | 9 | 16 => 28,
        3 => 31,
        2 => 34,
        f => f,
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

#[derive(Debug, Clone, Copy)]
struct Placed {
    string: usize,
    fret: i32,
    /// For harmonics: whether a natural one is still used.
    natural: bool,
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

struct Voice<'a> {
    neck: &'a Neck,
    beats: &'a [&'a Beat],
    /// For every note: position of the next linked note (tie, hammer, slide)
    /// as (beat, note), and whether it is itself linked to an earlier one.
    next: Vec<Vec<Option<(usize, usize)>>>,
    linked: Vec<Vec<bool>>,
    /// Pitches with ties resolved to the note they continue.
    pitch: Vec<Vec<i32>>,
    /// Semitones of inverted bend, shared by all notes of a tie.
    bend: Vec<Vec<i32>>,
    /// Constant bend to add to notes that continue an inverted bend.
    held_bend: Vec<Vec<i32>>,
}

impl<'a> Voice<'a> {
    fn new(neck: &'a Neck, beats: &'a [&'a Beat]) -> Self {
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

    /// Picks the mirror axis for every beat. All candidates give the same note
    /// names and differ by octaves only. Changing it breaks the melodic
    /// contour, so that only happens when it pays off, preferably after rests.
    /// `axes` has the mirror sum of every beat, modulo 12. Where it changes, the
    /// contour breaks anyway and the octave can be chosen freely.
    fn choose_mirrors(&self, axes: &[i32], register: Register) -> Vec<i32> {
        const STATES: usize = 20;
        let lowest = *self.neck.open.iter().min().unwrap();
        let highest = *self.neck.open.iter().max().unwrap() + self.neck.max_fret;
        let sum_of = |bi: usize, state: usize| axes[bi] + 12 * state as i32;

        let mut total = [0.0f64; STATES];
        let mut back: Vec<[usize; STATES]> = Vec::with_capacity(self.beats.len());
        let mut after_rest = true;
        for (bi, beat) in self.beats.iter().enumerate() {
            let pitches: Vec<i32> = (0..beat.notes.len())
                .filter(|&i| matches!(beat.notes[i].kind, NoteKind::Normal | NoteKind::Tied))
                .map(|i| self.pitch[bi][i])
                .collect();
            let linked = self.linked[bi].iter().any(|&l| l);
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
        let mut sums = vec![0; self.beats.len()];
        for bi in (0..self.beats.len()).rev() {
            sums[bi] = sum_of(bi, state);
            state = back[bi][state];
        }
        sums
    }

    /// Fretted pitch that makes a note sound as the mirror image of itself.
    fn target(&self, data: &[u8], bi: usize, ni: usize, sum: i32) -> i32 {
        let n = &self.beats[bi].notes[ni];
        let mirrored = sum - self.pitch[bi][ni] - self.bend[bi][ni];
        let interval = match n.harmonic {
            Some(Harmonic::Fixed(i)) => i,
            Some(Harmonic::Tapped { fret_off }) => {
                natural_interval(data[fret_off] as i32 - n.fret)
            }
            Some(Harmonic::Artificial { pitch_off }) => {
                // Only these intervals exist as harmonics. Anything else is left
                // over from editing the fret later and isn't what sounds.
                let i = (artificial_pitch(data, pitch_off) - self.pitch[bi][ni]).rem_euclid(12);
                if matches!(i, 4 | 7 | 10) { i } else { 0 }
            }
            Some(Harmonic::Natural { .. }) | None => 0,
        };
        // It is the harmonic that gets heard, so that is what must be mirrored.
        // Harmonics keep their interval above the fretted note.
        let twice = (2 * interval).rem_euclid(12);
        mirrored - if twice > 6 { twice - 12 } else { twice }
    }

    fn rewrite(
        &self,
        data: &[u8],
        version: Version,
        sums: &[i32],
        busy: &mut Busy,
        edits: &mut Vec<Edit>,
    ) {
        let strings = self.neck.open.len();
        let mut origins: Vec<Option<Origin>> = vec![None; strings];
        // Id of the last note written on each new string.
        let mut on_string: Vec<Option<usize>> = vec![None; strings];
        let mut next_id = 0;
        let mut hand = 5.0;

        for (bi, beat) in self.beats.iter().enumerate() {
            if let Some(chord) = &beat.chord {
                // The diagram shows the old chord; drop it.
                edits.push(Edit { range: chord.clone(), bytes: Vec::new() });
                let flags = data[beat.flags_off] & !0x02;
                edits.push(Edit { range: beat.flags_off..beat.flags_off + 1, bytes: vec![flags] });
            }
            if beat.notes.is_empty() {
                continue;
            }

            let count = beat.notes.len();
            let mut result: Vec<Option<Placed>> = vec![None; count];
            // Ties that can't be kept become new notes of this type.
            let mut restrike: Vec<Option<u8>> = vec![None; count];
            let mut used = vec![false; strings];
            // Ties first: they must stay exactly where the note started.
            for (i, n) in beat.notes.iter().enumerate() {
                if n.kind != NoteKind::Tied {
                    continue;
                }
                if let (Some(o), true) = (origins[n.string], self.linked[bi][i]) {
                    if !used[o.placed.string] && on_string[o.placed.string] == Some(o.id) {
                        used[o.placed.string] = true;
                        result[i] = Some(o.placed);
                    } else {
                        restrike[i] = Some(if o.kind == NoteKind::Dead { 3 } else { 1 });
                    }
                } else {
                    // Tied to nothing. Left as it is, it could pick up an
                    // unrelated note on its new string.
                    restrike[i] = Some(1);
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
            let solve = |convert: bool, natural: bool| {
                let options: Vec<Vec<Placed>> = open
                    .iter()
                    .map(|&i| {
                        let held = origins[beat.notes[i].string].map(|o| o.placed.string);
                        self.candidates(
                            data, bi, i, sums, &used, &avoid, held, hand, convert, natural,
                        )
                    })
                    .collect();
                assign(&options, strings)
            };
            let mut to_artificial = result.iter().flatten().any(|p| !p.natural);
            let solution = if beat.beat_harmonic_off.is_some() {
                // One setting for the whole beat: all natural or none.
                let all_natural = if to_artificial { None } else { solve(false, true) };
                to_artificial = all_natural.is_none();
                all_natural.or_else(|| solve(true, false))
            } else {
                solve(true, true)
            }
            .expect("every pitch class exists on every string");
            for (&i, p) in open.iter().zip(solution) {
                result[i] = Some(p);
            }
            let placed: Vec<Placed> = result.into_iter().flatten().collect();

            if let (true, Some(off)) = (to_artificial, beat.beat_harmonic_off) {
                let byte = if version.is_gtp() { 9 } else { data[off] & !0x04 | 0x08 };
                edits.push(Edit { range: off..off + 1, bytes: vec![byte] });
            }
            edits.push(Edit {
                range: beat.notes_span.clone(),
                bytes: self.write_notes(data, version, bi, &placed, &restrike),
            });

            // Update what later beats need to know.
            let mut fretted = (0, 0.0);
            let mut updates = Vec::new();
            for (i, (n, p)) in beat.notes.iter().zip(&placed).enumerate() {
                let continues = n.kind == NoteKind::Tied && restrike[i].is_none();
                let id = match origins[n.string] {
                    Some(o) if continues => o.id,
                    _ => {
                        next_id += 1;
                        next_id
                    }
                };
                let kind = match origins[n.string] {
                    Some(o) if n.kind == NoteKind::Tied && self.linked[bi][i] => o.kind,
                    _ if n.kind == NoteKind::Tied => NoteKind::Normal,
                    _ => n.kind,
                };
                on_string[p.string] = Some(id);
                updates.push((
                    n.string,
                    Origin {
                        id,
                        kind,
                        tied_on: self.next[bi][i]
                            .is_some_and(|(b, j)| self.beats[b].notes[j].kind == NoteKind::Tied),
                        placed: *p,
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
        }
    }

    /// Every way to play one note, at most one per string and technique.
    #[allow(clippy::too_many_arguments)]
    fn candidates(
        &self,
        data: &[u8],
        bi: usize,
        ni: usize,
        sums: &[i32],
        used: &[bool],
        avoid: &[f64],
        held: Option<usize>,
        hand: f64,
        convert: bool,
        natural: bool,
    ) -> Vec<Placed> {
        let n = &self.beats[bi].notes[ni];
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
        let target = self.target(data, bi, ni, sums[bi]);
        let mut chain = Vec::new();
        let mut at = self.next[bi][ni];
        while let (Some((b, i)), true) = (at, chain.len() < 8) {
            chain.push(self.target(data, b, i, sums[b]));
            at = self.next[b][i];
        }

        let mut out = Vec::new();
        for s in free {
            let mut base = avoid[s];
            // Hammer-ons and slides only work along one string.
            if self.linked[bi][ni] && held.is_some_and(|h| h != s) {
                base += 35.0;
            }
            if is_natural && natural {
                for (fret, interval) in NATURAL_NODES {
                    let off = self.neck.open[s] + interval - target;
                    if off % 12 == 0 && fret <= self.neck.max_fret {
                        let cost = base
                            + 3.0 * (off.abs() / 12) as f64
                            + if matches!(fret, 12 | 7 | 5) { 0.0 } else { 3.0 };
                        out.push(Placed { string: s, fret, natural: true, cost });
                    }
                }
            }
            if is_natural && !convert {
                continue;
            }
            // An artificial harmonic sounds an octave above the fretted note.
            let wanted = if is_natural { target - 12 } else { target };
            let (fret, octaves) = self.neck.fret_for(s, wanted);
            let mut cost = base + 40.0 * octaves as f64 + 0.1 * fret as f64;
            if fret > 0 {
                cost += 0.5 * (fret as f64 - hand).abs();
            } else if self.bend[bi][ni] > 0 || n.bend.is_some() {
                cost += 30.0; // can't bend an open string
            }
            if is_natural {
                cost += 8.0;
            }
            let unreachable = chain
                .iter()
                .filter(|&&t| !(0..=self.neck.max_fret).contains(&(t - self.neck.open[s])))
                .count();
            cost += 15.0 * unreachable.min(3) as f64;
            for off in [n.grace_fret_off, n.trill_fret_off].into_iter().flatten() {
                let other = fret + self.bend[bi][ni] + n.fret - data[off] as i32;
                if !(0..=self.neck.max_fret).contains(&other) {
                    cost += 15.0;
                }
            }
            out.push(Placed { string: s, fret, natural: false, cost });
        }
        out
    }

    fn write_notes(
        &self,
        data: &[u8],
        version: Version,
        bi: usize,
        placed: &[Placed],
        restrike: &[Option<u8>],
    ) -> Vec<u8> {
        let beat = self.beats[bi];
        let strings = self.neck.open.len();
        let mut order: Vec<usize> = (0..placed.len()).collect();
        order.sort_by_key(|&i| placed[i].string);

        let mut out = Vec::new();
        if version.is_gtp() {
            let mask = |wanted: &dyn Fn(&Note) -> bool| {
                order
                    .iter()
                    .filter(|&&i| wanted(&beat.notes[i]))
                    .fold(0u8, |m, &i| m | 1 << (strings - 1 - placed[i].string))
            };
            out.push(mask(&|n| n.gtp_has_note));
            out.push(mask(&|n| n.gtp_has_effect));
            if version == Version::Gp2 {
                out.push(mask(&|n| n.gtp_has_grace));
            }
        } else {
            let known = (0..strings).fold(0u8, |m, s| m | 0x40 >> s);
            let mask = order.iter().fold(0u8, |m, &i| m | 0x40 >> placed[i].string);
            out.push(data[beat.notes_span.start] & !known | mask);
        }
        for i in order {
            self.write_note(data, version, bi, i, placed[i], restrike[i], &mut out);
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn write_note(
        &self,
        data: &[u8],
        version: Version,
        bi: usize,
        ni: usize,
        p: Placed,
        restrike: Option<u8>,
        out: &mut Vec<u8>,
    ) {
        let n = &self.beats[bi].notes[ni];
        let bend = self.bend[bi][ni];
        // (offset, number of bytes replaced, replacement)
        let mut patches: Vec<(usize, usize, Vec<u8>)> = Vec::new();
        let mut flags = data.get(n.flags_off).copied().unwrap_or(0);
        if let Some(off) = n.fingering_off {
            // Fingerings no longer match the new positions.
            flags &= !0x80;
            patches.push((off, 2, vec![]));
        }
        let held_bend = self.held_bend[bi][ni];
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
            if let (Some(kind), Some(off)) = (restrike, n.type_off) {
                patches.push((off, 1, vec![kind]));
            }
            for off in [n.grace_fret_off, n.trill_fret_off].into_iter().flatten() {
                let other = self.neck.fold(p.fret + bend + n.fret - data[off] as i32);
                patches.push((off, 1, vec![other as u8]));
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
                Some(Harmonic::Tapped { fret_off }) => {
                    let fret = p.fret + data[fret_off] as i32 - n.fret;
                    patches.push((fret_off, 1, vec![fret as u8]));
                }
                Some(Harmonic::Artificial { pitch_off }) => {
                    let interval = artificial_pitch(data, pitch_off) - self.pitch[bi][ni];
                    let pc = (self.neck.open[p.string] + p.fret + interval).rem_euclid(12);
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

/// Pitch class stored with a GP5 artificial harmonic.
fn artificial_pitch(data: &[u8], off: usize) -> i32 {
    data[off] as i32 + data[off + 1] as i8 as i32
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

/// Finds the cheapest way to put every note on a string of its own.
fn assign(options: &[Vec<Placed>], strings: usize) -> Option<Vec<Placed>> {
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
    let mut sorted = options.to_vec();
    for o in &mut sorted {
        o.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    }
    let mut search =
        Search { options: &sorted, chosen: Vec::new(), taken: vec![false; strings], best: None };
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
