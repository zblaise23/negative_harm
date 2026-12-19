//! Negative harmony: every pitch is mirrored around the axis halfway between
//! the tonic and its fifth. In C, that swaps C/G, D/F, E/Eb, A/Bb, B/Ab, F#/Db.
//!
//! The neo-Riemannian transformations offered here are mirrors as well, but
//! their axis depends on the current chord instead of the key.

use crate::chords::Triad;
use crate::song::{KeySig, NoteKind, Song};

pub const NOTE_NAMES: [&str; 12] = [
    "C", "C# / Db", "D", "D# / Eb", "E", "F", "F# / Gb", "G", "G# / Ab", "A", "A# / Bb", "B",
];

/// The sum of a pitch class and its mirror image, modulo 12.
pub fn mirror_sum(tonic: u8) -> i32 {
    (2 * tonic as i32 + 7).rem_euclid(12)
}

/// How to choose the axis that pitches are mirrored around.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reharm {
    /// One axis for the whole song.
    Negative { tonic: u8 },
    /// Every chord gets an axis that turns it into its image under the
    /// transformation; melodies are mirrored along with their chord.
    NeoRiemannian(Transform),
}

/// Neo-Riemannian transformations. Each turns major triads into minor ones and
/// back, and undoes itself when applied twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transform {
    Parallel,
    Relative,
    LeadingTone,
    Nebenverwandt,
    Slide,
    HexatonicPole,
}

impl Transform {
    pub const ALL: [Transform; 6] = [
        Transform::Parallel,
        Transform::Relative,
        Transform::LeadingTone,
        Transform::Nebenverwandt,
        Transform::Slide,
        Transform::HexatonicPole,
    ];

    pub fn letter(self) -> char {
        match self {
            Transform::Parallel => 'P',
            Transform::Relative => 'R',
            Transform::LeadingTone => 'L',
            Transform::Nebenverwandt => 'N',
            Transform::Slide => 'S',
            Transform::HexatonicPole => 'H',
        }
    }

    pub fn from_letter(letter: char) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.letter() == letter)
    }

    pub fn name(self) -> &'static str {
        match self {
            Transform::Parallel => "P - Parallel",
            Transform::Relative => "R - Relative",
            Transform::LeadingTone => "L - Leading-tone exchange",
            Transform::Nebenverwandt => "N - Nebenverwandt",
            Transform::Slide => "S - Slide",
            Transform::HexatonicPole => "H - Hexatonic pole",
        }
    }

    /// The chord that C major is exchanged with, as an example.
    pub fn image_of_c(self) -> &'static str {
        match self {
            Transform::Parallel => "Cm",
            Transform::Relative => "Am",
            Transform::LeadingTone => "Em",
            Transform::Nebenverwandt => "Fm",
            Transform::Slide => "C#m",
            Transform::HexatonicPole => "Abm",
        }
    }

    /// The sum of a pitch class and its mirror image while `chord` sounds.
    pub fn mirror_sum(self, chord: Triad) -> i32 {
        let (major, minor) = match self {
            Transform::Parallel => (7, 7),
            Transform::Relative => (4, 10),
            Transform::LeadingTone => (11, 3),
            Transform::Nebenverwandt => (0, 2),
            Transform::Slide => (8, 6),
            Transform::HexatonicPole => (3, 11),
        };
        (2 * chord.root as i32 + if chord.minor { minor } else { major }) % 12
    }
}

#[cfg(test)]
fn mirror_pitch_class(pitch: i32, tonic: u8) -> i32 {
    (mirror_sum(tonic) - pitch).rem_euclid(12)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub tonic: u8,
    pub minor: bool,
}

impl std::fmt::Display for Key {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mode = if self.minor { "minor" } else { "major" };
        write!(f, "{} {mode}", NOTE_NAMES[self.tonic as usize])
    }
}

/// Root of the major scale that has this many sharps (or flats if negative).
fn major_root(accidentals: i32) -> i32 {
    (accidentals * 7).rem_euclid(12)
}

/// The key signature that fits the mirrored notes, as (accidentals, minor).
pub fn mirror_key_signature(accidentals: i32, minor: bool, tonic: u8) -> (i32, bool) {
    // A major scale mirrors onto the major scale whose root is the image of
    // its third.
    let root = (mirror_sum(tonic) - major_root(accidentals) - 4).rem_euclid(12);
    let sharps = (root * 7).rem_euclid(12);
    (if sharps > 6 { sharps - 12 } else { sharps }, !minor)
}

/// Guitar Pro writes "no accidentals" when nobody set a key, so an all-zero
/// file only counts as C major / A minor if the music agrees.
pub fn key_signatures_meaningful(sigs: &[KeySig], tonic: u8) -> bool {
    sigs.iter().any(|k| k.accidentals != 0 || k.minor) || tonic == 0 || tonic == 9
}

