//! Výpočty nad projektem: geometrie objektů (s mezipamětí), dráhy pro náhled i export.

use crate::gcode::{Chain, OpJob};
use crate::geom::{self, BBox, P, Poly, Shape, Xf};
use crate::model::{Obj, ObjKind, Op, OpKind, Project};
use crate::raster::{self, Gray};
use crate::text::{self, Fonts};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub struct ObjGeo {
    key: String,
    /// vektorové tvary v přirozených souřadnicích
    pub shapes: Arc<Vec<Shape>>,
    pub gray: Option<Arc<Gray>>,
    pub error: Option<String>,
    pub warnings: Vec<String>,
}

pub struct Engine {
    pub fonts: Fonts,
    pub geo: HashMap<u64, ObjGeo>,
    /// šrafy pro náhled: id → (klíč, úsečky ve strojových souřadnicích)
    hatch_cache: HashMap<u64, (String, Arc<Vec<[P; 2]>>, P)>,
}

/// px obrázku → mm v přirozené velikosti
pub const IMG_MM_PER_PX: f64 = 0.1;

impl Engine {
    pub fn new() -> Engine {
        Engine { fonts: Fonts::load_system(), geo: HashMap::new(), hatch_cache: HashMap::new() }
    }

    pub fn default_font_key(&self) -> String {
        let fam = ["DejaVu Sans", "Liberation Sans", "Noto Sans", "FreeSans"]
            .into_iter()
            .find(|f| self.fonts.families.iter().any(|g| g == f))
            .map(String::from)
            .or_else(|| self.fonts.families.first().cloned())
            .unwrap_or_default();
        text::font_key(&fam, "Regular")
    }

    /// Zajistí, že písmo textu je vložené v projektu (vezme ho ze systému).
    pub fn ensure_font(&self, proj: &mut Project, key: &str) -> bool {
        if proj.fonts.contains_key(key) {
            return true;
        }
        let (fam, style) = text::split_key(key);
        match self.fonts.load(&fam, &style) {
            Some(fd) => {
                proj.fonts.insert(key.to_string(), fd);
                true
            }
            None => false,
        }
    }

    /// Přepočítá geometrii změněných objektů a nastaví jim přirozenou velikost.
    pub fn update(&mut self, proj: &mut Project) {
        let tol = proj.machine.tol.max(0.001);
        // písma pro texty
        let keys: Vec<String> = proj
            .objects
            .iter()
            .filter_map(|o| if let ObjKind::Text(t) = &o.kind { Some(t.font.clone()) } else { None })
            .collect();
        for k in keys {
            self.ensure_font(proj, &k);
        }
        let ids: Vec<u64> = proj.objects.iter().map(|o| o.id).collect();
        self.geo.retain(|id, _| ids.contains(id));
        self.hatch_cache.retain(|id, _| ids.contains(id));
        for o in proj.objects.iter_mut() {
            let key = content_key(o, tol);
            let g = self.geo.entry(o.id).or_default();
            if g.key == key && o.nat.is_some() {
                continue;
            }
            *g = ObjGeo { key, ..Default::default() };
            match &o.kind {
                ObjKind::Text(t) => match proj.fonts.get(&t.font) {
                    Some(fd) => match text::layout(t, fd, tol) {
                        Ok(s) => g.shapes = Arc::new(s),
                        Err(e) => g.error = Some(e),
                    },
                    None => g.error = Some(format!("písmo „{}“ není k dispozici", t.font)),
                },
                ObjKind::Svg { data, .. } => match crate::svgimp::import(data, self.fonts.db.clone(), tol) {
                    Ok(r) => {
                        g.shapes = Arc::new(r.shapes);
                        g.warnings = r.warnings;
                    }
                    Err(e) => g.error = Some(e),
                },
                ObjKind::Image { data, .. } => match raster::decode(data) {
                    Ok(gr) => g.gray = Some(Arc::new(gr)),
                    Err(e) => g.error = Some(e),
                },
            }
            let nat = match &g.gray {
                Some(gr) => BBox { x0: 0.0, y0: 0.0, x1: gr.w as f64 * IMG_MM_PER_PX, y1: gr.h as f64 * IMG_MM_PER_PX },
                None => {
                    let b = geom::shapes_bbox(&g.shapes);
                    if b.is_empty() { BBox { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 } } else { b }
                }
            };
            // změna obsahu (např. přepsaný text): zachovat zvětšení, levý dolní roh zůstává
            o.nat = Some(nat);
        }
    }

