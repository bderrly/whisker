use ksni::Icon;

const ICON_SIZE: i32 = 64;

/// Distinct high-contrast badge colors (R, G, B) per 0-based profile index.
const PROFILE_COLORS: [(u8, u8, u8); 6] = [
    (0x35, 0x84, 0xE4), // 1: Blue
    (0x2E, 0xC2, 0x7E), // 2: Green
    (0xE6, 0x61, 0x00), // 3: Orange
    (0x91, 0x41, 0xAC), // 4: Purple
    (0xE0, 0x1B, 0x24), // 5: Red
    (0x00, 0xA3, 0xA3), // 6+: Teal
];

const DISCONNECTED_COLOR: (u8, u8, u8) = (0x5E, 0x66, 0x73);

/// Renders a 64x64 ARGB32 (big-endian) tray icon with a mouse silhouette and a
/// colored corner badge displaying the 1-based active profile number.
pub fn render_profile_icon(active_profile_index: Option<u32>) -> Icon {
    let size = ICON_SIZE as usize;
    let mut canvas = vec![[0u8; 4]; size * size]; // [A, R, G, B]

    // 1. Draw a sleek mouse silhouette shifted slightly top-left so the badge fits cleanly.
    let body_cx = 26.0_f32;
    let body_cy = 30.0_f32;
    let body_rx = 18.0_f32;
    let body_ry = 24.0_f32;

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            let d = sd_rounded_box(fx - body_cx, fy - body_cy, body_rx, body_ry, 15.0);
            if d < 1.0 {
                // Dark outline (2.5px) around light mouse body for contrast on light & dark bars.
                let is_outline = d > -2.5;
                let alpha = (1.0 - d).clamp(0.0, 1.0);
                let color = if is_outline {
                    [0x1E, 0x22, 0x2A]
                } else {
                    [0xE5, 0xE9, 0xF0]
                };
                blend_pixel(&mut canvas[y * size + x], color, alpha);
            }
        }
    }

    // 2. Draw button divider line & scroll wheel inside the mouse body.
    for y in 7..28 {
        for x in 10..43 {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let inside_body = sd_rounded_box(fx - body_cx, fy - body_cy, body_rx - 3.0, body_ry - 3.0, 12.0) < 0.0;
            if !inside_body {
                continue;
            }

            // Horizontal split under mouse buttons
            if (fy - 25.0).abs() < 1.1 {
                blend_pixel(&mut canvas[y * size + x], [0x5E, 0x66, 0x73], 0.85);
            }
            // Vertical split between left and right buttons
            if fy < 25.0 && (fx - body_cx).abs() < 1.1 {
                blend_pixel(&mut canvas[y * size + x], [0x5E, 0x66, 0x73], 0.85);
            }
            // Scroll wheel pill
            let wheel_d = sd_rounded_box(fx - body_cx, fy - 16.5, 2.8, 5.2, 2.5);
            if wheel_d < 1.0 {
                let alpha = (1.0 - wheel_d).clamp(0.0, 1.0);
                blend_pixel(&mut canvas[y * size + x], [0x2E, 0x34, 0x40], alpha);
            }
        }
    }

    // 3. Draw circular profile badge in bottom-right corner.
    let badge_cx = 44.5_f32;
    let badge_cy = 44.5_f32;
    let badge_r = 17.5_f32;
    let (br, bg, bb) = match active_profile_index {
        Some(idx) => PROFILE_COLORS[(idx as usize) % PROFILE_COLORS.len()],
        None => DISCONNECTED_COLOR,
    };

    for y in 24..size {
        for x in 24..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let dist = ((fx - badge_cx).hypot(fy - badge_cy)) - badge_r;
            if dist < 1.0 {
                let alpha = (1.0 - dist).clamp(0.0, 1.0);
                let color = if dist > -2.2 {
                    [0x1E, 0x22, 0x2A]
                } else {
                    [br, bg, bb]
                };
                blend_pixel(&mut canvas[y * size + x], color, alpha);
            }
        }
    }

    // 4. Draw crisp 5x7 glyph (scaled 3x = 15x21) centered in the badge.
    let ch = match active_profile_index {
        Some(idx) if idx < 9 => char::from_digit(idx + 1, 10).unwrap_or('?'),
        Some(_) => '+',
        None => '?',
    };
    draw_glyph(&mut canvas, size, ch, 37, 34, 3, [0xFF, 0xFF, 0xFF]);

    let mut data = Vec::with_capacity(size * size * 4);
    for px in canvas {
        data.extend_from_slice(&px);
    }

    Icon {
        width: ICON_SIZE,
        height: ICON_SIZE,
        data,
    }
}

