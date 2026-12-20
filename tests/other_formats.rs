//! Small Power Tab and TabIt files built by hand, byte by byte.

use std::io::{Read, Write};

use negative_harm::song::{Harmonic, Note, NoteKind, Version};
use negative_harm::{harmonize, parse, to_gp5, Register, Reharm, Song, Transform};

const IN_C: Reharm = Reharm::Negative { tonic: 0 };

fn pitches(song: &Song, track: usize) -> Vec<Vec<i32>> {
    let beats = song.beats.iter().filter(|b| b.track == track);
    beats
        .map(|b| {
            let notes = b.notes.iter().filter(|n| n.kind != NoteKind::Dead);
            let mut v: Vec<i32> =
                notes.map(|n| song.tracks[track].pitch(n).rem_euclid(12)).collect();
            v.sort();
            v
        })
        .collect()
}

/// Damaged files may give errors or nonsense, but must not crash the app.
fn survives_damage(data: &[u8]) {
    for len in 0..data.len() {
        assert!(parse(&data[..len]).is_err(), "truncated to {len} bytes");
    }
    for i in 0..data.len() {
        for flip in [0xFF, 0x01, 0x80] {
            let mut bad = data.to_vec();
            bad[i] ^= flip;
            if let Ok(song) = parse(&bad) {
                harmonize(&bad, &song, IN_C, Register::Follow);
                let relative = Reharm::NeoRiemannian(Transform::Relative);
                harmonize(&bad, &song, relative, Register::Strict);
            }
        }
    }
}

// ---- TabIt ----

const MUTE: u8 = 0x11;
const STOP: u8 = 0x12;

/// Cells of one space: (string counted from the lowest, value, effect).
type Space<'a> = &'a [(usize, u8, u8)];

fn fret(n: u8) -> u8 {
    0x80 + n
}

fn runs(cells: &[u8]) -> Vec<u8> {
    let runs: Vec<u8> =
        cells.chunk_by(|a, b| a == b).flat_map(|r| r.chunks(0xFFFF)).flat_map(|r| {
            let n = (r.len() as u16).to_le_bytes();
            if r.len() < 256 { vec![n[0], r[0]] } else { vec![0, n[0], n[1], r[0]] }
        }).collect();
    let mut out = ((runs.len() / 2) as u16).to_le_bytes().to_vec();
    out.extend(runs);
    out
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(data).unwrap();
    z.finish().unwrap()
}

fn unzlib(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data).read_to_end(&mut out).unwrap();
    out
}

/// A guitar and a drum track with the same spaces, and bars of eight spaces.
fn tabit(version: u8, guitar: u8, spaces: &[Space]) -> Vec<u8> {
    let slots = if version >= 0x6b { 8 } else { 6 };
    let count = if version >= 0x6f { spaces.len() } else { 4000 };
    let mut cells = vec![0; count * (2 * slots + 4)];
    for (i, space) in spaces.iter().enumerate() {
        for &(string, value, effect) in *space {
            let slot = if slots == 8 { string } else { 5 - string };
            cells[i * (2 * slots + 4) + slot] = value;
            cells[i * (2 * slots + 4) + slots + slot] = effect;
        }
    }
    let mut info = Vec::new();
    if version >= 0x70 {
        for _ in 0..2 {
            info.extend((count as u32).to_le_bytes());
        }
    }
    info.extend([6, 6, guitar, 0, 0, 0, 96, 96]); // strings, programs, muted, volume
    if version >= 0x71 {
        info.extend([0; 6]);
    }
    if version >= 0x6e {
        info.extend([0; 8]); // transposition, bank, reverb, chorus
    }
    if version >= 0x6b {
        info.extend([64, 64, 24, 24]); // pan, highest note
    }
    if version >= 0x6a {
        info.extend([0, 0, 0xFF, 0xFF]); // display, channel
    }
    info.extend([0; 4]); // text
    info.extend(vec![0; 2 * slots]); // tuning
    info.extend([0, 1]); // drums
    for text in ["Song", "Artist", "", "", ""].iter().take(if version >= 0x6e { 5 } else { 3 }) {
        info.push(text.len() as u8);
        if version >= 0x6e {
            info.push(0);
        }
        info.extend(text.bytes());
    }

    let mut body = Vec::new();
    if version >= 0x70 {
        for bar in spaces.chunks(8) {
            body.extend((bar.len() as u32).to_le_bytes());
            body.extend([0, 0]);
        }
    } else {
        body.extend(runs(&(0..count).map(|s| (s % 8 == 7) as u8).collect::<Vec<_>>()));
    }
    for _ in 0..2 {
        body.extend(runs(&cells));
    }
    if version >= 0x71 {
        body.extend([0; 8]); // no effect changes
    }

    let mut out = b"TBT".to_vec();
    out.extend([version, 120, 2, 3, b'1', b'.', b'6', 0, 0x0b]);
    out.resize(64, 0);
    if version >= 0x70 {
        out[0x28] = spaces.len().div_ceil(8) as u8;
    } else if version == 0x6f {
        out[0x2a] = spaces.len() as u8;
    }
    if version >= 0x6e {
        let info = zlib(&info);
        out[0x30] = info.len() as u8;
        out.extend(info);
        out.extend(zlib(&body));
    } else {
        out.extend(info);
        out.extend(body);
    }
    out
}

