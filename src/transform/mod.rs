//! Transforms a parsed song in steps: choose the octave of the mirror, find
//! playable positions for the mirrored notes, and write them into a copy of
//! the original file.

mod fingering;
mod powertab;
mod register;
mod tabit;
mod voice;
mod writer;

use crate::chords::ChordMap;
use crate::harmony::{key_signatures_meaningful, mirror_sum, Reharm};
use crate::song::{Beat, KeySig, Song, Version};

pub use register::Register;

use fingering::{BeatPlan, Busy};
use voice::{Neck, Voice};

/// Puts the results into a copy of the original file.
trait Output {
    fn mirror_key_signatures(&mut self, key_sigs: &[KeySig], tonic: u8);
    /// Writes the planned notes of every beat in a voice.
    fn write_voice(&mut self, voice: &Voice, plans: &[BeatPlan]);
    fn finish(self: Box<Self>) -> Vec<u8>;
}

/// Returns the transformed file. `data` must be the file `song` was parsed from.
pub fn harmonize(data: &[u8], song: &Song, reharm: Reharm, register: Register) -> Vec<u8> {
    let mut writer: Box<dyn Output + '_> = match song.version {
        Version::TabIt(_) => Box::new(tabit::Writer::new(data)),
        Version::PowerTab => Box::new(powertab::Writer::new(data)),
        version => Box::new(writer::Writer::new(data, version)),
    };
    let axis: Box<dyn Fn(&Beat) -> i32> = match reharm {
        Reharm::Negative { tonic } => {
            if key_signatures_meaningful(&song.key_sigs, tonic) {
                writer.mirror_key_signatures(&song.key_sigs, tonic);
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
            let sums = register::choose_mirrors(&voice, &axes, register);
            let plans = fingering::plan(&voice, &sums, &mut busy);
            writer.write_voice(&voice, &plans);
        }
    }
    writer.finish()
}
