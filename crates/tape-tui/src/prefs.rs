//! Preferences: how Tape looks and sounds on this machine, for every song.
//! Saved with the rest of the config. (What belongs to a song, like its tape
//! saturation, is saved in the song.)

use ratatui::style::Color;
use serde::{Deserialize, Serialize};

/// One of the terminal theme's colors (or its own text color), so the choice
/// still follows the theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeColor {
    Blue,
    Cyan,
    Magenta,
    Green,
    Yellow,
    Red,
    Text,
}

impl ThemeColor {
    const ALL: [ThemeColor; 7] = [
        ThemeColor::Blue,
        ThemeColor::Cyan,
        ThemeColor::Magenta,
        ThemeColor::Green,
        ThemeColor::Yellow,
        ThemeColor::Red,
        ThemeColor::Text,
    ];

    pub fn color(self) -> Color {
        match self {
            ThemeColor::Blue => Color::Blue,
            ThemeColor::Cyan => Color::Cyan,
            ThemeColor::Magenta => Color::Magenta,
            ThemeColor::Green => Color::Green,
            ThemeColor::Yellow => Color::Yellow,
            ThemeColor::Red => Color::Red,
            ThemeColor::Text => Color::Reset,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeColor::Blue => "blue",
            ThemeColor::Cyan => "cyan",
            ThemeColor::Magenta => "magenta",
            ThemeColor::Green => "green",
            ThemeColor::Yellow => "yellow",
            ThemeColor::Red => "red",
            ThemeColor::Text => "text",
        }
    }

    pub fn index(self) -> u8 {
        Self::ALL.iter().position(|&c| c == self).unwrap_or(0) as u8
    }

    pub fn from_index(i: u8) -> Self {
        Self::ALL.get(i as usize).copied().unwrap_or(ThemeColor::Blue)
    }

    fn step(self, forward: bool) -> Self {
        let n = Self::ALL.len() as u8;
        Self::from_index((self.index() + if forward { 1 } else { n - 1 }) % n)
    }
}

/// Wind and scrub volumes: off, then −30 to 0 dB.
const VOLUME_MIN_DB: f32 = -30.0;
const VOLUME_STEP_DB: f32 = 2.0;
/// Scrub speeds to choose from (× play speed).
const SCRUB_SPEEDS: [f32; 6] = [1.0, 1.5, 2.0, 3.0, 4.0, 6.0];
/// Screen rates to choose from, frames per second while anything moves.
pub const SCREEN_RATES: [u32; 4] = [60, 30, 20, 12];
/// The rate until another is chosen. Tejp.app is for old Macs: calmer there.
const SCREEN_RATE: u32 = if cfg!(feature = "window") { 20 } else { 30 };

/// Performance mode: when the screen calms down to about one update a
/// second (counter in whole seconds, mixer meters only show clipping, input
/// meters a steady average), leaving the Mac to the audio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Performance {
    Off,
    /// While a track records.
    Recording,
    /// While the tape plays or records.
    Playing,
}

impl Performance {
    const ALL: [Performance; 3] = [Performance::Off, Performance::Recording, Performance::Playing];

    /// Whether the calm screen is on now.
    pub fn applies(self, snap: &tape_core::Snapshot) -> bool {
        match self {
            Performance::Off => false,
            Performance::Recording => snap.tracks.iter().any(|t| t.recording),
            Performance::Playing => snap.transport.wants_roll(),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Performance::Off => "off",
            Performance::Recording => "while recording",
            Performance::Playing => "while playing",
        }
    }

