//! Suzu's icon, drawn from lines so that it is sharp at every size.

/// "Sn" on a black tile, on a grid of 16.
const LETTERS: [&[[f32; 2]]; 3] = [
    &[
        [7.0, 5.2],
        [6.2, 4.3],
        [4.9, 4.0],
        [3.6, 4.4],
        [3.1, 5.6],
        [3.7, 6.9],
        [5.1, 7.7],
        [6.6, 8.6],
        [7.1, 10.0],
        [6.5, 11.4],
        [5.0, 12.0],
        [3.6, 11.6],
        [2.8, 10.6],
    ],
    &[[9.3, 6.6], [9.3, 12.0]],
    &[
        [9.3, 8.4],
        [10.1, 7.0],
        [11.3, 6.6],
        [12.5, 7.1],
        [12.9, 8.3],
        [12.9, 12.0],
    ],
];

pub fn draw_icon(size: u32, on: bool, warn: bool) -> Vec<u8> {
    let scale = 16.0 / size as f32;
    let letters = if on { 243.0 } else { 120.0 };
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let at = [(x as f32 + 0.5) * scale, (y as f32 + 0.5) * scale];
            // How much of the pixel is covered, from the distance to an edge.
            let cover = |distance: f32| (0.5 - distance / scale).clamp(0.0, 1.0);
            let mut color = [0.0_f32; 3];
            let mut mix = |to: [f32; 3], part: f32| {
                for (c, to) in color.iter_mut().zip(to) {
                    *c += (to - *c) * part;
                }
            };
            let tile = rounded_box(at, 8.0, 3.0);
            // A thin edge, to stand out on a black taskbar.
            mix([62.0, 62.0, 66.0], cover(-tile - 0.8));
            let stroke = LETTERS
                .iter()
                .flat_map(|line| line.windows(2))
                .map(|ends| to_segment(at, ends[0], ends[1]))
                .fold(f32::MAX, f32::min);
            mix([letters; 3], cover(stroke - 0.72));
            if warn {
                let dot = distance(at, [13.0, 3.0]);
                mix([0.0; 3], cover(dot - 3.2));
                mix([245.0, 177.0, 76.0], cover(dot - 2.2));
            }
            pixels.extend(color.map(|c| c.round() as u8));
            pixels.push((cover(tile) * 255.0).round() as u8);
        }
    }
    pixels
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Negative inside a box around the middle of the grid.
fn rounded_box(at: [f32; 2], half: f32, radius: f32) -> f32 {
    let [x, y] = at.map(|v| (v - 8.0).abs() - half + radius);
    x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - radius
}

fn to_segment(at: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let along = (at[0] - a[0]) * dx + (at[1] - a[1]) * dy;
    let t = (along / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    distance(at, [a[0] + t * dx, a[1] + t * dy])
}

const FIFTY: [&[[f32; 2]]; 2] = [
    &[
        [1.7, 0.0],
        [0.2, 0.0],
        [0.1, 1.3],
        [0.9, 1.1],
        [1.6, 1.4],
        [1.8, 2.0],
        [1.5, 2.7],
        [0.8, 3.0],
        [0.0, 2.7],
    ],
    &[
        [3.7, 0.0],
        [4.4, 0.4],
        [4.7, 1.5],
        [4.4, 2.6],
        [3.7, 3.0],
        [3.0, 2.6],
        [2.7, 1.5],
        [3.0, 0.4],
        [3.7, 0.0],
    ],
];

/// The program's own icon: an element's tile in tin, on black. Below 48 pixels
/// only the letters are readable.
pub fn draw_app_icon(size: u32) -> Vec<u8> {
    if size < 48 {
        return draw_icon(size, true, false);
    }
    let letters = LETTERS.map(smooth);
    let fifty = FIFTY.map(smooth);
    let scale = 16.0 / size as f32;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let at = [(x as f32 + 0.5) * scale, (y as f32 + 0.5) * scale];
            let cover = |distance: f32| (0.5 - distance / scale).clamp(0.0, 1.0);
            let shine = 250.0 - 3.4 * (at[0] + at[1] - 5.0).max(0.0);
            // Letters begin at `start` and are drawn at `zoom` times their size.
            let ink = |lines: &[Vec<[f32; 2]>], start: [f32; 2], zoom: f32, half: f32| {
                let at = [(at[0] - start[0]) / zoom, (at[1] - start[1]) / zoom];
                let nearest = lines
                    .iter()
                    .flat_map(|line| line.windows(2))
                    .map(|ends| to_segment(at, ends[0], ends[1]))
                    .fold(f32::MAX, f32::min);
                cover((nearest - half) * zoom)
            };
            let mut dark = ink(&letters, [2.35, 3.05], 0.72, 0.95);
            if size >= 64 {
                dark = dark.max(ink(&fifty, [3.9, 3.75], 0.36, 0.28));
            }
            let color = shine * cover(rounded_box(at, 5.6, 1.9)) * (1.0 - dark);
            pixels.extend([color.round() as u8; 3]);
            pixels.push((cover(rounded_box(at, 8.0, 3.6)) * 255.0).round() as u8);
        }
    }
    pixels
}

