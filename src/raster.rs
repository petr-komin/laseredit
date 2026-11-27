//! Rastrové gravírování (port core-raster.js): obrázek → šedá → mřížka pálení → řádky s výkonem na úsek.

use crate::geom::P;
use crate::model::{Dither, RasterCfg};

/// Šedá 0..1 (0 = bílá/nepálit, 1 = černá/plný výkon)
pub struct Gray {
    pub w: usize,
    pub h: usize,
    pub v: Vec<f32>,
}

pub fn decode(data: &[u8]) -> Result<Gray, String> {
    let img = image::load_from_memory(data).map_err(|e| format!("obrázek nejde načíst: {e}"))?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width() as usize, rgba.height() as usize);
    let mut v = Vec::with_capacity(w * h);
    for px in rgba.pixels() {
        let [r, g, b, a] = px.0;
        let a = a as f32 / 255.0;
        let lum = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) / 255.0;
        v.push(1.0 - (lum * a + (1.0 - a))); // průhledné = bílé
    }
    Ok(Gray { w, h, v })
}

/// box filtr – průměr plochy (nevzniká šum)
fn resample(src: &Gray, cols: usize, rows: usize) -> Vec<f32> {
    let (w, h) = (src.w as f64, src.h as f64);
    let mut out = vec![0.0f32; cols * rows];
    for r in 0..rows {
        let y0 = r as f64 * h / rows as f64;
        let y1 = (r + 1) as f64 * h / rows as f64;
        let iy0 = y0.floor() as usize;
        let iy1 = ((y1.ceil() as usize).saturating_sub(1)).min(src.h - 1);
        for c in 0..cols {
            let x0 = c as f64 * w / cols as f64;
            let x1 = (c + 1) as f64 * w / cols as f64;
            let ix0 = x0.floor() as usize;
            let ix1 = ((x1.ceil() as usize).saturating_sub(1)).min(src.w - 1);
            let (mut sum, mut wsum) = (0.0f64, 0.0f64);
            for y in iy0..=iy1 {
                let fy = ((y + 1) as f64).min(y1) - (y as f64).max(y0);
                if fy <= 0.0 {
                    continue;
                }
                let row = &src.v[y * src.w..];
                for x in ix0..=ix1 {
                    let fx = ((x + 1) as f64).min(x1) - (x as f64).max(x0);
                    if fx <= 0.0 {
                        continue;
                    }
                    sum += row[x] as f64 * fx * fy;
                    wsum += fx * fy;
                }
            }
            out[r * cols + c] = if wsum > 0.0 { (sum / wsum) as f32 } else { 0.0 };
        }
    }
    out
}

fn adjust(v: &mut [f32], o: &RasterCfg) {
    let gamma = if o.gamma > 0.0 { o.gamma } else { 1.0 } as f32;
    let br = (o.brightness / 100.0) as f32;
    let ct = (o.contrast / 100.0) as f32;
    let k = ((ct + 1.0) * std::f32::consts::PI / 4.0).tan();
    for x in v.iter_mut() {
        let mut y = *x;
        if o.invert {
            y = 1.0 - y;
        }
        y -= br;
        y = (y - 0.5) * k + 0.5;
        *x = y.clamp(0.0, 1.0).powf(gamma);
    }
}

const BAYER8: [[u8; 8]; 8] = [
    [0, 32, 8, 40, 2, 34, 10, 42],
    [48, 16, 56, 24, 50, 18, 58, 26],
    [12, 44, 4, 36, 14, 46, 6, 38],
    [60, 28, 52, 20, 62, 30, 54, 22],
    [3, 35, 11, 43, 1, 33, 9, 41],
    [51, 19, 59, 27, 49, 17, 57, 25],
    [15, 47, 7, 39, 13, 45, 5, 37],
    [63, 31, 55, 23, 61, 29, 53, 21],
];