/// Checks the sizes and checksums in the header.
fn check_header(data: &[u8]) {
    let int = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap());
    assert_eq!(int(0x34), crc32fast::hash(&data[64..]));
    assert_eq!(int(0x38), data.len() as u32);
    assert_eq!(int(0x3c), crc32fast::hash(&data[..0x3c]));
}

/// The string cells and effects of a track in a version 0x6f file, by space.
fn cells(data: &[u8], spaces: usize, track: usize) -> Vec<(Vec<u8>, Vec<u8>)> {
    let body = unzlib(&data[64 + data[0x30] as usize..]);
    let mut at = 0;
    let mut grid = Vec::new();
    for size in std::iter::once(spaces).chain([20 * spaces; 2]) {
        grid.clear();
        let end = at + 2 + 2 * u16::from_le_bytes([body[at], body[at + 1]]) as usize;
        at += 2;
        while at < end {
            let (n, skip) = match body[at] {
                0 => (u16::from_le_bytes([body[at + 1], body[at + 2]]) as usize, 3),
                n => (n as usize, 1),
            };
            grid.resize(grid.len() + n, body[at + skip]);
            at += skip + 1;
        }
        assert_eq!(grid.len(), size);
        if size == 20 * spaces && track == 0 {
            break;
        }
    }
    grid.chunks(20).map(|s| (s[..8].to_vec(), s[8..16].to_vec())).collect()
}

/// When each note of the guitar starts and ends, as TabIt plays it.
fn rings(data: &[u8], spaces: usize, cut_each_other: bool) -> Vec<(usize, usize)> {
    let mut on = [None; 8];
    let mut out = Vec::new();
    for (i, (strings, _)) in cells(data, spaces, 0).iter().enumerate() {
        let any = strings.iter().any(|&c| c != 0);
        for (s, &c) in strings.iter().enumerate() {
            if c != 0 || (cut_each_other && any) {
                out.extend(on[s].take().map(|start| (start, i)));
            }
            if c >= 0x80 {
                on[s] = Some(i);
            }
        }
    }
    out.extend(on.into_iter().flatten().map(|start| (start, spaces)));
    out.sort();
    out
}

#[test]
fn tabit_versions() {
    let c_major: Space =
        &[(1, fret(3), 0), (2, fret(2), 0), (3, fret(0), 0), (4, fret(1), 0), (5, fret(0), 0)];
    let spaces: Vec<Space> = vec![c_major, &[], &[], &[], &[(0, MUTE, 0)], &[], &[], &[], c_major];
    for version in [0x65, 0x66, 0x67, 0x68, 0x69, 0x6a, 0x6b, 0x6e, 0x6f, 0x70, 0x71, 0x72] {
        let data = tabit(version, 27, &spaces);
        let song = parse(&data).unwrap();
        assert_eq!((song.version, song.trailing), (Version::TabIt(version), 0));
        assert_eq!((song.title.as_str(), song.artist.as_str()), ("Song", "Artist"));
        assert_eq!(song.tracks[0].tuning, [64, 59, 55, 50, 45, 40]);
        assert_eq!(song.tracks.iter().map(|t| t.percussion).collect::<Vec<_>>(), [false, true]);
        assert_eq!(pitches(&song, 0), [vec![0, 0, 4, 4, 7], vec![], vec![0, 0, 4, 4, 7]]);
        let times: Vec<_> =
            song.beats[..3].iter().map(|b| (b.measure, b.start, b.duration)).collect();
        assert_eq!(times[..2], [(0, 0.0, 1.0), (0, 1.0, 1.0)], "{version:#x}");
        assert_eq!((times[2].0, times[2].1), (1, 0.0));

        let new = harmonize(&data, &song, IN_C, Register::Follow);
        if version >= 0x68 {
            check_header(&new);
        }
        let out = parse(&new).unwrap();
        assert_eq!(out.trailing, 0);
        assert_eq!(pitches(&out, 0), [vec![0, 3, 3, 7, 7], vec![], vec![0, 3, 3, 7, 7]]);
        assert_eq!(pitches(&out, 1), pitches(&song, 1));
        assert!(out.beats[1].notes.iter().any(|n| n.kind == NoteKind::Dead));
    }
}

