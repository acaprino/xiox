//! `--screenshot`: draws what the command line prints into a PNG (terminal-style picture),
//! so automated checks get an image without the tool ever opening a window.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};
use std::path::Path;

pub type Rgb = [u8; 3];
pub const FG: Rgb = [0xd8, 0xde, 0xe9];
pub const DIM: Rgb = [0x7d, 0x88, 0xa3];
pub const GREEN: Rgb = [0x3c, 0xcf, 0x8a];
pub const YELLOW: Rgb = [0xf2, 0xc1, 0x4e];
pub const BLUE: Rgb = [0x6c, 0xb0, 0xff];
pub const RED: Rgb = [0xf0, 0x6a, 0x6a];
const BG: Rgb = [0x16, 0x1b, 0x27];
const BAR: Rgb = [0x22, 0x29, 0x3a];

#[derive(Default, Clone)]
pub struct Line(pub Vec<(String, Rgb)>);

impl Line {
    pub fn plain(s: impl Into<String>, c: Rgb) -> Self {
        Line(vec![(s.into(), c)])
    }
    pub fn push(mut self, s: impl Into<String>, c: Rgb) -> Self {
        self.0.push((s.into(), c));
        self
    }
}

pub fn render(lines: &[Line], title: &str, path: &Path) -> std::io::Result<()> {
    let (w, h) = (1180usize, 760usize);
    let mut px = vec![0u8; w * h * 4];
    let fill = |px: &mut Vec<u8>, x0: usize, y0: usize, x1: usize, y1: usize, c: Rgb| {
        for y in y0..y1.min(h) {
            for x in x0..x1.min(w) {
                let i = (y * w + x) * 4;
                px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
    };
    fill(&mut px, 0, 0, w, h, BG);
    fill(&mut px, 0, 0, w, 34, BAR);
    let font = FontRef::try_from_slice(epaint_default_fonts::HACK_REGULAR)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    // window dots
    for (i, c) in [RED, YELLOW, GREEN].iter().enumerate() {
        let cx = 20.0 + i as f32 * 20.0;
        for y in 10..24 {
            for x in (cx as usize - 7)..(cx as usize + 7) {
                let d = ((x as f32 - cx).powi(2) + (y as f32 - 17.0).powi(2)).sqrt();
                if d < 6.0 {
                    let i = (y * w + x) * 4;
                    px[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
        }
    }
    let draw = |px: &mut Vec<u8>, text: &str, x: f32, y: f32, size: f32, c: Rgb| -> f32 {
        let scale = PxScale::from(size);
        let sf = font.as_scaled(scale);
        let mut cx = x;
        for ch in text.chars() {
            let id = sf.glyph_id(ch);
            let g = id.with_scale_and_position(scale, point(cx, y + sf.ascent()));
            if let Some(o) = font.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|gx, gy, cov| {
                    let xx = b.min.x as i32 + gx as i32;
                    let yy = b.min.y as i32 + gy as i32;
                    if xx >= 0 && yy >= 0 && (xx as usize) < w && (yy as usize) < h {
                        let i = (yy as usize * w + xx as usize) * 4;
                        for k in 0..3 {
                            let bg = px[i + k] as f32;
                            px[i + k] = (bg + (c[k] as f32 - bg) * cov.min(1.0)) as u8;
                        }
                    }
                });
            }
            cx += sf.h_advance(id);
        }
        cx
    };
    let tw = title.chars().count() as f32 * 7.8;
    draw(&mut px, title, (w as f32 - tw) / 2.0, 9.0, 13.0, DIM);
    let line_h = 19.0;
    let mut y = 46.0;
    for l in lines {
        if y + line_h > h as f32 - 6.0 {
            break;
        }
        let mut x = 16.0;
        for (s, c) in &l.0 {
            x = draw(&mut px, s, x, y, 14.0, *c);
        }
        y += line_h;
    }
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut enc = png::Encoder::new(f, w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().map_err(|e| std::io::Error::other(e.to_string()))?;
    wr.write_image_data(&px).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(())
}