/// A curve through all the points (Catmull-Rom). Corners show at large sizes.
fn smooth(line: &[[f32; 2]]) -> Vec<[f32; 2]> {
    const STEPS: usize = 6;
    let last = line.len() - 1;
    let mut out = vec![line[0]];
    for i in 0..last {
        let around = [i.saturating_sub(1), i, i + 1, (i + 2).min(last)].map(|at| line[at]);
        for step in 1..=STEPS {
            let t = step as f32 / STEPS as f32;
            out.push([0, 1].map(|axis| {
                let [a, b, c, d] = around.map(|point| point[axis]);
                let bend = 2.0 * a - 5.0 * b + 4.0 * c - d;
                let twist = 3.0 * (b - c) + d - a;
                b + 0.5 * t * (c - a + t * (bend + t * twist))
            }));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::IconData;
    use eframe::icon_data::IconDataExt;

    /// Uncompressed, as older parts of Windows want small icons.
    fn bitmap(size: u32, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(40_u32.to_le_bytes());
        out.extend(size.to_le_bytes());
        // Twice the height: a mask follows, all zero as alpha does its work.
        out.extend((size * 2).to_le_bytes());
        out.extend(1_u16.to_le_bytes());
        out.extend(32_u16.to_le_bytes());
        out.extend([0; 24]);
        for row in pixels.chunks_exact(size as usize * 4).rev() {
            for p in row.as_chunks::<4>().0 {
                out.extend([p[2], p[1], p[0], p[3]]);
            }
        }
        out.resize(out.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
        out
    }

    fn icon_file() -> Vec<u8> {
        let sizes = [16_u32, 20, 24, 32, 40, 48, 64, 128, 256];
        let images = sizes.map(|size| {
            let rgba = draw_app_icon(size);
            if size < 128 {
                return bitmap(size, &rgba);
            }
            let (width, height) = (size, size);
            IconData {
                rgba,
                width,
                height,
            }
            .to_png_bytes()
            .unwrap()
        });
        let mut out = vec![0, 0, 1, 0, sizes.len() as u8, 0];
        let mut offset = (6 + 16 * sizes.len()) as u32;
        for (size, image) in sizes.iter().zip(&images) {
            // 256 does not fit, and is written as 0.
            out.extend([*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
            out.extend((image.len() as u32).to_le_bytes());
            out.extend(offset.to_le_bytes());
            offset += image.len() as u32;
        }
        out.extend(images.concat());
        out
    }

    /// Set `SUZU_WRITE_ICON` to write it after changing the drawing.
    #[test]
    fn the_icon_file_shows_the_current_drawing() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/suzu.ico");
        let now = icon_file();
        if std::env::var_os("SUZU_WRITE_ICON").is_some() {
            std::fs::write(path, &now).unwrap();
        }
        assert!(
            std::fs::read(path).unwrap() == now,
            "assets/suzu.ico is old"
        );
    }
}