    fn step(self, up: bool) -> Self {
        let i = Self::ALL.iter().position(|&p| p == self).unwrap_or(0);
        Self::ALL[if up { (i + 1).min(Self::ALL.len() - 1) } else { i.saturating_sub(1) }]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Focus borders, selection, the chosen track.
    pub highlight: ThemeColor,
    /// The counter, titles and other accents.
    pub accent: ThemeColor,
    /// Wind sound while rewinding / forwarding and locating, dB; None is off.
    pub wind_db: Option<f32>,
    /// Scrub sound while nudging, dB; None is off.
    pub scrub_db: Option<f32>,
    /// How fast a nudge scrubs, × play speed.
    pub scrub_speed: f32,
    /// Follow MIDI Machine Control (MMC) from MIDI inputs.
    pub midi_remote: bool,
    /// Let MIDI and the phone record (punch in). On by default; turn it off
    /// so a stray press on a controller can't record over a take.
    pub remote_record: bool,
    /// Frames per second while the tape or a meter moves. A still screen is
    /// never redrawn, whatever this is.
    pub screen_rate: u32,
    /// When the screen calms down to about one update a second.
    pub performance: Performance,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            highlight: ThemeColor::Blue,
            accent: ThemeColor::Cyan,
            wind_db: Some(tape_engine::WIND_DB),
            scrub_db: Some(tape_engine::WIND_DB),
            scrub_speed: tape_core::deck::SCRUB_SPEED,
            midi_remote: true,
            remote_record: true,
            screen_rate: SCREEN_RATE,
            performance: Performance::Off,
        }
    }
}

/// The rows of the settings page that are preferences, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pref {
    Highlight,
    Accent,
    Wind,
    Scrub,
    ScrubSpeed,
    MidiRemote,
    RemoteRecord,
    ScreenRate,
    Performance,
}

impl Pref {
    pub fn label(self) -> &'static str {
        match self {
            Pref::Highlight => "Highlight color",
            Pref::Accent => "Counter color",
            Pref::Wind => "Wind sound",
            Pref::Scrub => "Scrub sound",
            Pref::ScrubSpeed => "Scrub speed",
            Pref::MidiRemote => "MIDI remote (MMC)",
            Pref::RemoteRecord => "Remote may record",
            Pref::ScreenRate => "Screen rate",
            Pref::Performance => "Performance mode",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Pref::Highlight => "Focus borders, the selected track and chosen items.",
            Pref::Accent => "The counter, titles and other accents.",
            Pref::Wind => "How loud the tape is while winding and locating.",
            Pref::Scrub => "How loud the tape is while nudging with ← → on the counter.",
            Pref::ScrubSpeed => "How fast a nudge plays the tape: slower is easier to follow.",
            Pref::MidiRemote => "Play, stop, wind and locate from MIDI Machine Control.",
            Pref::RemoteRecord => "MIDI and phone: off ignores record, so a stray press can't punch in.",
            Pref::ScreenRate => "While anything moves. Lower is lighter on slow Macs.",
            Pref::Performance => "One update a second: counter in seconds, meters show clipping, inputs an average.",
        }
    }
}

fn step_volume(db: Option<f32>, up: bool) -> Option<f32> {
    match (db, up) {
        (None, true) => Some(VOLUME_MIN_DB),
        (None, false) => None,
        (Some(db), true) => Some((db + VOLUME_STEP_DB).min(0.0)),
        (Some(db), false) if db - VOLUME_STEP_DB < VOLUME_MIN_DB - 0.01 => None,
        (Some(db), false) => Some(db - VOLUME_STEP_DB),
    }
}

fn on_off(on: bool) -> String {
    if on { "on" } else { "off" }.into()
}

pub fn volume_text(db: Option<f32>) -> String {
    match db {
        None => "off".into(),
        Some(db) if db.abs() < 0.05 => "0 dB".into(),
        Some(db) => format!("−{:.0} dB", -db),
    }
}

impl Prefs {
    /// Change a preference one step (← →).
    pub fn step(&mut self, pref: Pref, up: bool) {
        match pref {
            Pref::Highlight => self.highlight = self.highlight.step(up),
            Pref::Accent => self.accent = self.accent.step(up),
            Pref::Wind => self.wind_db = step_volume(self.wind_db, up),
            Pref::Scrub => self.scrub_db = step_volume(self.scrub_db, up),
            Pref::ScrubSpeed => {
                let i = SCRUB_SPEEDS.iter().position(|&s| s >= self.scrub_speed - 0.01).unwrap_or(2);
                let i = if up { (i + 1).min(SCRUB_SPEEDS.len() - 1) } else { i.saturating_sub(1) };
                self.scrub_speed = SCRUB_SPEEDS[i];
            }
            Pref::MidiRemote => self.midi_remote = !self.midi_remote,
            Pref::RemoteRecord => self.remote_record = !self.remote_record,
            Pref::ScreenRate => {
                // → is smoother (higher), ← lighter (lower).
                let i = SCREEN_RATES.iter().position(|&r| r <= self.screen_rate).unwrap_or(1);
                let i = if up { i.saturating_sub(1) } else { (i + 1).min(SCREEN_RATES.len() - 1) };
                self.screen_rate = SCREEN_RATES[i];
            }
            Pref::Performance => self.performance = self.performance.step(up),
        }
    }

