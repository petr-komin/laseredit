//! Import SVG přes usvg: transformace, styly, <use>, text (převede se na křivky systémovými písmy).
//! Výsledek: tvary v mm, osa Y nahoru.

use crate::geom::{PathFlattener, Shape};
use std::sync::Arc;
use usvg::tiny_skia_path::PathSegment;

const PX_TO_MM: f64 = 25.4 / 96.0;

pub struct SvgResult {
    pub shapes: Vec<Shape>,
    pub warnings: Vec<String>,
}

pub fn import(data: &[u8], fontdb: Arc<fontdb::Database>, tol: f64) -> Result<SvgResult, String> {
    let opt = usvg::Options { fontdb, ..Default::default() };
    let tree = usvg::Tree::from_data(data, &opt).map_err(|e| format!("SVG nejde načíst: {e}"))?;
    let mut out = SvgResult { shapes: vec![], warnings: vec![] };
    let mut images = 0;
    walk(tree.root(), tol, &mut out, &mut images);
    if images > 0 {
        out.warnings.push(format!("SVG obsahuje {images} vložených obrázků – ty se nepřenesou, vlož je zvlášť jako bitmapu."));
    }
    if out.shapes.is_empty() {
        out.warnings.push("V SVG nejsou žádné křivky.".into());
    }
    Ok(out)
}

fn walk(g: &usvg::Group, tol: f64, out: &mut SvgResult, images: &mut usize) {
    for node in g.children() {
        match node {
            usvg::Node::Group(gg) => walk(gg, tol, out, images),
            usvg::Node::Path(p) => {
                if !p.is_visible() || (p.fill().is_none() && p.stroke().is_none()) {
                    continue;
                }
                let t = p.abs_transform();
                let tr = |pt: usvg::tiny_skia_path::Point| -> [f64; 2] {
                    let x = (t.sx * pt.x + t.kx * pt.y + t.tx) as f64;
                    let y = (t.ky * pt.x + t.sy * pt.y + t.ty) as f64;
                    [x * PX_TO_MM, -y * PX_TO_MM]
                };
                let mut f = PathFlattener::new(tol);
                for seg in p.data().segments() {
                    match seg {
                        PathSegment::MoveTo(a) => f.move_to(tr(a)),
                        PathSegment::LineTo(a) => f.line_to(tr(a)),
                        PathSegment::QuadTo(c, a) => f.quad_to(tr(c), tr(a)),
                        PathSegment::CubicTo(c1, c2, a) => f.cubic_to(tr(c1), tr(c2), tr(a)),
                        PathSegment::Close => f.close(),
                    }
                }
                let polys = f.finish();
                if !polys.is_empty() {
                    let evenodd = p.fill().map(|f| f.rule() == usvg::FillRule::EvenOdd).unwrap_or(false);
                    out.shapes.push(Shape { polys, evenodd });
                }
            }
            usvg::Node::Text(t) => walk(t.flattened(), tol, out, images),
            usvg::Node::Image(_) => *images += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    /// LE_SVG="a.svg b.svg" cargo test svg_files -- --ignored --nocapture
    #[test]
    #[ignore]
    fn svg_files() {
        let fonts = crate::text::Fonts::load_system();
        for f in std::env::var("LE_SVG").unwrap_or_default().split_whitespace() {
            let data = std::fs::read(f).unwrap();
            let t = std::time::Instant::now();
            match super::import(&data, fonts.db.clone(), 0.02) {
                Ok(r) => {
                    let b = crate::geom::shapes_bbox(&r.shapes);
                    let pts: usize = r.shapes.iter().flat_map(|s| &s.polys).map(|p| p.pts.len()).sum();
                    println!("{f}: {} tvarů, {pts} bodů, kresba {:.2} × {:.2} mm, {:?} {:?}", r.shapes.len(), b.w(), b.h(), t.elapsed(), r.warnings);
                }
                Err(e) => println!("{f}: CHYBA {e}"),
            }
        }
    }
}
