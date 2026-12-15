//! Summing mixer: 8 mono channels into a stereo master bus.
//!
//! Constant-power panning (-3 dB at center) and gain changes ramped across each
//! block so fader moves never click. No allocation; real-time safe.

use crate::protocol::{NUM_TRACKS, TrackState, VOL_MIN_DB, pair_of, stereo_pans};

/// Convert a fader value in dB to linear gain. The fader floor means off.
pub fn db_to_gain(db: f32) -> f32 {
    if db <= VOL_MIN_DB { 0.0 } else { 10f32.powf(db / 20.0) }
}

pub fn gain_to_db(gain: f32) -> f32 {
    if gain <= 0.0 { f32::NEG_INFINITY } else { 20.0 * gain.log10() }
}

/// Constant-power pan law. `pan` is -1 (left) .. 1 (right).
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let angle = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    (angle.cos(), angle.sin())
}

/// Left/right gains for every channel, including mute and solo.
pub fn channel_gains(tracks: &[TrackState; NUM_TRACKS]) -> [(f32, f32); NUM_TRACKS] {
    let any_solo = tracks.iter().any(|t| t.solo);
    let mut out = [(0.0, 0.0); NUM_TRACKS];
    for (i, (g, t)) in out.iter_mut().zip(tracks).enumerate() {
        let audible = !t.mute && (!any_solo || t.solo);
        if audible {
            let level = db_to_gain(t.volume_db);
            let (l, r) = pan_gains(channel_pan(tracks, i));
            *g = (l * level, r * level);
        }
    }
    out
}

/// Where a track sits in the stereo picture: its own pan, or for half of a
/// stereo pair its side of the pair's pan.
pub fn channel_pan(tracks: &[TrackState; NUM_TRACKS], track: usize) -> f32 {
    let first = pair_of(track);
    if first + 1 < NUM_TRACKS && tracks[first].linked {
        let (l, r) = stereo_pans(tracks[first].pan);
        if track == first { l } else { r }
    } else {
        tracks[track].pan
    }
}

/// Each channel's fader gain including mute and solo (before pan): the level a
/// channel meter shows relative to its source.
pub fn fader_levels(tracks: &[TrackState; NUM_TRACKS]) -> [f32; NUM_TRACKS] {
    let any_solo = tracks.iter().any(|t| t.solo);
    std::array::from_fn(|i| {
        let t = &tracks[i];
        if !t.mute && (!any_solo || t.solo) { db_to_gain(t.volume_db) } else { 0.0 }
    })
}

#[derive(Debug, Clone, Default)]
pub struct Mixer {
    current: [(f32, f32); NUM_TRACKS],
    master: f32,
    primed: bool,
}

impl Mixer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Mix one block. `sources` are the 8 mono channel signals (all at least
    /// `out_l.len()` long). Gains ramp from their previous values to the targets.
    pub fn process(
        &mut self,
        tracks: &[TrackState; NUM_TRACKS],
        master_db: f32,
        sources: &[&[f32]; NUM_TRACKS],
        out_l: &mut [f32],
        out_r: &mut [f32],
    ) {
        let n = out_l.len().min(out_r.len());
        let targets = channel_gains(tracks);
        let master_target = db_to_gain(master_db);
        if !self.primed {
            self.current = targets;
            self.master = master_target;
            self.primed = true;
        }
        out_l[..n].fill(0.0);
        out_r[..n].fill(0.0);
        if n == 0 {
            return;
        }
        let inv_n = 1.0 / n as f32;

        for ch in 0..NUM_TRACKS {
            let (cl, cr) = self.current[ch];
            let (tl, tr) = targets[ch];
            if cl == 0.0 && cr == 0.0 && tl == 0.0 && tr == 0.0 {
                continue;
            }
            let src = &sources[ch][..n];
            let (dl, dr) = ((tl - cl) * inv_n, (tr - cr) * inv_n);
            let (mut gl, mut gr) = (cl, cr);
            for i in 0..n {
                gl += dl;
                gr += dr;
                out_l[i] += src[i] * gl;
                out_r[i] += src[i] * gr;
            }
            self.current[ch] = (tl, tr);
        }

        let dm = (master_target - self.master) * inv_n;
        let mut gm = self.master;
        for i in 0..n {
            gm += dm;
            out_l[i] *= gm;
            out_r[i] *= gm;
        }
        self.master = master_target;
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_centered_stereo_pair_plays_its_sides_as_recorded() {
        let mut tracks = [TrackState::default(); NUM_TRACKS];
        tracks[0].linked = true;
        let g = channel_gains(&tracks);
        assert!((g[0].0 - 1.0).abs() < 1e-6 && g[0].1.abs() < 1e-6, "left track: left only");
        assert!(g[1].0.abs() < 1e-6 && (g[1].1 - 1.0).abs() < 1e-6, "right track: right only");
        assert_eq!(channel_pan(&tracks, 2), 0.0, "mono tracks keep their pan");
        tracks[0].pan = 1.0;
        assert_eq!((channel_pan(&tracks, 0), channel_pan(&tracks, 1)), (0.0, 1.0), "panned: the picture moves over");
        assert_eq!(stereo_pans(-0.5), (-1.0, 0.5));
    }

    use super::*;

    #[test]
    fn center_pan_is_minus_3_db() {
        let (l, r) = pan_gains(0.0);
        assert!((gain_to_db(l) + 3.01).abs() < 0.01);
        assert!((l - r).abs() < 1e-6);
        let (l, r) = pan_gains(-1.0);
        assert!((l - 1.0).abs() < 1e-6 && r.abs() < 1e-6);
    }

    #[test]
    fn fader_floor_is_silent() {
        assert_eq!(db_to_gain(VOL_MIN_DB), 0.0);
        assert!((db_to_gain(0.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn solo_and_mute() {
        let mut tracks = [TrackState::default(); NUM_TRACKS];
        tracks[1].solo = true;
        tracks[2].solo = true;
        tracks[2].mute = true;
        let g = channel_gains(&tracks);
        assert_eq!(g[0], (0.0, 0.0));
        assert!(g[1].0 > 0.0);
        assert_eq!(g[2], (0.0, 0.0));
    }

    #[test]
    fn mixes_and_ramps() {
        let mut tracks = [TrackState::default(); NUM_TRACKS];
        tracks[0].pan = -1.0;
        let ones = [1.0f32; 64];
        let zeros = [0.0f32; 64];
        let mut sources: [&[f32]; NUM_TRACKS] = [&zeros; NUM_TRACKS];
        sources[0] = &ones;
        let (mut l, mut r) = ([0.0; 64], [0.0; 64]);
        let mut m = Mixer::new();
        m.process(&tracks, 0.0, &sources, &mut l, &mut r);
        assert!((l[63] - 1.0).abs() < 1e-5 && r[63].abs() < 1e-5);

        // Muting ramps down across the next block instead of jumping.
        tracks[0].mute = true;
        m.process(&tracks, 0.0, &sources, &mut l, &mut r);
        assert!(l[0] > 0.9 && l[63].abs() < 1e-5);
    }
}