    /// Tvary objektu ve strojových souřadnicích.
    pub fn world_shapes(&self, o: &Obj) -> Vec<Shape> {
        match self.geo.get(&o.id) {
            Some(g) => geom::transform_shapes(&g.shapes, &o.xform()),
            None => vec![],
        }
    }

    /// Šrafy pro náhled (s mezipamětí) a posun, o který je posunout (objekt se mezitím jen přesunul).
    /// `allow_compute=false` během tažení myší.
    pub fn preview_hatch(&mut self, o: &Obj, op: &Op, allow_compute: bool) -> Option<(Arc<Vec<[P; 2]>>, P)> {
        // klíč bez polohy: při posunu stačí šrafy posunout
        let key = format!(
            "{}|{:?}|{}|{}|{}|{}|{}|{:?}",
            self.geo.get(&o.id)?.key,
            o.nat.map(|b| (b.x0, b.y0, b.x1, b.y1)),
            o.sx,
            o.sy,
            o.rot,
            op.hatch,
            op.hatch_angle + op.inset * 1e3 + if op.hatch_auto { 1e6 } else { 0.0 },
            op.kind
        );
        if let Some((k, v, at)) = self.hatch_cache.get(&o.id) {
            if *k == key || !allow_compute {
                return Some((v.clone(), [o.x - at[0], o.y - at[1]]));
            }
        }
        if !allow_compute {
            return None;
        }
        let shapes = self.world_shapes(o);
        let inset = if op.kind == OpKind::FillOutline { op.inset } else { 0.0 };
        let angle = if op.hatch_auto { geom::auto_hatch_angle(&shapes, op.hatch_angle) } else { op.hatch_angle };
        let v = Arc::new(geom::hatch_fill(&shapes, op.hatch, angle, None, inset));
        self.hatch_cache.insert(o.id, (key, v.clone(), [o.x, o.y]));
        Some((v, [0.0, 0.0]))
    }

    /// Mřížka rastru a rozměry pro obrázek.
    pub fn raster_grid(&self, o: &Obj) -> Option<(raster::Grid, f64, f64)> {
        let ObjKind::Image { raster: rc, .. } = &o.kind else { return None };
        let g = self.geo.get(&o.id)?.gray.as_ref()?;
        let (w, h) = o.size();
        Some((raster::process(g, w, h, rc), w, h))
    }

