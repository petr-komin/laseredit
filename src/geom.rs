//! Geometrie: body, polyčáry, zploštění Bézierových křivek, šrafování, pořadí drah.
//! Všechny souřadnice v mm, osa Y nahoru (strojové souřadnice).

pub type P = [f64; 2];

/// Uzavřená nebo otevřená polyčára.
#[derive(Clone, Debug, Default)]
pub struct Poly {
    pub pts: Vec<P>,
    pub closed: bool,
}

/// Skupina obrysů, které tvoří jednu plochu (písmeno, prvek SVG) – kvůli dírám a pravidlu výplně.
#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub polys: Vec<Poly>,
    pub evenodd: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct BBox {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

impl BBox {
    pub fn empty() -> Self {
        BBox { x0: f64::INFINITY, y0: f64::INFINITY, x1: f64::NEG_INFINITY, y1: f64::NEG_INFINITY }
    }
    pub fn add(&mut self, p: P) {
        self.x0 = self.x0.min(p[0]);
        self.y0 = self.y0.min(p[1]);
        self.x1 = self.x1.max(p[0]);
        self.y1 = self.y1.max(p[1]);
    }
    pub fn is_empty(&self) -> bool {
        !(self.x1 >= self.x0 && self.y1 >= self.y0)
    }
    pub fn w(&self) -> f64 {
        self.x1 - self.x0
    }
    pub fn h(&self) -> f64 {
        self.y1 - self.y0
    }
    pub fn union(&mut self, o: &BBox) {
        if o.is_empty() {
            return;
        }
        self.add([o.x0, o.y0]);
        self.add([o.x1, o.y1]);
    }
}

pub fn shapes_bbox(shapes: &[Shape]) -> BBox {
    let mut b = BBox::empty();
    for s in shapes {
        for p in &s.polys {
            for q in &p.pts {
                b.add(*q);
            }
        }
    }
    b
}

/// Afinní transformace [a b c d e f]: x' = a x + c y + e, y' = b x + d y + f
#[derive(Clone, Copy, Debug)]
pub struct Xf(pub [f64; 6]);

impl Xf {
    pub fn apply(&self, p: P) -> P {
        let m = &self.0;
        [m[0] * p[0] + m[2] * p[1] + m[4], m[1] * p[0] + m[3] * p[1] + m[5]]
    }
    /// self ∘ o (nejdřív o, pak self)
    pub fn then_after(&self, o: &Xf) -> Xf {
        let m = &self.0;
        let n = &o.0;
        Xf([
            m[0] * n[0] + m[2] * n[1],
            m[1] * n[0] + m[3] * n[1],
            m[0] * n[2] + m[2] * n[3],
            m[1] * n[2] + m[3] * n[3],
            m[0] * n[4] + m[2] * n[5] + m[4],
            m[1] * n[4] + m[3] * n[5] + m[5],
        ])
    }
    #[cfg(test)]
    pub fn invert(&self) -> Option<Xf> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if det.abs() < 1e-15 {
            return None;
        }
        let ia = d / det;
        let ib = -b / det;
        let ic = -c / det;
        let id = a / det;
        Some(Xf([ia, ib, ic, id, -(ia * e + ic * f), -(ib * e + id * f)]))
    }
}

pub fn transform_shapes(shapes: &[Shape], xf: &Xf) -> Vec<Shape> {
    shapes
        .iter()
        .map(|s| Shape {
            evenodd: s.evenodd,
            polys: s
                .polys
                .iter()
                .map(|p| Poly { closed: p.closed, pts: p.pts.iter().map(|q| xf.apply(*q)).collect() })
                .collect(),
        })
        .collect()
}

/* ---------- zploštění křivek ---------- */

/// Sestavovač polyčar z příkazů cesty (M/L/Q/C/Z) se zploštěním na toleranci `tol`.
pub struct PathFlattener {
    pub tol: f64,
    pub polys: Vec<Poly>,
    cur: Vec<P>,
    start: P,
}

