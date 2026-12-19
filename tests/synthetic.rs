//! Small files built by hand, byte by byte.

use negative_harm::parser::{NoteKind, Version};
use negative_harm::{detect_key, harmonize, parse, Register, Reharm, Song, Transform};

const IN_C: Reharm = Reharm::Negative { tonic: 0 };
const GUITAR: [i32; 6] = [64, 59, 55, 50, 45, 40];

#[derive(Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn raw(&mut self, b: &[u8]) -> &mut Self {
        self.0.extend_from_slice(b);
        self
    }
    fn int(&mut self, v: i32) -> &mut Self {
        self.raw(&v.to_le_bytes())
    }
    fn zeros(&mut self, n: usize) -> &mut Self {
        self.raw(&vec![0; n])
    }
    fn fixed_text(&mut self, text: &str, size: usize) -> &mut Self {
        self.raw(&[text.len() as u8]).raw(text.as_bytes()).zeros(size - text.len())
    }
}

/// One measure: a guitar track (track 1) and the same notes as track 8, which
/// is always percussion in these versions.
fn gtp(version: &str, beat: &[u8], beats: u8) -> Vec<u8> {
    let mut b = Bytes::default();
    b.fixed_text(version, 30);
    for text in ["Song", "Author", "Info"] {
        b.raw(&[text.len() as u8 + 1]).fixed_text(text, text.len());
    }
    b.int(120).int(0).int(0);
    for _ in 0..8 {
        b.int(6);
        for s in GUITAR {
            b.int(s);
        }
    }
    b.int(1);
    for _ in 0..8 {
        b.int(24).int(24).raw(&[2]).fixed_text("T", 1).zeros(1 + 16).int(0);
    }
    b.zeros(10).raw(&[4, 4]).zeros(6);
    for t in 0..8 {
        b.raw(&[0, 0, if t == 0 || t == 7 { beats } else { 0 }]).zeros(9);
    }
    b.zeros(2).raw(&[0]);
    b.raw(beat).raw(beat);
    b.0
}

fn pitch_classes(song: &Song, track: usize) -> Vec<Vec<i32>> {
    song.beats
        .iter()
        .filter(|b| b.track == track)
        .map(|b| {
            let mut v: Vec<i32> = b
                .notes
                .iter()
                .filter(|n| n.kind != NoteKind::Dead)
                .map(|n| (song.tracks[track].tuning[n.string] + n.fret) % 12)
                .collect();
            v.sort();
            v
        })
        .collect()
}

#[test]
fn guitar_pro_2() {
    let mut beat = Bytes::default();
    // Open C major chord: x32010, with an effect on the top string and a
    // grace note (D) on the second.
    beat.zeros(4).raw(&[0, 0, 0]);
    beat.raw(&[0b111110, 0b100000, 0b010000]); // strings, effects, graces
    beat.raw(&[0, 6, 1]); // E, dynamic, hammer-on
    beat.raw(&[1, 6]).raw(&[3, 6, 1]); // C with grace note D
    beat.raw(&[0, 6]).raw(&[2, 6]).raw(&[3, 6]); // G E C
    beat.zeros(4).raw(&[0, 0x40, 0]); // tied repeat of the beat
    let data = gtp("FICHIER GUITAR PRO v2.21", &beat.0, 2);

    let song = parse(&data).unwrap();
    assert_eq!((song.version, song.trailing), (Version::Gp2, 0));
    assert_eq!(pitch_classes(&song, 0), [vec![0, 0, 4, 4, 7], vec![]]);

    let out = parse(&harmonize(&data, &song, IN_C, Register::Follow)).unwrap();
    assert_eq!(out.trailing, 0);
    // C major becomes C minor.
    assert_eq!(pitch_classes(&out, 0), [vec![0, 3, 3, 7, 7], vec![]]);
    assert_eq!(pitch_classes(&out, 7), pitch_classes(&song, 7));
    assert_eq!(out.key_sigs[0].accidentals, -3);
    let notes = &out.beats[0].notes;
    assert_eq!(notes.iter().filter(|n| n.gtp_has_effect).count(), 1);
    let graced: Vec<_> = notes.iter().filter(|n| n.gtp_has_grace).collect();
    assert_eq!(graced.len(), 1);
    let new = harmonize(&data, &song, IN_C, Register::Follow);
    let grace = new[graced[0].grace_fret_off.unwrap()] as i32;
    assert_eq!((GUITAR[graced[0].string] + grace) % 12, 5); // D -> F
}