    /// Všechny dráhy pro export, po operacích (v pořadí operací).
    pub fn jobs(&self, proj: &Project) -> (Vec<OpJob>, Vec<String>) {
        let m = &proj.machine;
        let mut warnings = Vec::new();
        let mut jobs = Vec::new();
        let mut cur: P = [0.0, 0.0];
        for (oi, op) in proj.ops.iter().enumerate() {
            if !op.enabled {
                continue;
            }
            let objs: Vec<&Obj> = proj.objects.iter().filter(|o| o.visible && o.op == oi).collect();
            if objs.is_empty() {
                continue;
            }
            let mut chains: Vec<Chain> = Vec::new();
            if op.kind == OpKind::Raster {
                for o in &objs {
                    let Some((grid, w, h)) = self.raster_grid(o) else {
                        if !o.is_image() {
                            warnings.push(format!("„{}“ není bitmapa – operace „{}“ je rastrová, objekt se vynechá.", o.name, op.name));
                        }
                        continue;
                    };
                    let ObjKind::Image { raster: rc, .. } = &o.kind else { continue };
                    let place = place_xf(o);
                    for c in raster::to_chains(&grid, w, h, op.min_power, op.power, rc, o.sx < 0.0, o.sy < 0.0) {
                        chains.push(Chain { pts: c.pts.iter().map(|p| place.apply(*p)).collect(), pw: Some(c.pw) });
                    }
                }
            } else {
                let mut shapes: Vec<Shape> = Vec::new();
                for o in &objs {
                    if o.is_image() {
                        warnings.push(format!("Bitmapa „{}“ má vektorovou operaci „{}“ – vynechá se.", o.name, op.name));
                        continue;
                    }
                    shapes.extend(self.world_shapes(o));
                }
                // výplň nejdřív (vlastní výkon a rychlost), obrys nakonec – začistí okraje
                if matches!(op.kind, OpKind::Fill | OpKind::FillOutline) {
                    let inset = if op.kind == OpKind::FillOutline { op.inset } else { 0.0 };
                    let angle = if op.hatch_auto { geom::auto_hatch_angle(&shapes, op.hatch_angle) } else { op.hatch_angle };
                    let fill: Vec<Chain> = if op.hatch_rows {
                        geom::hatch_scan(&shapes, op.hatch, angle, inset, op.hatch_join, op.hatch_over, cur)
                            .into_iter()
                            .map(|(pts, on)| Chain { pts, pw: Some(on.iter().map(|b| if *b { op.fill_power } else { 0.0 }).collect()) })
                            .collect()
                    } else {
                        geom::hatch_fill(&shapes, op.hatch, angle, Some(cur), inset)
                            .into_iter()
                            .map(|[a, b]| Chain { pts: vec![a, b], pw: None })
                            .collect()
                    };
                    let fill = clamp_overscan(fill, m.area_w, m.area_h);
                    if let Some(c) = fill.last() {
                        cur = *c.pts.last().unwrap();
                    }
                    if !fill.is_empty() {
                        let name = if op.kind == OpKind::FillOutline { format!("{} - výplň", op.name) } else { op.name.clone() };
                        let fop = Op { name, power: op.fill_power, speed: op.fill_speed, ..op.clone() };
                        jobs.push(OpJob { op: fop, chains: fill });
                    }
                }
                if matches!(op.kind, OpKind::Outline | OpKind::FillOutline) {
                    let polys: Vec<Poly> = shapes
                        .into_iter()
                        .flat_map(|s| s.polys)
                        .filter(|p| p.pts.len() >= 2)
                        .map(|p| Poly { pts: geom::simplify(&p.pts, m.tol * 0.25), closed: p.closed })
                        .collect();
                    let polys = if m.optimize { geom::order_paths(polys, cur) } else { polys };
                    for p in polys {
                        chains.push(Chain { pts: p.pts, pw: None });
                    }
                }
            }
            if let Some(c) = chains.last() {
                cur = *c.pts.last().unwrap();
            }
            if !chains.is_empty() {
                let name = if op.kind == OpKind::FillOutline { format!("{} - obrys", op.name) } else { op.name.clone() };
                jobs.push(OpJob { op: Op { name, ..op.clone() }, chains });
            }
        }
        // zrcadlení pro zadní stranu: kolem svislé osy středu práce
        if m.mirror_x {
            if let Some(b) = jobs_bbox(&jobs) {
                let s = b.x0 + b.x1;
                for j in jobs.iter_mut() {
                    for c in j.chains.iter_mut() {
                        for p in c.pts.iter_mut() {
                            p[0] = s - p[0];
                        }
                    }
                }
            }
        }
        (jobs, warnings)
    }
}

/// Nájezdy (body s vypnutým laserem) nesmí vyjet za nulu ani za pracovní plochu –
/// LinuxCNC by kvůli softwarovým limitům program odmítl. Pálené body se nemění.
fn clamp_overscan(chains: Vec<Chain>, area_w: f64, area_h: f64) -> Vec<Chain> {
    let mut burn = BBox::empty();
    for c in &chains {
        if let Some(pw) = &c.pw {
            for i in 1..c.pts.len() {
                if pw[i] > 0.0 {
                    burn.add(c.pts[i - 1]);
                    burn.add(c.pts[i]);
                }
            }
        }
    }
    if burn.is_empty() {
        return chains;
    }
    let (x0, y0) = (burn.x0.min(0.0), burn.y0.min(0.0));
    let (x1, y1) = (burn.x1.max(area_w), burn.y1.max(area_h));
    chains
        .into_iter()
        .map(|mut c| {
            for p in c.pts.iter_mut() {
                p[0] = p[0].clamp(x0, x1);
                p[1] = p[1].clamp(y0, y1);
            }
            c
        })
        .collect()
}

