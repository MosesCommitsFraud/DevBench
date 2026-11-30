//! Where the scrollbar's thumb sits. The bar shows only while scrolling or while scrolled up
//! from the bottom; it is drawn over the terminal's right padding, not taking a column.

/// Lines the thumb never gets shorter than, in pixels.
pub const MIN_THUMB: f32 = 24.;

/// The thumb's top and length in a track of `track` pixels, for `history` lines above the
/// screen, `screen` lines on it and the view `offset` lines up from the bottom. `None` when
/// there is nothing to scroll.
pub fn thumb(history: usize, screen: usize, offset: usize, track: f32) -> Option<(f32, f32)> {
    if history == 0 || screen == 0 || track <= 0. {
        return None;
    }
    let total = (history + screen) as f32;
    let length = (track * screen as f32 / total).clamp(MIN_THUMB.min(track), track);
    let from_bottom = offset.min(history) as f32 / history as f32;
    let top = (track - length) * (1. - from_bottom);
    Some((top, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_to_scroll_has_no_thumb() {
        assert_eq!(thumb(0, 24, 0, 400.), None);
    }

    #[test]
    fn at_the_bottom_the_thumb_touches_the_end() {
        let (top, length) = thumb(76, 24, 0, 400.).unwrap();
        assert_eq!(length, 96.);
        assert_eq!(top + length, 400.);
    }

    #[test]
    fn scrolled_to_the_top_it_starts_at_zero() {
        let (top, _) = thumb(76, 24, 76, 400.).unwrap();
        assert_eq!(top, 0.);
    }

    #[test]
    fn long_scrollback_keeps_a_grabbable_thumb() {
        let (_, length) = thumb(100_000, 40, 0, 400.).unwrap();
        assert_eq!(length, MIN_THUMB);
    }
}