impl PathFlattener {
    pub fn new(tol: f64) -> Self {
        PathFlattener { tol: tol.max(1e-4), polys: Vec::new(), cur: Vec::new(), start: [0.0, 0.0] }
    }
    fn last(&self) -> P {
        *self.cur.last().unwrap_or(&self.start)
    }
    fn flush(&mut self, closed: bool) {
        if self.cur.len() >= 2 {
            let mut pts = std::mem::take(&mut self.cur);
            if closed {
                let f = pts[0];
                let l = *pts.last().unwrap();
                if (f[0] - l[0]).abs() > 1e-9 || (f[1] - l[1]).abs() > 1e-9 {
                    pts.push(f);
                }
            }
            self.polys.push(Poly { pts, closed });
        }
        self.cur.clear();
    }
    pub fn move_to(&mut self, p: P) {
        self.flush(false);
        self.start = p;
        self.cur.push(p);
    }
    pub fn line_to(&mut self, p: P) {
        if self.cur.is_empty() {
            self.cur.push(self.start);
        }
        self.cur.push(p);
    }
    pub fn quad_to(&mut self, c: P, p: P) {
        let p0 = self.last();
        // převod na kubickou
        let c1 = [p0[0] + 2.0 / 3.0 * (c[0] - p0[0]), p0[1] + 2.0 / 3.0 * (c[1] - p0[1])];
        let c2 = [p[0] + 2.0 / 3.0 * (c[0] - p[0]), p[1] + 2.0 / 3.0 * (c[1] - p[1])];
        self.cubic_to(c1, c2, p);
    }
    pub fn cubic_to(&mut self, c1: P, c2: P, p: P) {
        if self.cur.is_empty() {
            self.cur.push(self.start);
        }
        let p0 = self.last();
        // počet úseků z odhadu odchylky (druhé diference)
        let ddx = (p0[0] - 2.0 * c1[0] + c2[0]).abs().max((c1[0] - 2.0 * c2[0] + p[0]).abs());
        let ddy = (p0[1] - 2.0 * c1[1] + c2[1]).abs().max((c1[1] - 2.0 * c2[1] + p[1]).abs());
        let dd = ddx.hypot(ddy);
        let n = ((0.75 * dd / self.tol).sqrt().ceil() as usize).clamp(1, 500);
        for i in 1..=n {
            let t = i as f64 / n as f64;
            let u = 1.0 - t;
            let a = u * u * u;
            let b = 3.0 * u * u * t;
            let c = 3.0 * u * t * t;
            let d = t * t * t;
            self.cur.push([
                a * p0[0] + b * c1[0] + c * c2[0] + d * p[0],
                a * p0[1] + b * c1[1] + c * c2[1] + d * p[1],
            ]);
        }
    }
    pub fn close(&mut self) {
        let s = self.start;
        self.flush(true);
        self.start = s;
    }
    pub fn finish(mut self) -> Vec<Poly> {
        self.flush(false);
        self.polys
    }
}

/* ---------- zjednodušení (Douglas–Peucker) ---------- */

pub fn simplify(pts: &[P], tol: f64) -> Vec<P> {
    if pts.len() < 3 || tol <= 0.0 {
        return pts.to_vec();
    }
    let mut keep = vec![false; pts.len()];
    keep[0] = true;
    *keep.last_mut().unwrap() = true;
    let mut stack = vec![(0usize, pts.len() - 1)];
    while let Some((i, j)) = stack.pop() {
        let [ax, ay] = pts[i];
        let [bx, by] = pts[j];
        let (vx, vy) = (bx - ax, by - ay);
        let l = vx.hypot(vy);
        let (mut md, mut mi) = (-1.0, 0);
        for (k, q) in pts.iter().enumerate().take(j).skip(i + 1) {
            let d = if l > 0.0 {
                ((q[0] - ax) * vy - (q[1] - ay) * vx).abs() / l
            } else {
                (q[0] - ax).hypot(q[1] - ay)
            };
            if d > md {
                md = d;
                mi = k;
            }
        }
        if md > tol {
            keep[mi] = true;
            stack.push((i, mi));
            stack.push((mi, j));
        }
    }
    pts.iter().zip(keep).filter(|(_, k)| *k).map(|(p, _)| *p).collect()
}

