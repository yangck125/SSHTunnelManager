//! Icons rasterized at runtime on an 18×18 pt canvas (y axis pointing up): the monochrome
//! tunnel glyph for the macOS menu bar and the status marks of the tray menu.

use crate::manager::{Phase, TunnelStatus};

/// Tunnel glyph (arch + road) as a black template image. Straight edges lie on half points, i.e.
/// whole pixels at 2x, so they stay sharp on Retina displays.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn tunnel_glyph_rgba(size: u32) -> Vec<u8> {
    rasterize(size, (0, 0, 0), |x, y| in_arch(x, y) || in_road(x, y))
}

/// Status mark in front of a tunnel in the tray menu. Colors follow the main window; the shapes
/// differ too, so the marks can be told apart without relying on color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusMark {
    /// Green disc.
    Connected,
    /// Orange ring with a filled center.
    Pending,
    /// Red disc with an exclamation mark cut out.
    Error,
    /// Gray ring.
    Stopped,
}

impl StatusMark {
    pub fn of(status: &TunnelStatus) -> StatusMark {
        match status.phase {
            Phase::Connected => StatusMark::Connected,
            Phase::Connecting => StatusMark::Pending,
            _ if status.is_error => StatusMark::Error,
            Phase::Waiting | Phase::Stopping => StatusMark::Pending,
            Phase::Stopped => StatusMark::Stopped,
        }
    }

    pub fn rgba(self, size: u32) -> Vec<u8> {
        let from_center = |x: f64, y: f64| ((x - 9.0).powi(2) + (y - 9.0).powi(2)).sqrt();
        match self {
            StatusMark::Connected => rasterize(size, (48, 199, 89), |x, y| from_center(x, y) <= 4.5),
            StatusMark::Pending => rasterize(size, (255, 149, 0), |x, y| {
                let d = from_center(x, y);
                d <= 1.8 || (3.3..=4.8).contains(&d)
            }),
            StatusMark::Error => rasterize(size, (255, 59, 48), |x, y| {
                let bar = (x - 9.0).abs() <= 0.8 && (8.3..=12.0).contains(&y);
                let dot = (x - 9.0).abs() <= 0.8 && (5.7..=7.2).contains(&y);
                from_center(x, y) <= 5.4 && !bar && !dot
            }),
            StatusMark::Stopped => rasterize(size, (142, 142, 147), |x, y| (3.3..=4.8).contains(&from_center(x, y))),
        }
    }
}

/// Returns `size`×`size` RGBA pixels in one color whose alpha is the coverage of `inside`.
fn rasterize(size: u32, (r, g, b): (u8, u8, u8), inside: impl Fn(f64, f64) -> bool) -> Vec<u8> {
    const SS: u32 = 4; // 4×4 supersampling
    let scale = 18.0 / size as f64;
    let mut out = vec![0u8; (size * size * 4) as usize];
    for py in 0..size {
        for px in 0..size {
            let mut hits = 0;
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f64 + (sx as f64 + 0.5) / SS as f64) * scale;
                    // Flip: row 0 is the top of the image, y = 18 in AppKit coordinates.
                    let y = 18.0 - (py as f64 + (sy as f64 + 0.5) / SS as f64) * scale;
                    if inside(x, y) {
                        hits += 1;
                    }
                }
            }
            let alpha = (hits * 255 / (SS * SS)) as u8;
            let i = ((py * size + px) * 4) as usize;
            out[i..i + 4].copy_from_slice(&[r, g, b, alpha]);
        }
    }
    out
}

fn dist_to_segment(px: f64, py: f64, (ax, ay): (f64, f64), (bx, by): (f64, f64)) -> f64 {
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
}

/// Stroke (width 2.5, round caps): left leg, upper half circle (center 9,9 r 6.25), right leg.
fn in_arch(x: f64, y: f64) -> bool {
    const HALF: f64 = 1.25;
    let legs = dist_to_segment(x, y, (2.75, 3.25), (2.75, 9.0)).min(dist_to_segment(x, y, (15.25, 9.0), (15.25, 3.25)));
    let arc = if y >= 9.0 { (((x - 9.0).powi(2) + (y - 9.0).powi(2)).sqrt() - 6.25).abs() } else { f64::MAX };
    legs.min(arc) <= HALF
}

/// Filled trapezoid road: (6.5,2) (8.4,8.5) (9.6,8.5) (11.5,2).
fn in_road(x: f64, y: f64) -> bool {
    if !(2.0..=8.5).contains(&y) {
        return false;
    }
    let t = (y - 2.0) / 6.5;
    let left = 6.5 + (8.4 - 6.5) * t;
    let right = 11.5 + (9.6 - 11.5) * t;
    x >= left && x <= right
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_marks() {
        let mark = |phase, is_error| StatusMark::of(&TunnelStatus { phase, is_error, ..Default::default() });
        assert_eq!(mark(Phase::Connected, false), StatusMark::Connected);
        assert_eq!(mark(Phase::Connecting, false), StatusMark::Pending);
        assert_eq!(mark(Phase::Waiting, false), StatusMark::Pending);
        assert_eq!(mark(Phase::Waiting, true), StatusMark::Error);
        assert_eq!(mark(Phase::Stopped, true), StatusMark::Error);
        assert_eq!(mark(Phase::Stopped, false), StatusMark::Stopped);

        // The center pixel separates a disc from a ring.
        let center = |m: StatusMark| m.rgba(16)[(8 * 16 + 8) * 4 + 3];
        assert_eq!(center(StatusMark::Connected), 255);
        assert_eq!(center(StatusMark::Stopped), 0);
    }

    #[test]
    fn glyph_has_coverage() {
        let px = tunnel_glyph_rgba(36);
        assert_eq!(px.len(), 36 * 36 * 4);
        let covered = px.chunks(4).filter(|p| p[3] > 128).count();
        assert!(covered > 150 && covered < 900, "{covered}");
        // Row 20 crosses both legs: each is exactly 5 fully opaque pixels wide, with no soft edges.
        let row: Vec<u8> = (0..36).map(|x| px[(20 * 36 + x) * 4 + 3]).collect();
        let leg = |x: usize| (3..8).contains(&x) || (28..33).contains(&x);
        assert!((0..12).chain(24..36).all(|x| row[x] == if leg(x) { 255 } else { 0 }), "{row:?}");
    }
}