fn sd_rounded_box(px: f32, py: f32, bx: f32, by: f32, r: f32) -> f32 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    let outside = qx.max(0.0).hypot(qy.max(0.0));
    let inside = qx.max(qy).min(0.0);
    outside + inside - r
}

fn blend_pixel(dst: &mut [u8; 4], src_rgb: [u8; 3], src_alpha: f32) {
    let sa = src_alpha.clamp(0.0, 1.0);
    let da = dst[0] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        return;
    }
    for i in 0..3 {
        let sc = src_rgb[i] as f32 / 255.0;
        let dc = dst[i + 1] as f32 / 255.0;
        let oc = (sc * sa + dc * da * (1.0 - sa)) / out_a;
        dst[i + 1] = (oc * 255.0).round().clamp(0.0, 255.0) as u8;
    }
    dst[0] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

fn draw_glyph(
    canvas: &mut [[u8; 4]],
    size: usize,
    ch: char,
    origin_x: usize,
    origin_y: usize,
    scale: usize,
    color: [u8; 3],
) {
    let bitmap = glyph_5x7(ch);
    for (row_idx, row) in bitmap.iter().enumerate() {
        for col_idx in 0..5 {
            if (row >> (4 - col_idx)) & 1 == 1 {
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = origin_x + col_idx * scale + dx;
                        let py = origin_y + row_idx * scale + dy;
                        if px < size && py < size {
                            canvas[py * size + px] = [0xFF, color[0], color[1], color[2]];
                        }
                    }
                }
            }
        }
    }
}

/// Bold 5x7 bitmap glyphs for digits 1-9, '+', and '?'.
fn glyph_5x7(ch: char) -> [u8; 7] {
    match ch {
        '1' => [
            0b00100,
            0b01100,
            0b10100,
            0b00100,
            0b00100,
            0b00100,
            0b11111,
        ],
        '2' => [
            0b01110,
            0b10001,
            0b00001,
            0b00110,
            0b01000,
            0b10000,
            0b11111,
        ],
        '3' => [
            0b01110,
            0b10001,
            0b00001,
            0b00110,
            0b00001,
            0b10001,
            0b01110,
        ],
        '4' => [
            0b00010,
            0b00110,
            0b01010,
            0b10010,
            0b11111,
            0b00010,
            0b00010,
        ],
        '5' => [
            0b11111,
            0b10000,
            0b11110,
            0b00001,
            0b00001,
            0b10001,
            0b01110,
        ],
        '6' => [
            0b01110,
            0b10000,
            0b11110,
            0b10001,
            0b10001,
            0b10001,
            0b01110,
        ],
        '7' => [
            0b11111,
            0b00001,
            0b00010,
            0b00100,
            0b01000,
            0b01000,
            0b01000,
        ],
        '8' => [
            0b01110,
            0b10001,
            0b10001,
            0b01110,
            0b10001,
            0b10001,
            0b01110,
        ],
        '9' => [
            0b01110,
            0b10001,
            0b10001,
            0b01111,
            0b00001,
            0b00010,
            0b01100,
        ],
        '+' => [
            0b00000,
            0b00100,
            0b00100,
            0b11111,
            0b00100,
            0b00100,
            0b00000,
        ],
        _ => [
            0b01110,
            0b10001,
            0b00010,
            0b00100,
            0b00100,
            0b00000,
            0b00100,
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_expected_argb32_dimensions() {
        let icon = render_profile_icon(Some(0));
        assert_eq!(icon.width, 64);
        assert_eq!(icon.height, 64);
        assert_eq!(icon.data.len(), 64 * 64 * 4);
        assert!(icon.data.iter().any(|&b| b != 0));
    }

    #[test]
    fn different_profiles_produce_distinct_icons() {
        let icon1 = render_profile_icon(Some(0));
        let icon2 = render_profile_icon(Some(1));
        let icon_none = render_profile_icon(None);
        assert_ne!(icon1.data, icon2.data);
        assert_ne!(icon1.data, icon_none.data);
    }
}