#[test]
fn tabit_tuplets_shorten_spaces() {
    // Three spaces in the time of two.
    let note: Space = &[(5, fret(0), 0)];
    let plain = tabit(0x70, 27, &[note, note, note]);
    let info = 64 + plain[0x30] as usize;
    let mut body = unzlib(&plain[info..]);
    body[0] = 2;
    for _ in 0..2 {
        body.extend([6, 0, 1, 2, 1, 3, 1, 2, 1, 3, 1, 2, 1, 3]);
    }
    let mut data = plain[..info].to_vec();
    data[0x0b] |= 0x10;
    data.extend(zlib(&body));
    let song = parse(&data).unwrap();
    assert_eq!(song.trailing, 0);
    for (i, beat) in song.beats.iter().take(3).enumerate() {
        assert_eq!(beat.measure, 0);
        assert!((beat.start - i as f64 / 6.0).abs() < 1e-9);
        assert!((beat.duration - 1.0 / 6.0).abs() < 1e-9);
    }
    let out = parse(&harmonize(&data, &song, IN_C, Register::Follow)).unwrap();
    assert_eq!(out.trailing, 0);
    assert_eq!(pitches(&out, 0), [[3], [3], [3]]);
}

#[test]
fn tabit_notes_end_when_they_did() {
    // A scale on one string gets spread over several; the last note is stopped.
    let mut spaces: Vec<Vec<(usize, u8, u8)>> =
        [0, 1, 3, 5, 7, 8, 10, 12].iter().map(|&f| vec![(5, fret(f), 0)]).collect();
    spaces.extend([vec![], vec![(5, STOP, 0)], vec![], vec![]]);
    let spaces: Vec<Space> = spaces.iter().map(|s| &s[..]).collect();
    let data = tabit(0x6f, 27, &spaces);
    let song = parse(&data).unwrap();
    for register in [Register::Follow, Register::Strict] {
        let new = harmonize(&data, &song, IN_C, register);
        assert_eq!(rings(&new, 12, false), rings(&data, 12, false));
        assert_eq!(cells(&new, 12, 1), cells(&data, 12, 1));
    }

    // Where any event ends all notes, a stop on an idle string has to remain,
    // and no others are needed.
    let spaces: [Space; 4] = [&[(3, fret(3), 0)], &[(4, fret(3), 0)], &[(2, STOP, 0)], &[]];
    let data = tabit(0x6f, 27 | 0x80, &spaces);
    let song = parse(&data).unwrap();
    let new = harmonize(&data, &song, IN_C, Register::Follow);
    assert_eq!(rings(&data, 4, true), [(0, 1), (1, 2)]);
    assert_eq!(rings(&new, 4, true), rings(&data, 4, true));
    let stops = cells(&new, 4, 0).iter().flat_map(|s| s.0.clone()).filter(|&c| c == STOP).count();
    assert_eq!(stops, 1);
}

#[test]
fn tabit_effects_change_direction() {
    let effects = |marks: &[(u8, u8)]| -> Vec<u8> {
        let spaces: Vec<_> = marks.iter().map(|&(f, e)| vec![(4, fret(f), e)]).collect();
        let spaces: Vec<Space> = spaces.iter().map(|s| &s[..]).collect();
        let data = tabit(0x6f, 27, &spaces);
        let song = parse(&data).unwrap();
        let new = harmonize(&data, &song, IN_C, Register::Strict);
        cells(&new, spaces.len(), 0).iter().map(|s| *s.1.iter().max().unwrap()).collect()
    };
    assert_eq!(effects(&[(5, 0), (7, b'h'), (5, b'p')]), [0, b'p', b'h']);
    assert_eq!(effects(&[(5, 0), (7, b'/'), (5, b'\\')]), [0, b'\\', b'/']);
    assert_eq!(effects(&[(7, 0), (9, b'b'), (7, b'r')]), [0, b'r', b'b']);
    // A slide from nowhere, and effects without a direction.
    assert_eq!(effects(&[(7, b'/'), (9, b'~'), (7, b'{')]), [b'\\', b'~', b'{']);
}