    pub fn value_text(&self, pref: Pref) -> String {
        match pref {
            Pref::Highlight => self.highlight.label().into(),
            Pref::Accent => self.accent.label().into(),
            Pref::Wind => volume_text(self.wind_db),
            Pref::Scrub => volume_text(self.scrub_db),
            Pref::ScrubSpeed => format!("{}×", self.scrub_speed),
            Pref::MidiRemote => on_off(self.midi_remote),
            Pref::RemoteRecord => on_off(self.remote_record),
            Pref::ScreenRate => format!("{} fps", self.screen_rate),
            Pref::Performance => self.performance.label().into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volumes_step_down_to_off_and_back() {
        let mut p = Prefs::default();
        assert_eq!(p.wind_db, Some(-10.0));
        for _ in 0..11 {
            p.step(Pref::Wind, false);
        }
        assert_eq!(p.wind_db, None, "below −30 dB is off");
        p.step(Pref::Wind, true);
        assert_eq!(p.wind_db, Some(-30.0));
        for _ in 0..20 {
            p.step(Pref::Wind, true);
        }
        assert_eq!(p.wind_db, Some(0.0), "no louder than 0 dB");
        assert_eq!(volume_text(Some(-12.0)), "−12 dB");
    }

    #[test]
    fn colors_and_speeds_cycle() {
        let mut p = Prefs::default();
        p.step(Pref::Highlight, false);
        assert_eq!(p.highlight, ThemeColor::Text, "wraps round");
        p.step(Pref::ScrubSpeed, true);
        assert_eq!(p.value_text(Pref::ScrubSpeed), "3×");
        p.step(Pref::ScrubSpeed, false);
        p.step(Pref::ScrubSpeed, false);
        assert_eq!(p.value_text(Pref::ScrubSpeed), "1.5×");
    }

    #[test]
    fn screen_rates_step_and_stop_at_the_ends() {
        let mut p = Prefs::default();
        p.screen_rate = 30;
        p.step(Pref::ScreenRate, true);
        assert_eq!(p.value_text(Pref::ScreenRate), "60 fps");
        p.step(Pref::ScreenRate, true);
        assert_eq!(p.screen_rate, 60, "60 is the most");
        for _ in 0..5 {
            p.step(Pref::ScreenRate, false);
        }
        assert_eq!(p.screen_rate, 12, "12 is the least");
    }

    #[test]
    fn missing_prefs_get_defaults() {
        let p: Prefs = serde_json::from_str(r#"{"highlight":"magenta"}"#).unwrap();
        assert_eq!(p.highlight, ThemeColor::Magenta);
        assert_eq!(p.accent, ThemeColor::Cyan);
        assert_eq!(p.scrub_speed, 2.0);
        assert_eq!(p.screen_rate, if cfg!(feature = "window") { 20 } else { 30 });
        assert_eq!(p.performance, Performance::Off);
    }

    #[test]
    fn performance_mode_steps_and_says_when_it_applies() {
        let mut p = Prefs::default();
        p.step(Pref::Performance, false);
        assert_eq!(p.value_text(Pref::Performance), "off", "off is the first");
        p.step(Pref::Performance, true);
        assert_eq!(p.value_text(Pref::Performance), "while recording");
        let mut snap = tape_core::Deck::new(48_000).snapshot(false, [false; tape_core::NUM_TRACKS]);
        snap.transport = tape_core::TransportState::Playing;
        assert!(!p.performance.applies(&snap), "playing is not recording");
        snap.tracks[2].recording = true;
        assert!(p.performance.applies(&snap));
        p.step(Pref::Performance, true);
        snap.tracks[2].recording = false;
        assert!(p.performance.applies(&snap), "while playing covers playback");
        snap.transport = tape_core::TransportState::Stopped;
        assert!(!p.performance.applies(&snap));
    }
}
