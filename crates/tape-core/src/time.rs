//! Tape counter: MM:SS:mmm, always zero-padded.

/// Highest position the counter can show (99:59:999).
pub fn max_position(sample_rate: u32) -> u64 {
    100 * 60 * sample_rate as u64 - 1
}

/// Split a frame position into (minutes, seconds, milliseconds), clamped to 99:59:999.
pub fn counter_parts(frames: u64, sample_rate: u32) -> (u32, u32, u32) {
    let rate = sample_rate.max(1) as u64;
    let ms = (frames * 1000 / rate).min(100 * 60 * 1000 - 1);
    ((ms / 60_000) as u32, ((ms / 1000) % 60) as u32, (ms % 1000) as u32)
}

/// Format a frame position as `MM:SS:mmm`.
pub fn format_counter(frames: u64, sample_rate: u32) -> String {
    let (m, s, ms) = counter_parts(frames, sample_rate);
    format!("{m:02}:{s:02}:{ms:03}")
}

pub fn frames_to_ms(frames: u64, sample_rate: u32) -> f64 {
    frames as f64 * 1000.0 / sample_rate.max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_zero_padded() {
        assert_eq!(format_counter(0, 48_000), "00:00:000");
        assert_eq!(format_counter(48_000 * 75 + 24_000, 48_000), "01:15:500");
        assert_eq!(format_counter(44_100 * 3, 44_100), "00:03:000");
    }

    #[test]
    fn clamps_at_99_minutes() {
        assert_eq!(format_counter(u64::MAX / 2000, 48_000), "99:59:999");
        assert_eq!(format_counter(max_position(48_000), 48_000), "99:59:999");
    }
}
