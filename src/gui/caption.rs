//! Windows draws the title bar itself, so its color has to fade together with the page.

use std::time::{Duration, Instant};
use tao::platform::windows::WindowExtWindows;
use tao::window::Window;
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DwmSetWindowAttribute};

/// The same as `.theme-fade` in styles.css.
const FADE: Duration = Duration::from_millis(250);
const FRAME: Duration = Duration::from_millis(16);

pub struct Caption {
    /// The theme to reach.
    dark: bool,
    /// Where the color is now, from 0 (light) to 1 (dark).
    shade: f32,
    moved: Instant,
}

impl Caption {
    pub fn new(window: &Window, dark: bool) -> Caption {
        let caption = Caption { dark, shade: f32::from(dark), moved: Instant::now() };
        paint(window, caption.color());
        caption
    }

    /// Brings the title bar closer to the theme. Returns when to call again if it is not there yet.
    pub fn follow(&mut self, window: &Window, dark: bool) -> Option<Instant> {
        if self.step(dark, Instant::now()) {
            paint(window, self.color());
        }
        (self.shade != f32::from(dark)).then(|| self.moved + FRAME)
    }

    /// Returns whether the color changed.
    fn step(&mut self, dark: bool, now: Instant) -> bool {
        if self.dark != dark {
            (self.dark, self.moved) = (dark, now);
        }
        let passed = now - self.moved;
        if self.shade == f32::from(dark) || passed < FRAME {
            return false;
        }
        let part = passed.as_secs_f32() / FADE.as_secs_f32();
        self.shade = (self.shade + if dark { part } else { -part }).clamp(0.0, 1.0);
        self.moved = now;
        true
    }

    /// `--caption-bg` in styles.css as 0x00BBGGRR, eased in and out.
    fn color(&self) -> u32 {
        let eased = self.shade * self.shade * (3.0 - 2.0 * self.shade);
        let mix = |light: f32, dark: f32| (light + (dark - light) * eased).round() as u32;
        mix(255.0, 30.0) << 16 | mix(255.0, 28.0) << 8 | mix(255.0, 28.0)
    }
}

/// Has no effect before Windows 11.
fn paint(window: &Window, color: u32) {
    unsafe {
        DwmSetWindowAttribute(window.hwnd() as _, DWMWA_CAPTION_COLOR as u32, &color as *const u32 as *const _, 4);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades_to_the_theme_and_back() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut caption = Caption { dark: false, shade: 0.0, moved: start };
        assert_eq!(caption.color(), 0x00FFFFFF);

        // However long the theme stayed the same, a change starts from the old color.
        assert!(!caption.step(true, at(5000)));
        assert!(caption.step(true, at(5125)));
        assert_eq!(caption.color(), 0x008F8E8E);

        // Changing back halfway turns around instead of jumping.
        assert!(!caption.step(false, at(5125)));
        assert!(caption.step(false, at(5175)));
        assert!((caption.shade - 0.3).abs() < 0.001);
        assert!(caption.step(false, at(9000)));
        assert_eq!(caption.color(), 0x00FFFFFF);
        assert!(!caption.step(false, at(9100)));

        caption.step(true, at(9200));
        caption.step(true, at(9450));
        assert_eq!(caption.color(), 0x001E1C1C);
    }
}