fn dither(v: &[f32], cols: usize, rows: usize, mode: Dither, th: f32) -> Vec<f32> {
    match mode {
        Dither::Gray => v.to_vec(),
        Dither::Threshold | Dither::Bayer => {
            let mut out = vec![0.0; cols * rows];
            for r in 0..rows {
                for c in 0..cols {
                    let t = if mode == Dither::Bayer { (BAYER8[r & 7][c & 7] as f32 + 0.5) / 64.0 } else { th };
                    out[r * cols + c] = if v[r * cols + c] >= t { 1.0 } else { 0.0 };
                }
            }
            out
        }
        _ => {
            let k: &[(i32, i32, f32)] = match mode {
                Dither::Atkinson => &[(1, 0, 0.125), (2, 0, 0.125), (-1, 1, 0.125), (0, 1, 0.125), (1, 1, 0.125), (0, 2, 0.125)],
                Dither::Jarvis => &[
                    (1, 0, 7. / 48.),
                    (2, 0, 5. / 48.),
                    (-2, 1, 3. / 48.),
                    (-1, 1, 5. / 48.),
                    (0, 1, 7. / 48.),
                    (1, 1, 5. / 48.),
                    (2, 1, 3. / 48.),
                    (-2, 2, 1. / 48.),
                    (-1, 2, 3. / 48.),
                    (0, 2, 5. / 48.),
                    (1, 2, 3. / 48.),
                    (2, 2, 1. / 48.),
                ],
                _ => &[(1, 0, 7. / 16.), (-1, 1, 3. / 16.), (0, 1, 5. / 16.), (1, 1, 1. / 16.)],
            };
            let mut buf = v.to_vec();
            let mut out = vec![0.0; cols * rows];
            for r in 0..rows {
                for c in 0..cols {
                    let i = r * cols + c;
                    let old = buf[i];
                    let nv = if old >= th { 1.0 } else { 0.0 };
                    out[i] = nv;
                    let err = old - nv;
                    for &(dx, dy, wq) in k {
                        let x = c as i32 + dx;
                        let y = r + dy as usize;
                        if x < 0 || x as usize >= cols || y >= rows {
                            continue;
                        }
                        buf[y * cols + x as usize] += err * wq;
                    }
                }
            }
            out
        }
    }
}

/// Mřížka pálení: levels[r*cols+c], řádek 0 = horní okraj obrázku.
pub struct Grid {
    pub levels: Vec<f32>,
    pub cols: usize,
    pub rows: usize,
}

pub fn process(g: &Gray, wmm: f64, hmm: f64, o: &RasterCfg) -> Grid {
    let iv = o.interval.max(0.01);
    let cols = ((wmm / iv).round() as usize).clamp(1, 20000);
    let rows = ((hmm / iv).round() as usize).clamp(1, 20000);
    let mut v = resample(g, cols, rows);
    adjust(&mut v, o);
    let levels = dither(&v, cols, rows, o.dither, o.threshold as f32);
    Grid { levels, cols, rows }
}

pub struct RasterChain {
    pub pts: Vec<P>,
    /// výkon % při pohybu do bodu i
    pub pw: Vec<f64>,
}