#[test]
fn guitar_pro_1() {
    let mut beat = Bytes::default();
    beat.zeros(4).raw(&[0, 0, 0b000001, 0]).raw(&[3]); // low G
    let data = gtp("FICHIER GUITARE PRO v1.04", &beat.0, 1);
    let song = parse(&data).unwrap();
    assert_eq!((song.version, song.trailing), (Version::Gp1(4), 0));
    let out = harmonize(&data, &song, IN_C, Register::Follow);
    let out = parse(&out).unwrap();
    assert_eq!(pitch_classes(&out, 0), [vec![0]]);
    assert_eq!(pitch_classes(&out, 7), [vec![7]]);
}

/// A GP4 file with a guitar and a drum track holding the same beats.
fn gp4(beats: &[Vec<u8>]) -> Vec<u8> {
    let mut b = Bytes::default();
    b.fixed_text("FICHIER GUITAR PRO v4.06", 30);
    for _ in 0..8 {
        b.int(1).raw(&[0]);
    }
    b.int(0).raw(&[0]).int(0);
    for _ in 0..5 {
        b.int(1).int(0);
    }
    b.int(120).int(0).raw(&[0]);
    for _ in 0..64 {
        b.int(24).zeros(8);
    }
    b.int(1).int(2);
    b.raw(&[0x43, 4, 4, 0, 0]);
    for drums in [false, true] {
        b.raw(&[drums as u8]).fixed_text(if drums { "Drums" } else { "Guitar" }, 40).int(6);
        for s in GUITAR {
            b.int(s);
        }
        b.int(0).int(1).int(if drums { 10 } else { 1 }).int(2).int(24).int(0).zeros(4);
    }
    for _ in 0..2 {
        b.int(beats.len() as i32);
        for beat in beats {
            b.raw(beat);
        }
    }
    b.0
}

fn simple_beat(string: usize, kind: u8, fret: u8) -> Vec<u8> {
    vec![0, 0, 0x40 >> string, 0x20, kind, fret]
}

#[test]
fn bends_are_inverted_and_held_through_ties() {
    // E bent up to F# and let back down, then tied.
    let mut bent = Bytes(vec![0, 0, 0x10, 0x28, 1, 9, 1, 0, 2]);
    bent.int(100).int(3);
    for (pos, value) in [(0, 0), (30, 100), (60, 0)] {
        bent.int(pos).int(value).raw(&[0]);
    }
    let data = gp4(&[bent.0, simple_beat(2, 2, 0)]);
    let song = parse(&data).unwrap();
    assert_eq!(song.trailing, 0);
    let new = harmonize(&data, &song, IN_C, Register::Follow);
    let out = parse(&new).unwrap();
    assert_eq!(out.trailing, 0);
    let notes: Vec<_> =
        out.beats.iter().filter(|b| b.track == 0).map(|b| b.notes[0].clone()).collect();
    // Fretted at Db, pre-bent to Eb, released to Db, bent back to Eb, held.
    assert_eq!((GUITAR[notes[0].string] + notes[0].fret) % 12, 1);
    let values = |i: usize| -> Vec<i32> {
        notes[i].bend.as_ref().unwrap().points.iter().map(|p| p.1).collect()
    };
    assert_eq!(values(0), [100, 0, 100]);
    assert_eq!(values(1), [100, 100]);
    assert_eq!(notes[1].kind, NoteKind::Tied);
    assert_eq!((notes[1].string, notes[1].fret), (notes[0].string, notes[0].fret));
}