/// Estimates the key with the Krumhansl-Schmuckler method, helped by the
/// file's own key signature if it has one.
pub fn detect_key(song: &Song) -> Key {
    const MAJOR: [f64; 12] =
        [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
    const MINOR: [f64; 12] =
        [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

    let mut weights = [0.0f64; 12];
    for beat in &song.beats {
        let track = &song.tracks[beat.track];
        if track.percussion {
            continue;
        }
        let pitches = beat
            .notes
            .iter()
            .filter(|n| n.kind == NoteKind::Normal)
            .map(|n| track.pitch(n));
        let mut lowest = i32::MAX;
        for p in pitches {
            weights[p.rem_euclid(12) as usize] += beat.duration;
            lowest = lowest.min(p);
        }
        // Bass notes say the most about the key.
        if lowest != i32::MAX {
            weights[lowest.rem_euclid(12) as usize] += beat.duration;
        }
    }

    let correlation = |profile: &[f64; 12], tonic: usize| {
        let mean_w = weights.iter().sum::<f64>() / 12.0;
        let mean_p = profile.iter().sum::<f64>() / 12.0;
        let (mut top, mut ww, mut pp) = (0.0, 0.0, 0.0);
        for i in 0..12 {
            let w = weights[(i + tonic) % 12] - mean_w;
            let p = profile[i] - mean_p;
            top += w * p;
            ww += w * w;
            pp += p * p;
        }
        if ww > 0.0 { top / (ww * pp).sqrt() } else { 0.0 }
    };

    // The per-measure signature is more specific than the one in the header.
    let sig = song
        .key_sigs
        .iter()
        .find(|k| k.mode_off.is_some())
        .or(song.key_sigs.first())
        .filter(|k| k.accidentals != 0 || k.minor);
    let mut best = (f64::MIN, Key { tonic: 0, minor: false });
    for tonic in 0..12u8 {
        for minor in [false, true] {
            if let Some(sig) = sig {
                let root = major_root(sig.accidentals);
                let expected = if minor { (root + 9) % 12 } else { root };
                if expected != tonic as i32 || (sig.minor && !minor) {
                    continue;
                }
            }
            let score = correlation(if minor { &MINOR } else { &MAJOR }, tonic as usize);
            if score > best.0 {
                best = (score, Key { tonic, minor });
            }
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c_major_table() {
        // C D E F G A B -> G F Eb D C Bb Ab
        let mapped: Vec<i32> =
            [0, 2, 4, 5, 7, 9, 11].iter().map(|&p| mirror_pitch_class(p, 0)).collect();
        assert_eq!(mapped, [7, 5, 3, 2, 0, 10, 8]);
    }

    #[test]
    fn dominant_seventh_becomes_minor_sixth() {
        // G7 in C -> Fm6 (F Ab C D)
        let mut mapped: Vec<i32> =
            [7, 11, 2, 5].iter().map(|&p| mirror_pitch_class(p, 0)).collect();
        mapped.sort();
        assert_eq!(mapped, [0, 2, 5, 8]);
    }

    #[test]
    fn mirroring_twice_restores() {
        for tonic in 0..12 {
            for p in 0..12 {
                assert_eq!(mirror_pitch_class(mirror_pitch_class(p, tonic), tonic), p);
            }
        }
    }

    #[test]
    fn neo_riemannian_triads() {
        let sorted = |mut notes: [i32; 3]| {
            notes.sort();
            notes
        };
        let apply = |t: Transform, chord: Triad| {
            let sum = t.mirror_sum(chord);
            let image = sorted(chord.pitch_classes().map(|p| (sum - p as i32).rem_euclid(12)));
            (0..12)
                .flat_map(|root| [false, true].map(|minor| Triad { root, minor }))
                .find(|c| sorted(c.pitch_classes().map(|p| p as i32)) == image)
                .expect("a triad")
        };
        let images = Transform::ALL.map(|t| apply(t, Triad { root: 0, minor: false }));
        assert!(images.iter().all(|i| i.minor));
        // Cm, Am, Em, Fm, C#m, Abm
        assert_eq!(images.map(|i| i.root), [0, 9, 4, 5, 1, 8]);
        for t in Transform::ALL {
            for root in 0..12 {
                for minor in [false, true] {
                    let chord = Triad { root, minor };
                    assert_eq!(apply(t, apply(t, chord)), chord, "{t:?}");
                }
            }
        }
    }

    #[test]
    fn natural_harmonics_count_as_they_sound() {
        use crate::song::{Beat, Harmonic, Note, Track, Version};
        let note = |fret, harmonic| {
            let mut n = Note::new(0, 0);
            (n.kind, n.fret, n.harmonic) = (NoteKind::Normal, fret, harmonic);
            n
        };
        let key = |notes: Vec<Note>| {
            let beat = |n| Beat {
                track: 0,
                voice: 0,
                measure: 0,
                start: 0.0,
                duration: 1.0,
                flags_off: 0,
                chord: None,
                beat_harmonic_off: None,
                notes_span: 0..0,
                notes: vec![n],
            };
            let tuning = vec![64];
            let name = String::new();
            detect_key(&Song {
                version: Version::Gp510,
                title: String::new(),
                artist: String::new(),
                tracks: vec![Track { name, tuning, frets: 24, capo: 0, percussion: false }],
                key_sigs: vec![],
                beats: notes.into_iter().map(beat).collect(),
                trailing: 0,
            })
        };
        // The harmonic at the fifth fret is an E, two octaves above the string.
        let natural = Some(Harmonic::Natural { type_off: None });
        assert_eq!(key(vec![note(5, natural)]), key(vec![note(24, None)]));
        assert_ne!(key(vec![note(5, natural)]), key(vec![note(5, None)]));
    }

    #[test]
    fn key_signatures() {
        assert_eq!(mirror_key_signature(0, false, 0), (-3, true)); // C major -> C minor
        assert_eq!(mirror_key_signature(0, true, 9), (3, false)); // A minor -> A major
        assert_eq!(mirror_key_signature(1, false, 7), (-2, true)); // G major -> G minor
        for tonic in 0..12 {
            for acc in -5..=6 {
                let (a, m) = mirror_key_signature(acc, false, tonic);
                assert_eq!(mirror_key_signature(a, m, tonic), (acc, false));
            }
        }
    }
}