/* ---------- šrafování (port hatchFill z core-geom.js) ----------
   Překrývající se tvary se sjednotí (každé místo se pálí jen jednou).
   step = rozteč čar (mm), angle = úhel (°), inset = odsazení od obrysu (mm).
   Výsledek: úsečky seřazené tak, aby přejezdy byly krátké. */

struct Edge {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    dir: i32,
    f: f64,
}

struct HObj {
    edges: Vec<Edge>,
    evenodd: bool,
    bins: std::collections::HashMap<i64, Vec<usize>>,
}

/// Úsečka šrafy v otočené soustavě (řádky vodorovně): řádek r, výška y, od xa do xb.
pub struct Seg {
    pub r: usize,
    pub y: f64,
    pub xa: f64,
    pub xb: f64,
    used: bool,
}

/// Úsečky šraf po řádcích v otočené soustavě + cos/sin úhlu (pro převod zpět).
fn hatch_segments(shapes: &[Shape], step: f64, angle_deg: f64, inset: f64) -> (Vec<Seg>, f64, f64) {
    let d = inset.max(0.0);
    const K: f64 = 4.0;
    let k = angle_deg.to_radians();
    let (c, s) = (k.cos(), k.sin());
    let (mut y_lo, mut y_hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut objs: Vec<HObj> = Vec::new();
    for sh in shapes {
        let mut edges = Vec::new();
        for poly in &sh.polys {
            let mut pts: Vec<P> = poly.pts.clone();
            // uzavřený obrys: poslední bod = první → vynechat duplicitu
            if pts.len() > 1 {
                let f = pts[0];
                let l = *pts.last().unwrap();
                if (f[0] - l[0]).abs() < 1e-12 && (f[1] - l[1]).abs() < 1e-12 {
                    pts.pop();
                }
            }
            let n = pts.len();
            if n < 3 {
                continue;
            }
            let r: Vec<P> = pts.iter().map(|p| [p[0] * c + p[1] * s, -p[0] * s + p[1] * c]).collect();
            for i in 0..n {
                let a = r[i];
                let b = r[(i + 1) % n];
                y_lo = y_lo.min(a[1]);
                y_hi = y_hi.max(a[1]);
                if a[1] == b[1] {
                    continue;
                }
                let f = (b[0] - a[0]).hypot(b[1] - a[1]) / (b[1] - a[1]).abs();
                edges.push(if a[1] < b[1] {
                    Edge { x0: a[0], y0: a[1], x1: b[0], y1: b[1], dir: 1, f }
                } else {
                    Edge { x0: b[0], y0: b[1], x1: a[0], y1: a[1], dir: -1, f }
                });
            }
        }
        if !edges.is_empty() {
            objs.push(HObj { edges, evenodd: sh.evenodd, bins: Default::default() });
        }
    }
    if objs.is_empty() {
        return (vec![], c, s);
    }
    let nb = (((y_hi - y_lo) / step).ceil() as i64 + 1).max(1);
    let bi = |y: f64| ((y - y_lo) / step).floor() as i64;
    let mut obj_at: Vec<Vec<usize>> = vec![Vec::new(); nb as usize];
    for (oi, ob) in objs.iter_mut().enumerate() {
        for (ei, e) in ob.edges.iter().enumerate() {
            let j0 = bi(e.y0).max(0);
            let j1 = bi(e.y1).min(nb - 1);
            for j in j0..=j1 {
                let l = ob.bins.entry(j).or_default();
                if l.is_empty() {
                    obj_at[j as usize].push(oi);
                }
                l.push(ei);
            }
        }
    }
    // intervaly [xa, xb, fa, fb] uvnitř jednoho objektu na výšce y
    let obj_iv = |ob: &HObj, y: f64| -> Vec<[f64; 4]> {
        let Some(list) = ob.bins.get(&bi(y)) else { return vec![] };
        let mut xs: Vec<(f64, i32, f64)> = Vec::new();
        for &ei in list {
            let e = &ob.edges[ei];
            if e.y0 <= y && y < e.y1 {
                xs.push((e.x0 + (e.x1 - e.x0) * (y - e.y0) / (e.y1 - e.y0), e.dir, e.f));
            }
        }
        xs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let inside = |v: i32| if ob.evenodd { v & 1 != 0 } else { v != 0 };
        let mut out = Vec::new();
        let (mut w, mut xin, mut fin) = (0i32, 0.0, 1.0);
        for (x, dir, f) in xs {
            let was = inside(w);
            w += dir;
            let now = inside(w);
            if !was && now {
                xin = x;
                fin = f;
            } else if was && !now && x > xin {
                out.push([xin, x, fin, f]);
            }
        }
        out
    };
    let row_set = |y: f64| -> Vec<[f64; 4]> {
        let j = bi(y);
        if j < 0 || j >= nb {
            return vec![];
        }
        let mut all: Vec<[f64; 4]> = Vec::new();
        for &oi in &obj_at[j as usize] {
            all.extend(obj_iv(&objs[oi], y));
        }
        all.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let mut u: Vec<[f64; 4]> = Vec::new();
        for iv in all {
            if let Some(last) = u.last_mut() {
                if iv[0] <= last[1] {
                    if iv[1] > last[1] {
                        last[1] = iv[1];
                        last[3] = iv[3];
                    }
                    continue;
                }
            }
            u.push(iv);
        }
        u
    };
    let intersect = |a: &[[f64; 4]], b: &[[f64; 4]]| -> Vec<[f64; 4]> {
        let mut out = Vec::new();
        let (mut i, mut j) = (0, 0);
        while i < a.len() && j < b.len() {
            let lo = a[i][0].max(b[j][0]);
            let hi = a[i][1].min(b[j][1]);
            if hi > lo {
                out.push([lo, hi, 1.0, 1.0]);
            }
            if a[i][1] < b[j][1] {
                i += 1;
            } else {
                j += 1;
            }
        }
        out
    };
    let mut rows: Vec<Seg> = Vec::new();
    let mut y = y_lo + step / 2.0;
    let mut r = 0usize;
    while y < y_hi {
        let mut set = row_set(y);
        if d > 0.0 {
            set = set
                .into_iter()
                .map(|[xa, xb, fa, fb]| [xa + d * fa.min(K), xb - d * fb.min(K), 1.0, 1.0])
                .filter(|v| v[1] > v[0])
                .collect();
            set = intersect(&intersect(&set, &row_set(y - d)), &row_set(y + d));
        }
        for [xa, xb, _, _] in set {
            if xb - xa > 1e-3 {
                rows.push(Seg { r, y, xa, xb, used: false });
            }
        }
        y += step;
        r += 1;
    }
    (rows, c, s)
}

pub fn hatch_fill(shapes: &[Shape], step: f64, angle_deg: f64, start: Option<P>, inset: f64) -> Vec<[P; 2]> {
    let step = step.max(0.02);
    let (mut rows, c, s) = hatch_segments(shapes, step, angle_deg, inset);
    if rows.is_empty() {
        return vec![];
    }
    let back = |p: P| -> P { [p[0] * c - p[1] * s, p[0] * s + p[1] * c] };
    let max_r = rows.iter().map(|s| s.r).max().unwrap();
    let mut by_row: Vec<Vec<usize>> = vec![Vec::new(); max_r + 1];
    for (i, sg) in rows.iter().enumerate() {
        by_row[sg.r].push(i);
    }
    let mut free: Vec<usize> = by_row.iter().map(|l| l.len()).collect();
    let mut cur: P = match start {
        Some(p) => [p[0] * c + p[1] * s, -p[0] * s + p[1] * c],
        None => [rows[0].xa, rows[0].y],
    };
    let y_first = rows[0].y - rows[0].r as f64 * step; // výška řádku 0
    let mut cur_row = (((cur[1] - y_first) / step).round().max(0.0) as usize).min(max_r);
    let mut left = rows.len();
    let mut out = Vec::with_capacity(rows.len());
    while left > 0 {
        let mut best: Option<usize> = None;
        let mut bd = f64::INFINITY;
        let mut rev = false;
        let scan = |rr: i64, rows: &Vec<Seg>, best: &mut Option<usize>, bd: &mut f64, rev: &mut bool| {
            if rr < 0 || rr as usize > max_r || free[rr as usize] == 0 {
                return;
            }
            for &i in &by_row[rr as usize] {
                let sg = &rows[i];
                if sg.used {
                    continue;
                }
                let da = (sg.xa - cur[0]).hypot(sg.y - cur[1]);
                let db = (sg.xb - cur[0]).hypot(sg.y - cur[1]);
                if da < *bd {
                    *bd = da;
                    *best = Some(i);
                    *rev = false;
                }
                if db < *bd {
                    *bd = db;
                    *best = Some(i);
                    *rev = true;
                }
            }
        };
        scan(cur_row as i64, &rows, &mut best, &mut bd, &mut rev);
        for dr in 1..=max_r as i64 {
            if best.is_some() && (dr - 1) as f64 * step > bd {
                break;
            }
            scan(cur_row as i64 - dr, &rows, &mut best, &mut bd, &mut rev);
            scan(cur_row as i64 + dr, &rows, &mut best, &mut bd, &mut rev);
        }
        let i = best.unwrap();
        let sg = &mut rows[i];
        sg.used = true;
        left -= 1;
        free[sg.r] -= 1;
        let a = [if rev { sg.xb } else { sg.xa }, sg.y];
        let b = [if rev { sg.xa } else { sg.xb }, sg.y];
        out.push([back(a), back(b)]);
        cur = b;
        cur_row = sg.r;
    }
    out
}

/// Úhel šraf, při kterém vyjde nejméně řádků (řádky podél delší strany): 0° nebo 90° od zadaného.
pub fn auto_hatch_angle(shapes: &[Shape], base_deg: f64) -> f64 {
    let b = shapes_bbox(shapes);
    if b.is_empty() {
        return base_deg;
    }
    let k = base_deg.to_radians();
    let (c, s) = (k.cos(), k.sin());
    // rozměr kolmo na řádky pro úhel base a base+90
    let (mut lo0, mut hi0, mut lo1, mut hi1) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for sh in shapes {
        for p in &sh.polys {
            for q in &p.pts {
                let v0 = -q[0] * s + q[1] * c;
                let v1 = q[0] * c + q[1] * s;
                lo0 = lo0.min(v0);
                hi0 = hi0.max(v0);
                lo1 = lo1.min(v1);
                hi1 = hi1.max(v1);
            }
        }
    }
    if hi1 - lo1 < (hi0 - lo0) * 0.9 { base_deg + 90.0 } else { base_deg }
}

/// Řádkové šrafování (šetrné ke stroji): každý řádek jede přes celý tvar, mezery kratší než
/// `join_gap` projede s vypnutým laserem, na koncích nájezd/výběh `over`, řádky střídavě tam a zpět.
/// Vrací dráhy: body a příznak, zda se při pohybu do bodu pálí.
pub fn hatch_scan(shapes: &[Shape], step: f64, angle_deg: f64, inset: f64, join_gap: f64, over: f64, start: P) -> Vec<(Vec<P>, Vec<bool>)> {
    let step = step.max(0.02);
    let (rows, c, s) = hatch_segments(shapes, step, angle_deg, inset);
    if rows.is_empty() {
        return vec![];
    }
    let back = |p: P| -> P { [p[0] * c - p[1] * s, p[0] * s + p[1] * c] };
    let max_r = rows.iter().map(|g| g.r).max().unwrap();
    let mut by_row: Vec<Vec<(f64, f64)>> = vec![Vec::new(); max_r + 1];
    let mut row_y = vec![0.0; max_r + 1];
    for g in &rows {
        by_row[g.r].push((g.xa, g.xb));
        row_y[g.r] = g.y;
    }
    // řádek → běhy (úseky spojené přes krátké mezery)
    struct Run {
        r: usize,
        x0: f64,
        x1: f64,
        segs: Vec<(f64, f64)>,
        used: bool,
    }
    let mut runs: Vec<Run> = Vec::new();
    let mut runs_in_row: Vec<Vec<usize>> = vec![Vec::new(); max_r + 1];
    for (r, list) in by_row.iter_mut().enumerate() {
        list.sort_by(|a, b| a.0.total_cmp(&b.0));
        for &(xa, xb) in list.iter() {
            match runs.last_mut() {
                Some(run) if run.r == r && xa - run.x1 <= join_gap => {
                    run.x1 = run.x1.max(xb);
                    run.segs.push((xa, xb));
                }
                _ => {
                    runs_in_row[r].push(runs.len());
                    runs.push(Run { r, x0: xa, x1: xb, segs: vec![(xa, xb)], used: false });
                }
            }
        }
    }
    // pořadí: od nejbližšího běhu pokračuj sousedním řádkem (překrývající se běh), střídej směr
    let start_rot = [start[0] * c + start[1] * s, -start[0] * s + start[1] * c];
    let mut out: Vec<(Vec<P>, Vec<bool>)> = Vec::new();
    let mut cur = start_rot;
    let mut left = runs.len();
    while left > 0 {
        // nejbližší volný běh (začátek nebo konec)
        let (mut bi, mut bd, mut brev) = (0usize, f64::INFINITY, false);
        for (i, rn) in runs.iter().enumerate() {
            if rn.used {
                continue;
            }
            let y = row_y[rn.r];
            let da = (rn.x0 - over - cur[0]).hypot(y - cur[1]);
            let db = (rn.x1 + over - cur[0]).hypot(y - cur[1]);
            if da < bd {
                bd = da;
                bi = i;
                brev = false;
            }
            if db < bd {
                bd = db;
                bi = i;
                brev = true;
            }
        }
        // jedna souvislá dráha: řádek za řádkem, dokud navazuje (sousední řádek, překryv)
        let mut pts: Vec<P> = Vec::new();
        let mut on: Vec<bool> = Vec::new();
        let (mut i, mut rev) = (bi, brev);
        let mut dir_row: i64 = 0; // směr postupu po řádcích (+1 / −1), určí se na druhém řádku
        loop {
            runs[i].used = true;
            left -= 1;
            let rn = &runs[i];
            let y = row_y[rn.r];
            let mut segs = rn.segs.clone();
            let (a, b) = if rev { (rn.x1 + over, rn.x0 - over) } else { (rn.x0 - over, rn.x1 + over) };
            if rev {
                segs.reverse();
            }
            // nájezd (s vypnutým laserem, pokud dráha už běží)
            pts.push([a, y]);
            on.push(false);
            for (xa, xb) in segs {
                let (p0, p1) = if rev { (xb, xa) } else { (xa, xb) };
                pts.push([p0, y]);
                on.push(false);
                pts.push([p1, y]);
                on.push(true);
            }
            pts.push([b, y]);
            on.push(false);
            cur = [b, y];
            // další řádek: sousední, s během překrývajícím se s tímto (po stejné straně)
            let rr = rn.r as i64;
            let (x0, x1) = (rn.x0, rn.x1);
            let mut next: Option<usize> = None;
            for d in if dir_row == 0 { vec![1i64, -1] } else { vec![dir_row] } {
                let nr = rr + d;
                if nr < 0 || nr as usize > max_r {
                    continue;
                }
                for &j in &runs_in_row[nr as usize] {
                    let o = &runs[j];
                    if !o.used && o.x0 <= x1 + join_gap && o.x1 >= x0 - join_gap {
                        // nejbližší konec k aktuální poloze
                        let e = if rev { o.x0 - over } else { o.x1 + over };
                        if next.is_none_or(|k: usize| {
                            let ok = if rev { runs[k].x0 - over } else { runs[k].x1 + over };
                            (e - cur[0]).abs() < (ok - cur[0]).abs()
                        }) {
                            next = Some(j);
                        }
                    }
                }
                if next.is_some() {
                    dir_row = d;
                    break;
                }
            }
            match next {
                Some(j) => {
                    i = j;
                    rev = !rev;
                }
                None => break,
            }
        }
        out.push((pts.into_iter().map(back).collect(), on));
    }
    out
}

/* ---------- pořadí drah: nejbližší soused, uzavřené začínají v nejbližším vrcholu ---------- */

pub fn order_paths(mut paths: Vec<Poly>, start: P) -> Vec<Poly> {
    let mut out = Vec::with_capacity(paths.len());
    let mut cur = start;
    while !paths.is_empty() {
        let (mut best, mut bd, mut rev, mut rot) = (0usize, f64::INFINITY, false, 0usize);
        for (i, p) in paths.iter().enumerate() {
            let s = p.pts[0];
            let e = *p.pts.last().unwrap();
            let ds = (s[0] - cur[0]).hypot(s[1] - cur[1]);
            if ds < bd {
                bd = ds;
                best = i;
                rev = false;
                rot = 0;
            }
            if !p.closed {
                let de = (e[0] - cur[0]).hypot(e[1] - cur[1]);
                if de < bd {
                    bd = de;
                    best = i;
                    rev = true;
                    rot = 0;
                }
            } else if p.pts.len() > 3 {
                for k in 1..p.pts.len() - 1 {
                    let q = p.pts[k];
                    let dq = (q[0] - cur[0]).hypot(q[1] - cur[1]);
                    if dq < bd - 1e-9 {
                        bd = dq;
                        best = i;
                        rev = false;
                        rot = k;
                    }
                }
            }
        }
        let mut p = paths.swap_remove(best);
        if rot > 0 {
            let ring = &p.pts[..p.pts.len() - 1];
            let mut v: Vec<P> = ring[rot..].iter().chain(ring[..rot].iter()).copied().collect();
            v.push(v[0]);
            p.pts = v;
        }
        if rev {
            p.pts.reverse();
        }
        cur = *p.pts.last().unwrap();
        out.push(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x: f64, y: f64, s: f64) -> Poly {
        Poly { closed: true, pts: vec![[x, y], [x + s, y], [x + s, y + s], [x, y + s], [x, y]] }
    }

    #[test]
    fn hatch_square_with_hole() {
        let sh = Shape { evenodd: true, polys: vec![square(0.0, 0.0, 10.0), square(3.0, 3.0, 4.0)] };
        let segs = hatch_fill(&[sh], 1.0, 0.0, None, 0.0);
        // 10 řádků, 4 z nich procházejí dírou → 2 úsečky
        assert_eq!(segs.len(), 14);
        let total: f64 = segs.iter().map(|s| (s[1][0] - s[0][0]).abs()).sum();
        assert!((total - (100.0 - 16.0)).abs() < 1e-6, "{total}");
    }

    #[test]
    fn scan_rows_across_gap() {
        // dva čtverce 10×10 s mezerou 3 mm → každý řádek jedna dráha přes oba, střídavě tam a zpět
        let a = Shape { evenodd: false, polys: vec![square(0.0, 0.0, 10.0)] };
        let b = Shape { evenodd: false, polys: vec![square(13.0, 0.0, 10.0)] };
        let res = hatch_scan(&[a.clone(), b.clone()], 1.0, 0.0, 0.0, 5.0, 2.0, [0.0, 0.0]);
        assert_eq!(res.len(), 1, "jedna souvislá dráha");
        let (pts, on) = &res[0];
        let burn: f64 = pts.windows(2).zip(on.iter().skip(1)).filter(|(_, o)| **o).map(|(w, _)| (w[1][0] - w[0][0]).abs()).sum();
        assert!((burn - 200.0).abs() < 1e-6, "{burn}");
        assert!(pts.iter().all(|p| p[0] >= -2.0 - 1e-9 && p[0] <= 25.0 + 1e-9));
        // mezera větší než join_gap → dvě dráhy
        let res = hatch_scan(&[a, b], 1.0, 0.0, 0.0, 2.0, 2.0, [0.0, 0.0]);
        assert_eq!(res.len(), 2);
    }

    #[test]
    fn auto_angle_prefers_long_rows() {
        let tall = Shape { evenodd: false, polys: vec![Poly { closed: true, pts: vec![[0.0, 0.0], [2.0, 0.0], [2.0, 20.0], [0.0, 20.0], [0.0, 0.0]] }] };
        assert_eq!(auto_hatch_angle(&[tall], 0.0), 90.0);
    }

    #[test]
    fn xf_invert() {
        let x = Xf([2.0, 0.5, -0.3, 1.5, 10.0, -4.0]);
        let i = x.invert().unwrap();
        let p = i.apply(x.apply([3.0, 7.0]));
        assert!((p[0] - 3.0).abs() < 1e-9 && (p[1] - 7.0).abs() < 1e-9);
    }
}