#[test]
fn damaged_tabit_files() {
    let spaces: [Space; 3] = [&[(3, fret(3), 0)], &[(4, fret(3), b'h')], &[(2, STOP, 0)]];
    survives_damage(&tabit(0x72, 27, &spaces));
    // Damage what is inside, so that it gets past the decompression.
    let data = tabit(0x72, 27, &spaces);
    let body_start = 64 + data[0x30] as usize;
    let parts = [unzlib(&data[64..body_start]), unzlib(&data[body_start..])];
    for part in 0..2 {
        for i in 0..parts[part].len() {
            for flip in [0xFF, 0x01, 0x80] {
                let mut parts = parts.clone();
                parts[part][i] ^= flip;
                let mut bad = data[..64].to_vec();
                let info = zlib(&parts[0]);
                bad[0x30] = info.len() as u8;
                bad.extend(info);
                bad.extend(zlib(&parts[1]));
                if let Ok(song) = parse(&bad) {
                    harmonize(&bad, &song, IN_C, Register::Follow);
                }
            }
        }
    }
}

// ---- Power Tab ----

/// Writes objects with class tags, as MFC does.
#[derive(Default)]
struct Archive {
    out: Vec<u8>,
    classes: Vec<(&'static str, u16)>,
    objects: u16,
}

impl Archive {
    fn raw(&mut self, bytes: &[u8]) -> &mut Self {
        self.out.extend_from_slice(bytes);
        self
    }
    fn text(&mut self, text: &str) -> &mut Self {
        self.raw(&[text.len() as u8]).raw(text.as_bytes())
    }
    fn count(&mut self, n: usize) -> &mut Self {
        self.raw(&(n as u16).to_le_bytes())
    }
    fn object(&mut self, class: &'static str) -> &mut Self {
        if let Some(&(_, number)) = self.classes.iter().find(|c| c.0 == class) {
            self.raw(&(0x8000 | number).to_le_bytes());
        } else {
            self.objects += 1;
            self.classes.push((class, self.objects));
            self.raw(&[0xFF, 0xFF, 1, 0, class.len() as u8, 0]).raw(class.as_bytes());
        }
        self.objects += 1;
        self
    }
    fn barline(&mut self, position: u8, key: u8) -> &mut Self {
        self.raw(&[position, 0, key, 0, 0x80, 0x11, 0x1a, 4, 0x7F]).text("")
    }
    fn font(&mut self) -> &mut Self {
        self.text("Arial").raw(&[0; 15])
    }
}

#[derive(Clone)]
struct PtNote {
    string: u8,
    fret: u8,
    flags: u16,
    symbols: Vec<[u8; 4]>,
}

fn note(string: u8, fret: u8) -> PtNote {
    PtNote { string, fret, flags: 0, symbols: vec![] }
}

/// One system with a chord name over every position, a bar line before
/// position 4, and an empty bass score.
fn power_tab(version: u8, key: u8, positions: &[Vec<PtNote>]) -> Vec<u8> {
    let mut a = Archive::default();
    a.raw(b"ptab").raw(&[version, 0]);
    if version == 4 {
        a.raw(&[0, 0]).text("Song").text("Artist").raw(&[3, 1]);
        for _ in 0..7 {
            a.text("");
        }
    } else {
        a.text("Song").text("Artist").raw(&[0]).text("").raw(&[0]);
        a.text("").text("").text("").raw(&[0, 0, 1]).text("").text("");
    }
    for bass in [false, true] {
        a.count(1).object("CGuitar").raw(&[0]).text("Guitar").raw(&[24, 104, 64, 0, 0, 0, 0, 0]);
        a.text("Standard").raw(&[0, 6, 64, 59, 55, 50, 45, 40]);
        a.count(if bass { 0 } else { 2 });
        for _ in 0..if bass { 0 } else { 2 } {
            a.object("CChordDiagram").raw(&[0; 7]).raw(&[6, 0, 1, 0, 2, 3, 0]);
        }
        a.count(0); // floating texts
        a.count(1).object("CGuitarIn").raw(&[0, 0, 0, 0, 0, 1]);
        a.count(0).count(0).count(0);
        a.count(1).object("CSection").raw(&[0; 21]).barline(0, key);
        a.count(0); // directions
        let positions = if bass { &[] } else { positions };
        a.count(positions.len());
        for i in 0..positions.len() {
            a.object("CChordText").raw(&[i as u8, 0, 0, 0, 0, 0, 0]);
        }
        a.count(0); // rhythm slashes
        a.count(1).object("CStaff").raw(&[6, 9, 9, 0, 0]);
        a.count(positions.len());
        for (i, notes) in positions.iter().enumerate() {
            a.object("CPosition").raw(&[i as u8, 0, 0, 0, 0, 0, 4, 0]);
            a.count(notes.len());
            for n in notes {
                a.object("CLineData").raw(&[n.string << 5 | n.fret]);
                a.raw(&n.flags.to_le_bytes()).raw(&[n.symbols.len() as u8]);
                a.raw(&n.symbols.concat());
            }
        }
        a.count(0); // second voice
        a.count(1).object("CMusicBar").barline(4, key);
    }
    a.font().font().font().raw(&[0; 12]);
    a.out
}

fn c_major() -> Vec<PtNote> {
    vec![note(0, 0), note(1, 1), note(2, 0), note(3, 2), note(4, 3)]
}

#[test]
fn power_tab_chords() {
    for version in [3, 4] {
        // C major chords, with a melody after the bar line.
        let melody = [8, 10, 12, 13].map(|f| vec![note(0, f)]);
        let positions = [vec![c_major(); 4], melody.to_vec()].concat();
        let data = power_tab(version, 0x10, &positions);
        let song = parse(&data).unwrap();
        assert_eq!((song.version, song.trailing), (Version::PowerTab, 0));
        assert_eq!((song.title.as_str(), song.artist.as_str()), ("Song", "Artist"));
        let times: Vec<_> = song.beats.iter().map(|b| (b.measure, b.start)).collect();
        assert_eq!(times[3..6], [(0, 3.0), (1, 0.0), (1, 1.0)]);

        let new = harmonize(&data, &song, IN_C, Register::Follow);
        // Parsing again checks the class tags, which change with the chord
        // names and diagrams gone.
        let out = parse(&new).unwrap();
        assert_eq!(out.trailing, 0);
        let names = |d: &[u8]| d.windows(6).filter(|w| w == b"CChord").count();
        assert_eq!((names(&data), names(&new)), (2, 0));
        let new_pitches = pitches(&out, 0);
        assert_eq!(new_pitches[0], [0, 3, 3, 7, 7]);
        assert_eq!(new_pitches[4..], [[7], [5], [3], [2]]);
        assert!(out.beats.iter().all(|b| b.notes.is_sorted_by_key(|n| n.string)));
        // C major -> C minor, still shown.
        assert!(out.key_sigs.iter().all(|k| (k.accidentals, k.minor) == (-3, true)));
        assert_eq!(new[out.key_sigs[0].off], 0x10 | 0x40 | 10);
    }
}

#[test]
fn power_tab_key_signatures() {
    // (byte, accidentals, minor)
    for (key, accidentals, minor) in
        [(0x11, 1, false), (0x18, -1, false), (0x57, 7, true), (0x32, 0, false), (0x4E, -7, true)]
    {
        let song = parse(&power_tab(4, key, &[c_major()])).unwrap();
        assert_eq!((song.key_sigs[0].accidentals, song.key_sigs[0].minor), (accidentals, minor));
    }
}

/// The notes after harmonizing the given ones, one for each position.
fn transformed(notes: &[PtNote]) -> (Song, Vec<[Vec<[u8; 4]>; 1]>, Vec<u16>) {
    let positions: Vec<_> = notes.iter().map(|n| vec![n.clone()]).collect();
    let data = power_tab(4, 0, &positions);
    let song = parse(&data).unwrap();
    let new = harmonize(&data, &song, IN_C, Register::Strict);
    let out = parse(&new).unwrap();
    assert_eq!(out.trailing, 0);
    let bodies = out.beats.iter().map(|b| new[b.notes[0].body.clone()].to_vec());
    let (symbols, flags) = bodies
        .map(|b| {
            let symbols = b[4..].chunks(4).map(|s| s.try_into().unwrap()).collect();
            ([symbols], u16::from_le_bytes([b[1], b[2]]))
        })
        .unzip();
    (out, symbols, flags)
}

#[test]
fn power_tab_bends() {
    let bent = |kind: u8, pitches: u8, flags: u16| {
        PtNote { flags, symbols: vec![[pitches, 1, kind << 4, b'e']], ..note(1, 8) }
    };
    let tied = PtNote { flags: 1, ..note(1, 8) };
    let bends = |notes: &[PtNote]| -> Vec<Option<Vec<i32>>> {
        let (song, ..) = transformed(notes);
        // G bent up to A is D bent up to... Eb, released to F's mirror image.
        let bends = song.beats.iter().map(|b| {
            b.notes[0].bend.as_ref().map(|b| b.points.iter().map(|p| p.1).collect())
        });
        bends.collect()
    };
    // Up a tone: starts bent and is released.
    assert_eq!(bends(&[bent(0, 0x40, 0)]), [Some(vec![100, 0])]);
    // Held, then let go: released, then bent.
    assert_eq!(
        bends(&[bent(2, 0x40, 0), bent(6, 0x00, 1)]),
        [Some(vec![100, 0]), Some(vec![0, 100])]
    );
    // Up and down again on one note: the tied note does the second bend.
    assert_eq!(bends(&[bent(1, 0x40, 0), tied]), [Some(vec![100, 0]), Some(vec![0, 100])]);
    // A pre-bend that is released becomes a bend.
    assert_eq!(bends(&[bent(4, 0x40, 0)]), [Some(vec![0, 100])]);
    // Less than a semitone is only an inflection.
    assert_eq!(bends(&[bent(0, 0x10, 0)]), [Some(vec![0, 25])]);
}

#[test]
fn power_tab_connected_notes() {
    const HAMMER: u16 = 0x08;
    const PULL: u16 = 0x10;
    let (song, symbols, flags) = transformed(&[
        PtNote { flags: HAMMER, ..note(1, 5) },
        PtNote { flags: PULL, ..note(1, 7) },
        PtNote { symbols: vec![[2, 2, 0, b'd']], ..note(1, 5) }, // slide up two frets
        PtNote { symbols: vec![[0, 3, 1, b'd']], ..note(1, 7) }, // in from below, out downwards
        PtNote { flags: HAMMER | 0x20, ..note(1, 5) },           // from nowhere
    ]);
    assert_eq!(flags, [PULL, HAMMER, 0, 0, PULL | 0x20]);
    assert_eq!(symbols[2][0], [[-2i8 as u8, 2, 0, b'd']]);
    assert_eq!(symbols[3][0], [[0, 4, 2, b'd']]);
    let strings: Vec<_> = song.beats.iter().map(|b| b.notes[0].string).collect();
    assert!(strings[..4].iter().all(|&s| s == strings[0]));
}

#[test]
fn power_tab_harmonics() {
    let (song, ..) = transformed(&[
        PtNote { flags: 0x40, ..note(2, 12) },                      // natural, G
        PtNote { flags: 0x40, ..note(1, 5) },                       // natural, B
        PtNote { symbols: vec![[15, 0, 0, b'f']], ..note(3, 3) },   // tapped, F
        PtNote { symbols: vec![[11, 1, 1, b'h']], ..note(1, 5) },   // artificial, E with a B
    ]);
    let sounding: Vec<i32> = song
        .beats
        .iter()
        .map(|b| {
            let n = &b.notes[0];
            let fretted = song.tracks[0].pitch(n);
            match n.harmonic {
                Some(Harmonic::Natural { .. }) => fretted,
                Some(Harmonic::Tapped { fret, .. }) => {
                    assert_eq!(fret - n.fret, 12);
                    fretted
                }
                Some(Harmonic::Artificial { pitch, .. }) => pitch,
                other => panic!("{other:?}"),
            }
            .rem_euclid(12)
        })
        .collect();
    assert_eq!(sounding, [0, 8, 2, 8]); // G -> C, B -> Ab, F -> D, B -> Ab
}

#[test]
fn damaged_power_tab_files() {
    let bent = PtNote { symbols: vec![[0x40, 1, 0, b'e']], ..note(1, 8) };
    let tied = PtNote { flags: 1, ..note(1, 8) };
    survives_damage(&power_tab(4, 0, &[c_major(), vec![bent], vec![tied]]));
}

#[test]
fn unsupported_files_are_named() {
    let error = |data: &[u8]| parse(data).unwrap_err().to_string();
    assert!(error(b"ptab\x01\x00").contains("Power Tab 1.0"));
    assert!(error(&[0x1F, 0x8B, 8, 0]).contains("Power Tab Editor 2"));
}

// ---- Saving as Guitar Pro 5 ----

/// Every struck note by track, measure and start: (string, fret, dead).
fn struck(song: &Song) -> Vec<(usize, usize, i64, Vec<(usize, i32, bool)>)> {
    let beats = song.beats.iter().filter(|b| {
        b.duration > 0.0 && b.notes.iter().any(|n| n.kind != NoteKind::Tied)
    });
    let mut out: Vec<_> = beats
        .map(|b| {
            let dead = |n: &Note| n.kind == NoteKind::Dead;
            let mut notes: Vec<_> =
                b.notes.iter().map(|n| (n.string, if dead(n) { 0 } else { n.fret }, dead(n))).collect();
            notes.sort();
            (b.track, b.measure, (b.start * 1e6).round() as i64, notes)
        })
        .collect();
    // Guitar Pro stores beats measure by measure, the others track by track.
    out.sort();
    out
}

fn as_gp5(data: &[u8]) -> (Song, Song) {
    let song = parse(data).unwrap();
    let harmonized = parse(&harmonize(data, &song, IN_C, Register::Follow)).unwrap();
    let gp5 = parse(&to_gp5(&harmonized)).unwrap();
    assert_eq!((gp5.version, gp5.trailing), (Version::Gp500, 0));
    assert_eq!((gp5.title.as_str(), gp5.artist.as_str()), ("Song", "Artist"));
    let tracks =
        |s: &Song| s.tracks.iter().map(|t| (t.tuning.clone(), t.percussion)).collect::<Vec<_>>();
    assert_eq!(tracks(&gp5), tracks(&harmonized));
    assert_eq!(struck(&gp5), struck(&harmonized));
    (harmonized, gp5)
}

#[test]
fn power_tab_saved_as_gp5() {
    const HAMMER: u16 = 0x08;
    let bent = PtNote { symbols: vec![[0x40, 1, 0, b'e']], ..note(1, 8) };
    let positions = [
        c_major(),
        vec![PtNote { flags: HAMMER, ..note(1, 5) }],
        vec![note(1, 7)],
        vec![bent],
        vec![PtNote { flags: 0x40, ..note(2, 12) }],
        vec![PtNote { flags: 0x02, ..note(0, 0) }],
    ];
    let (harmonized, gp5) = as_gp5(&power_tab(4, 0x10, &positions));
    assert_eq!(gp5.key_sigs[0].accidentals, harmonized.key_sigs[0].accidentals);
    let first = |s: &Song, i: usize| {
        let mut played = s.beats.iter().filter(|b| b.track == 0 && !b.notes.is_empty());
        played.nth(i).unwrap().notes[0].clone()
    };
    assert!(first(&gp5, 1).legato);
    let points = |n: Note| n.bend.map(|b| b.points.iter().map(|p| p.1).collect::<Vec<_>>());
    assert_eq!(points(first(&gp5, 3)), points(first(&harmonized, 3)));
    assert_eq!(first(&gp5, 4).harmonic.is_some(), first(&harmonized, 4).harmonic.is_some());
}

#[test]
fn tabit_saved_as_gp5() {
    let c_major: Space =
        &[(1, fret(3), 0), (2, fret(2), 0), (3, fret(0), 0), (4, fret(1), 0), (5, fret(0), 0)];
    let hammered = [(5, fret(3), b'h')];
    // Five sixteenths, which Guitar Pro writes as a quarter tied to a sixteenth.
    let spaces: Vec<Space> =
        vec![c_major, &[], &[], &[], &[], &[(0, MUTE, 0)], &[], &[], &hammered];
    for version in [0x67, 0x72] {
        let (_, gp5) = as_gp5(&tabit(version, 27, &spaces));
        let mut guitar = gp5.beats.iter().filter(|b| b.track == 0 && b.voice == 0);
        let first: Vec<_> = guitar.by_ref().take(2).collect();
        assert_eq!((first[0].start, first[0].duration), (0.0, 1.0));
        assert_eq!((first[1].start, first[1].duration), (1.0, 0.25));
        assert!(first[1].notes.iter().all(|n| n.kind == NoteKind::Tied));
    }
}