pub fn jobs_bbox(jobs: &[OpJob]) -> Option<BBox> {
    let mut b = BBox::empty();
    for j in jobs {
        for c in &j.chains {
            for p in &c.pts {
                b.add(*p);
            }
        }
    }
    if b.is_empty() { None } else { Some(b) }
}

/// Otočení a posun pro souřadnice už zvětšeného objektu (0..w × 0..h).
pub fn place_xf(o: &Obj) -> Xf {
    let (w, h) = o.size();
    let (c, s) = (o.rot.to_radians().cos(), o.rot.to_radians().sin());
    let (cx, cy) = (w / 2.0, h / 2.0);
    Xf([c, s, -s, c, cx - c * cx + s * cy + o.x, cy - s * cx - c * cy + o.y])
}

fn content_key(o: &Obj, tol: f64) -> String {
    match &o.kind {
        ObjKind::Text(t) => format!("T|{}|{}|{}|{}|{}|{:?}|{tol}", t.text, t.font, t.size, t.spacing, t.line_height, t.align),
        ObjKind::Svg { data, .. } => format!("S|{:p}|{}|{tol}", Arc::as_ptr(data), data.len()),
        ObjKind::Image { data, .. } => format!("I|{:p}|{}", Arc::as_ptr(data), data.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::*;

    #[test]
    fn end_to_end() {
        let mut eng = Engine::new();
        let mut p = Project::default();
        // SVG z Inkscapu v mm: obdélník 20×10 mm
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="100mm" height="50mm" viewBox="0 0 100 50">
            <g transform="translate(5,0)"><rect x="10" y="10" width="20" height="10" fill="none" stroke="black"/></g></svg>"#;
        p.objects.push(Obj { id: 1, name: "r".into(), kind: ObjKind::Svg { data: Arc::new(svg.to_vec()), file: "r.svg".into() }, op: 1, ..Obj::default() });
        let font = eng.default_font_key();
        p.objects.push(Obj {
            id: 2,
            name: "t".into(),
            kind: ObjKind::Text(TextCfg { text: "Ahoj Žluťoučký".into(), font, size: 10.0, ..TextCfg::default() }),
            x: 0.0,
            y: 30.0,
            op: 0,
            ..Obj::default()
        });
        // bitmapa 20×10 px, levá půlka černá
        let mut img = image::GrayImage::new(20, 10);
        for (x, _, px) in img.enumerate_pixels_mut() {
            px.0 = [if x < 10 { 0 } else { 255 }];
        }
        let mut png = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        p.objects.push(Obj {
            id: 3,
            name: "i".into(),
            kind: ObjKind::Image { data: Arc::new(png), file: "i.png".into(), raster: RasterCfg { interval: 0.5, overscan: 0.0, ..RasterCfg::default() } },
            x: 50.0,
            y: 0.0,
            op: 2,
            ..Obj::default()
        });
        eng.update(&mut p);
        for o in &p.objects {
            assert!(eng.geo[&o.id].error.is_none(), "{:?}", eng.geo[&o.id].error);
        }
        let (w, h) = p.objects[0].size();
        assert!((w - 20.0).abs() < 0.01 && (h - 10.0).abs() < 0.01, "svg {w}×{h}");
        let (tw, th) = p.objects[1].size();
        assert!(tw > 40.0 && th > 7.0 && th < 15.0, "text {tw}×{th}");
        let (iw, ih) = p.objects[2].size();
        assert!((iw - 2.0).abs() < 1e-9 && (ih - 1.0).abs() < 1e-9);

        let (jobs, warns) = eng.jobs(&p);
        assert!(warns.is_empty(), "{warns:?}");
        // text (výplň + obrys) = 2 průjezdy, SVG obrys, rastr
        assert_eq!(jobs.len(), 4);
        assert_eq!((jobs[0].op.power, jobs[0].op.speed), (40.0, 2000.0), "výplň textu");
        assert_eq!((jobs[1].op.power, jobs[1].op.speed), (50.0, 1000.0), "obrys textu");
        // řádkové šrafy: text na jednom řádku = pár souvislých drah, ne stovky čárek
        assert!(jobs[0].chains.len() < 10, "{} drah", jobs[0].chains.len());
        assert!(jobs[0].chains.iter().all(|c| c.pw.is_some()));
        // rastr: 2 řádky po 0,5 mm, pálí se jen levá půlka (0..1 mm)
        let r = &jobs[3];
        assert_eq!(r.chains.len(), 2);
        for c in &r.chains {
            let xs: Vec<f64> = c.pts.iter().map(|p| p[0]).collect();
            assert!(xs.iter().all(|x| (50.0 - 1e-9..=51.0 + 1e-9).contains(x)), "{xs:?}");
        }
        let g = crate::gcode::build(&jobs, &p.machine, "test");
        assert!(g.text.contains("M67 E0 Q0.6"), "výkon rastru");
        assert!(g.text.contains("(===== Text - vypln =====)\nG0"), "{}", &g.text[..600]);
        assert!(g.text.contains("( Text - vypln: 40% Q0.4 F2000 x1)"));
        assert!(g.text.contains("( Text - obrys: 50% Q0.5 F1000 x1)"));
        let bb = jobs_bbox(&jobs).unwrap();
        assert!(bb.x0 >= -1e-6 && bb.y0 >= -3.0, "{bb:?}");
    }
}

#[cfg(test)]
mod demo {
    use super::*;
    use crate::model::*;
    /// LE_DEMO=cesta.lep LE_IMG=foto.png LE_SVG=kresba.svg cargo test demo_project -- --ignored
    #[test]
    #[ignore]
    fn demo_project() {
        let eng = Engine::new();
        let mut p = Project::default();
        let font = eng.default_font_key();
        p.objects.push(Obj {
            id: 1,
            name: "nápis".into(),
            kind: ObjKind::Text(TextCfg { text: "Dílna u Petra\nŽluťoučký kůň".into(), font, size: 12.0, align: Align::Center, ..TextCfg::default() }),
            x: 10.0,
            y: 80.0,
            op: 0,
            ..Obj::default()
        });
        let img = std::fs::read(std::env::var("LE_IMG").unwrap()).unwrap();
        p.objects.push(Obj { id: 2, name: "foto".into(), kind: ObjKind::Image { data: Arc::new(img), file: "foto".into(), raster: RasterCfg::default() }, x: 120.0, y: 10.0, sx: 0.3, sy: 0.3, op: 2, ..Obj::default() });
        let svg = std::fs::read(std::env::var("LE_SVG").unwrap()).unwrap();
        p.objects.push(Obj { id: 3, name: "kresba".into(), kind: ObjKind::Svg { data: Arc::new(svg), file: "kresba.svg".into() }, x: 20.0, y: 10.0, sx: 2.0, sy: 2.0, rot: 15.0, op: 1, ..Obj::default() });
        p.next_id = 4;
        std::fs::write(std::env::var("LE_DEMO").unwrap(), p.to_json()).unwrap();
    }
}

#[cfg(test)]
mod diag {
    use super::*;
    #[test]
    #[ignore]
    fn diag_project() {
        let s = std::fs::read_to_string(std::env::var("LE_P").unwrap()).unwrap();
        let mut p = Project::from_json(&s).unwrap();
        let mut e = Engine::new();
        e.update(&mut p);
        for o in &p.objects {
            let g = &e.geo[&o.id];
            let (w, h) = o.size();
            let c = [o.x + w / 2.0, o.y + h / 2.0];
            println!("{} nat={:?} size={w:.2}x{h:.2} contains_center={} err={:?} shapes={}", o.name, o.nat, o.contains(c), g.error, g.shapes.len());
            let b = crate::geom::shapes_bbox(&e.world_shapes(o));
            println!("   world shapes bbox {:?}  obj bbox {:?}", b, o.world_bbox());
        }
    }
}
