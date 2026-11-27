//! Text → křivky: písma TTF/OTF ze systému (fontdb), sazba rustybuzz (kerning, ligatury),
//! obrysy znaků přes ttf-parser. Použité písmo se ukládá do projektu (FontData).

use crate::geom::{PathFlattener, Shape};
use crate::model::{Align, FontData, TextCfg};
use rustybuzz::ttf_parser;
use std::sync::Arc;

pub const STYLES: [&str; 4] = ["Regular", "Bold", "Italic", "Bold Italic"];

pub struct Fonts {
    pub db: Arc<fontdb::Database>,
    pub families: Vec<String>,
}

impl Fonts {
    pub fn load_system() -> Fonts {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        // výchozí rodiny pro text v SVG
        db.set_sans_serif_family("DejaVu Sans");
        db.set_serif_family("DejaVu Serif");
        db.set_monospace_family("DejaVu Sans Mono");
        let mut families: Vec<String> = db
            .faces()
            .filter_map(|f| f.families.first().map(|(n, _)| n.clone()))
            .collect();
        families.sort_by_key(|a| a.to_lowercase());
        families.dedup();
        Fonts { db: Arc::new(db), families }
    }

    /// Najde písmo v systému a vrátí jeho data (k vložení do projektu).
    pub fn load(&self, family: &str, style: &str) -> Option<FontData> {
        let bold = style.contains("Bold");
        let italic = style.contains("Italic");
        let fams = [fontdb::Family::Name(family)];
        let q = fontdb::Query {
            families: &fams,
            weight: if bold { fontdb::Weight::BOLD } else { fontdb::Weight::NORMAL },
            style: if italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
            stretch: fontdb::Stretch::Normal,
        };
        let id = self.db.query(&q)?;
        let (data, index) = self.db.with_face_data(id, |d, i| (d.to_vec(), i))?;
        Some(FontData { family: family.to_string(), index, data: Arc::new(data) })
    }
}

pub fn font_key(family: &str, style: &str) -> String {
    format!("{family}|{style}")
}

pub fn split_key(key: &str) -> (String, String) {
    match key.split_once('|') {
        Some((f, s)) => (f.to_string(), s.to_string()),
        None => (key.to_string(), "Regular".to_string()),
    }
}

struct GlyphBuilder<'a> {
    f: &'a mut PathFlattener,
    scale: f64,
    dx: f64,
    dy: f64,
}

impl GlyphBuilder<'_> {
    fn p(&self, x: f32, y: f32) -> [f64; 2] {
        [self.dx + x as f64 * self.scale, self.dy + y as f64 * self.scale]
    }
}

impl ttf_parser::OutlineBuilder for GlyphBuilder<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.f.move_to(p);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.p(x, y);
        self.f.line_to(p);
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (c, p) = (self.p(x1, y1), self.p(x, y));
        self.f.quad_to(c, p);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let (c1, c2, p) = (self.p(x1, y1), self.p(x2, y2), self.p(x, y));
        self.f.cubic_to(c1, c2, p);
    }
    fn close(&mut self) {
        self.f.close();
    }
}

/// Vysází text. Účaří prvního řádku je y = 0, další řádky pod ním. Jeden znak = jeden tvar.
pub fn layout(cfg: &TextCfg, font: &FontData, tol: f64) -> Result<Vec<Shape>, String> {
    let face = rustybuzz::Face::from_slice(&font.data, font.index).ok_or("písmo nejde načíst")?;
    let upem = face.units_per_em() as f64;
    let scale = cfg.size / upem;
    let mut shapes = Vec::new();
    let lines: Vec<&str> = cfg.text.split('\n').collect();
    // šířky řádků kvůli zarovnání
    let mut shaped = Vec::new();
    for line in &lines {
        let mut buf = rustybuzz::UnicodeBuffer::new();
        buf.push_str(line.trim_end_matches('\r'));
        let gb = rustybuzz::shape(&face, &[], buf);
        let mut width = 0.0;
        let n = gb.glyph_positions().len();
        for (i, p) in gb.glyph_positions().iter().enumerate() {
            width += p.x_advance as f64 * scale + if i + 1 < n { cfg.spacing } else { 0.0 };
        }
        shaped.push((gb, width));
    }
    let max_w = shaped.iter().map(|s| s.1).fold(0.0, f64::max);
    for (li, (gb, width)) in shaped.iter().enumerate() {
        let base_y = -(li as f64) * cfg.size * cfg.line_height;
        let mut pen = match cfg.align {
            Align::Left => 0.0,
            Align::Center => (max_w - width) / 2.0,
            Align::Right => max_w - width,
        };
        for (info, pos) in gb.glyph_infos().iter().zip(gb.glyph_positions()) {
            let mut f = PathFlattener::new(tol);
            {
                let mut b = GlyphBuilder {
                    f: &mut f,
                    scale,
                    dx: pen + pos.x_offset as f64 * scale,
                    dy: base_y + pos.y_offset as f64 * scale,
                };
                face.outline_glyph(ttf_parser::GlyphId(info.glyph_id as u16), &mut b);
            }
            let polys = f.finish();
            if !polys.is_empty() {
                shapes.push(Shape { polys, evenodd: false });
            }
            pen += pos.x_advance as f64 * scale + cfg.spacing;
        }
    }
    Ok(shapes)
}
