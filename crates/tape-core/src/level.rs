//! Level check: the loudest peak heard while you play for a few seconds, turned
//! into gain advice.
//!
//! Gain has to be right before the converter: once an input clips, the audio is
//! damaged and no digital gain afterwards can fix it. So this only ever changes
//! the interface's own input gain (when macOS lets us) or tells you how far to
//! turn the knob. It never scales the recorded audio.

use serde::{Deserialize, Serialize};

/// How long a check listens.
pub const CHECK_SECS: f32 = 5.0;
/// Where the loudest peak of a sound check should land. People play harder in
/// a real take, so this leaves about 10 dB of headroom.
pub const TARGET_PEAK_DB: f32 = -10.0;
/// Peaks in this range are fine as they are.
pub const GOOD_RANGE_DB: (f32, f32) = (-16.0, -6.0);
/// A peak this close to full scale counts as clipping.
pub const CLIP_LEVEL: f32 = 0.999;
/// When the input clipped, the real level is unknown: start by lowering this much.
pub const CLIP_STEP_DB: f32 = -6.0;
/// Below this nothing is plugged in, or it is turned all the way down.
pub const SILENT_DB: f32 = -50.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Advice {
    /// Peaks never got above `SILENT_DB`.
    NoSignal,
    /// Peaks are in the good range.
    Good { peak_db: f32 },
    /// Change the gain by `by_db` (rounded to 0.5 dB).
    Change { peak_db: f32, by_db: f32 },
    /// The input clipped; lower it by at least `CLIP_STEP_DB` and check again.
    Clipped,
}

impl Advice {
    /// The gain change to make, if any.
    pub fn change_db(self) -> Option<f32> {
        match self {
            Advice::Change { by_db, .. } => Some(by_db),
            Advice::Clipped => Some(CLIP_STEP_DB),
            Advice::NoSignal | Advice::Good { .. } => None,
        }
    }
}

pub fn to_db(level: f32) -> f32 {
    if level <= 0.0 { f32::NEG_INFINITY } else { 20.0 * level.log10() }
}

/// Advice for an input whose loudest peak (linear, 1.0 = full scale) was `peak`.
pub fn advise(peak: f32) -> Advice {
    let peak_db = to_db(peak);
    if peak >= CLIP_LEVEL {
        Advice::Clipped
    } else if peak_db < SILENT_DB {
        Advice::NoSignal
    } else if (GOOD_RANGE_DB.0..=GOOD_RANGE_DB.1).contains(&peak_db) {
        Advice::Good { peak_db }
    } else {
        let by_db = ((TARGET_PEAK_DB - peak_db) * 2.0).round() / 2.0;
        Advice::Change { peak_db, by_db }
    }
}

/// "4.5 dB", "12 dB": the size of a change, without its sign.
pub fn db_amount(db: f32) -> String {
    let a = (db.abs() * 2.0).round() / 2.0;
    if a.fract() == 0.0 { format!("{a:.0} dB") } else { format!("{a:.1} dB") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_db(db: f32) -> f32 {
        10f32.powf(db / 20.0)
    }

    #[test]
    fn hot_inputs_come_down_to_the_target() {
        match advise(from_db(-5.5)) {
            Advice::Change { by_db, .. } => assert_eq!(by_db, -4.5),
            other => panic!("{other:?}"),
        }
        match advise(from_db(-31.2)) {
            Advice::Change { by_db, .. } => assert_eq!(by_db, 21.0),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn edges() {
        assert_eq!(advise(1.0), Advice::Clipped);
        assert_eq!(advise(0.0), Advice::NoSignal);
        assert_eq!(advise(from_db(-60.0)), Advice::NoSignal);
        assert!(matches!(advise(from_db(-10.0)), Advice::Good { .. }));
        assert!(matches!(advise(from_db(-15.9)), Advice::Good { .. }));
        assert_eq!(advise(1.0).change_db(), Some(CLIP_STEP_DB));
    }

    #[test]
    fn amounts_read_naturally() {
        assert_eq!(db_amount(-4.5), "4.5 dB");
        assert_eq!(db_amount(12.0), "12 dB");
        assert_eq!(db_amount(-0.26), "0.5 dB");
    }
}