#[test]
fn drum_bytes_are_untouched() {
    let beats: Vec<_> = [8, 10, 12, 13].iter().map(|&f| simple_beat(0, 1, f)).collect();
    let data = gp4(&beats);
    let song = parse(&data).unwrap();
    let out = harmonize(&data, &song, IN_C, Register::Strict);
    let drum_section = beats.concat().len() + 4;
    assert_eq!(out.len(), data.len());
    assert_eq!(out[out.len() - drum_section..], data[data.len() - drum_section..]);
    // C D E F -> G F Eb D, descending.
    let out = parse(&out).unwrap();
    let melody: Vec<i32> = out
        .beats
        .iter()
        .filter(|b| b.track == 0)
        .map(|b| GUITAR[b.notes[0].string] + b.notes[0].fret)
        .collect();
    assert_eq!(melody[0] % 12, 7);
    assert_eq!(melody.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>(), [-2, -2, -1]);
}

#[test]
fn key_detection_finds_c_major() {
    let scale = [8, 10, 12, 13, 15, 17, 19, 20, 12, 15, 8];
    let beats: Vec<_> = scale.iter().map(|&f| simple_beat(0, 1, f)).collect();
    let song = parse(&gp4(&beats)).unwrap();
    assert_eq!(detect_key(&song).to_string(), "C major");
}

#[test]
fn damaged_files_are_errors_not_crashes() {
    let data = gp4(&[simple_beat(0, 1, 5), simple_beat(1, 1, 6)]);
    for len in 0..data.len() {
        assert!(parse(&data[..len]).is_err(), "truncated to {len} bytes");
    }
    // Any single corrupted byte must be survivable.
    for i in 0..data.len() {
        let mut bad = data.clone();
        bad[i] ^= 0xFF;
        if let Ok(song) = parse(&bad) {
            harmonize(&bad, &song, IN_C, Register::Follow);
            let relative = Reharm::NeoRiemannian(Transform::Relative);
            harmonize(&bad, &song, relative, Register::Follow);
        }
    }
    assert!(parse(b"PK\x03\x04").unwrap_err().to_string().contains("Guitar Pro 6"));
}

/// A quarter-note strum; `None` strings are not played.
fn strum(frets: [Option<u8>; 6]) -> Vec<u8> {
    let mask = (0..6).filter(|&s| frets[s].is_some()).fold(0u8, |m, s| m | 0x40 >> s);
    let mut beat = vec![0, 0, mask];
    for fret in frets.into_iter().flatten() {
        beat.extend([0x20, 1, fret]);
    }
    beat
}

#[test]
fn neo_riemannian_follows_the_chords() {
    let c = strum([Some(0), Some(1), Some(0), Some(2), Some(3), None]);
    let am = strum([Some(0), Some(1), Some(2), Some(2), Some(0), None]);
    let data = gp4(&[c.clone(), c, am.clone(), am]);
    let song = parse(&data).unwrap();
    let cases = [
        (Transform::Parallel, [0, 3, 7], [1, 4, 9]),       // Cm, A
        (Transform::Relative, [0, 4, 9], [0, 4, 7]),       // Am, C
        (Transform::LeadingTone, [4, 7, 11], [0, 5, 9]),   // Em, F
        (Transform::Nebenverwandt, [0, 5, 8], [4, 8, 11]), // Fm, E
        (Transform::Slide, [1, 4, 8], [0, 3, 8]),          // C#m, Ab
        (Transform::HexatonicPole, [3, 8, 11], [1, 5, 8]), // Abm, Db
    ];
    for (transform, first, second) in cases {
        for register in [Register::Follow, Register::Strict] {
            let new = harmonize(&data, &song, Reharm::NeoRiemannian(transform), register);
            let out = parse(&new).unwrap();
            assert_eq!(out.trailing, 0);
            let mut chords = pitch_classes(&out, 0);
            chords.iter_mut().for_each(|c| c.dedup());
            assert_eq!(chords, [first, first, second, second], "{transform:?} {register:?}");
            assert_eq!(pitch_classes(&out, 1), pitch_classes(&song, 1));
            assert_eq!(out.key_sigs[0].accidentals, song.key_sigs[0].accidentals);
        }
    }
}