/// Mřížka → dráhy v místních souřadnicích obrázku (mm, 0..w × 0..h, Y nahoru).
/// flip_x/flip_y = zrcadlení obrázku (záporné zvětšení).
#[allow(clippy::too_many_arguments)]
pub fn to_chains(grid: &Grid, wmm: f64, hmm: f64, min_p: f64, max_p: f64, o: &RasterCfg, flip_x: bool, flip_y: bool) -> Vec<RasterChain> {
    let (cols, rows) = (grid.cols, grid.rows);
    let step_x = wmm / cols as f64;
    let step_y = hmm / rows as f64;
    let cutoff = 0.004f32;
    let gap_min = 2.0;
    let over = o.overscan.max(0.0);
    let vert = o.vertical;
    let at = |r: usize, c: usize| if vert { grid.levels[c * cols + r] } else { grid.levels[r * cols + c] };
    let n_lines = if vert { cols } else { rows };
    let n_pix = if vert { rows } else { cols };
    let pitch = if vert { step_x } else { step_y };
    let step = if vert { step_y } else { step_x };
    // obrazové souřadnice (u doprava, v dolů) → místní (Y nahoru)
    let to_local = |u: f64, v: f64| -> P {
        let x = if flip_x { wmm - u } else { u };
        let y = if flip_y { v } else { hmm - v };
        [x, y]
    };
    let mut chains = Vec::new();
    for r in 0..n_lines {
        // řádek → úseky stejné hodnoty
        let mut segs: Vec<(usize, usize, f32)> = Vec::new();
        let mut c = 0;
        while c < n_pix {
            let v = at(r, c);
            let mut e = c;
            while e + 1 < n_pix && at(r, e + 1) == v {
                e += 1;
            }
            segs.push((c, e + 1, v));
            c = e + 1;
        }
        // pálené úseky oddělené dlouhými mezerami
        let mut runs: Vec<(usize, usize, Vec<(usize, usize, f32)>)> = Vec::new();
        let mut open = false;
        for s in segs {
            let on = s.2 > cutoff;
            let len = (s.1 - s.0) as f64 * step;
            if on {
                if !open {
                    runs.push((s.0, s.1, vec![]));
                    open = true;
                }
                let run = runs.last_mut().unwrap();
                run.1 = s.1;
                run.2.push(s);
            } else if open && len < gap_min {
                let run = runs.last_mut().unwrap();
                run.1 = s.1;
                run.2.push(s);
            } else {
                open = false;
            }
        }
        if runs.is_empty() {
            continue;
        }
        // konec dráhy nesmí být nepálená mezera
        for run in runs.iter_mut() {
            while run.2.last().is_some_and(|s| s.2 <= cutoff) {
                run.2.pop();
            }
            run.1 = run.2.last().map(|s| s.1).unwrap_or(run.0);
        }
        let line_c = (r as f64 + 0.5) * pitch;
        let rev = o.bidir && r % 2 == 1;
        let ordered: Vec<_> = if rev { runs.iter().rev().collect() } else { runs.iter().collect() };
        for run in ordered {
            let mut pts = Vec::new();
            let mut pw = Vec::new();
            let mut push = |along: f64, power: f64| {
                let (u, v) = if vert { (line_c, along) } else { (along, line_c) };
                pts.push(to_local(u, v));
                pw.push(power);
            };
            let start = (if rev { run.1 } else { run.0 }) as f64 * step;
            push(start + if rev { over } else { -over }, 0.0);
            if over > 0.0 {
                push(start, 0.0);
            }
            let it: Vec<_> = if rev { run.2.iter().rev().collect() } else { run.2.iter().collect() };
            for s in it {
                let end = (if rev { s.0 } else { s.1 }) as f64 * step;
                let power = if s.2 <= cutoff { 0.0 } else { min_p + (max_p - min_p) * s.2 as f64 };
                push(end, power);
            }
            if over > 0.0 {
                let e = (if rev { run.0 } else { run.1 }) as f64 * step;
                push(e + if rev { -over } else { over }, 0.0);
            }
            chains.push(RasterChain { pts, pw });
        }
    }
    chains
}

/// Náhled: co se opravdu vypálí (šedá podle výkonu). Zmenší se na max. `max_side` px.
pub fn preview(grid: &Grid, min_p: f64, max_p: f64, max_side: usize) -> (usize, usize, Vec<u8>) {
    let k = ((grid.cols.max(grid.rows) + max_side - 1) / max_side).max(1);
    let (pw, ph) = (grid.cols.div_ceil(k), grid.rows.div_ceil(k));
    let mut img = vec![0u8; pw * ph * 4];
    for y in 0..ph {
        for x in 0..pw {
            let (mut s, mut n) = (0.0f64, 0);
            for yy in y * k..((y + 1) * k).min(grid.rows) {
                for xx in x * k..((x + 1) * k).min(grid.cols) {
                    let v = grid.levels[yy * grid.cols + xx];
                    s += if v <= 0.004 { 0.0 } else { (min_p + (max_p - min_p) * v as f64) / 100.0 };
                    n += 1;
                }
            }
            let p = if n > 0 { s / n as f64 } else { 0.0 };
            let i = (y * pw + x) * 4;
            // pálené = tmavě hnědé, nepálené = průhledné
            img[i] = 60;
            img[i + 1] = 35;
            img[i + 2] = 20;
            img[i + 3] = (p.min(1.0) * 255.0).round() as u8;
        }
    }
    (pw, ph, img)
}
