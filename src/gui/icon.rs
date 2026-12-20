//! Monochrome tunnel glyph (arch + road) for the macOS menu bar, rasterized at runtime.
//! Geometry matches the v1.0 AppKit drawing on an 18×18 pt canvas (y axis pointing up).

#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

/// Returns RGBA pixels (black with alpha coverage) of a `size`×`size` template image.
pub fn tunnel_glyph_rgba(size: u32) -> Vec<u8> {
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
                    if in_arch(x, y) || in_road(x, y) {
                        hits += 1;
                    }
                }
            }
            let alpha = (hits * 255 / (SS * SS)) as u8;
            let i = ((py * size + px) * 4) as usize;
            out[i + 3] = alpha;
        }
    }
    out
}

fn dist_to_segment(px: f64, py: f64, (ax, ay): (f64, f64), (bx, by): (f64, f64)) -> f64 {
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
}

/// Stroke (width 2.4, round caps): left leg, upper half circle (center 9,9 r 6.5), right leg.
fn in_arch(x: f64, y: f64) -> bool {
    const HALF: f64 = 1.2;
    let legs = dist_to_segment(x, y, (2.5, 3.0), (2.5, 9.0)).min(dist_to_segment(x, y, (15.5, 9.0), (15.5, 3.0)));
    let arc = if y >= 9.0 { (((x - 9.0).powi(2) + (y - 9.0).powi(2)).sqrt() - 6.5).abs() } else { f64::MAX };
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
    #[test]
    fn glyph_has_coverage() {
        let px = super::tunnel_glyph_rgba(36);
        assert_eq!(px.len(), 36 * 36 * 4);
        let covered = px.chunks(4).filter(|p| p[3] > 128).count();
        assert!(covered > 150 && covered < 900, "{covered}");
    }
}
