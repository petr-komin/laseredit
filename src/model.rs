//! Model projektu: objekty (text, SVG, bitmapa), operace laseru, nastavení stroje.
//! Projekt (.lep) je JSON, binární data (písma, obrázky) jsou uvnitř v base64 → soubor je soběstačný.

use crate::geom::{BBox, Xf};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub type Bytes = Arc<Vec<u8>>;

pub mod b64 {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};
    use std::sync::Arc;
    pub fn serialize<S: Serializer>(v: &Arc<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(v.as_slice()))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Arc<Vec<u8>>, D::Error> {
        let s = String::deserialize(d)?;
        base64::engine::general_purpose::STANDARD
            .decode(s.as_bytes())
            .map(Arc::new)
            .map_err(serde::de::Error::custom)
    }
}

/// Jak se vektorový objekt pálí.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpKind {
    /// jen obrys (čáry)
    Outline,
    /// šrafovaná výplň
    Fill,
    /// výplň a navíc obrys (ostré okraje)
    FillOutline,
    /// rastrové gravírování bitmapy
    Raster,
}

impl OpKind {
    pub fn label(&self) -> &'static str {
        match self {
            OpKind::Outline => "obrys",
            OpKind::Fill => "výplň",
            OpKind::FillOutline => "výplň + obrys",
            OpKind::Raster => "rastr (bitmapa)",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Op {
    pub name: String,
    pub color: [u8; 3],
    pub kind: OpKind,
    /// výkon % obrysu (u rastru maximální výkon = černá)
    pub power: f64,
    /// výkon % výplně (šrafy)
    pub fill_power: f64,
    /// rychlost výplně (mm/min)
    pub fill_speed: f64,
    /// u rastru výkon pro nejsvětlejší pálený tón
    pub min_power: f64,
    /// mm/min
    pub speed: f64,
    pub passes: u32,
    /// rozteč šraf (mm)
    pub hatch: f64,
    /// úhel šraf (°)
    pub hatch_angle: f64,
    /// odsazení výplně od obrysu (mm) – u „výplň + obrys“
    pub inset: f64,
    /// šrafy po celých řádcích (šetrné ke stroji) místo nejkratší cesty
    pub hatch_rows: bool,
    /// řádky automaticky podél delší strany
    pub hatch_auto: bool,
    /// nájezd/výběh šraf za okraj (mm)
    pub hatch_over: f64,
    /// mezery kratší než tolik mm se projedou s vypnutým laserem (bez přejezdu G0)
    pub hatch_join: f64,
    /// ofuk (M8/M9)
    pub air: bool,
    pub enabled: bool,
}

impl Default for Op {
    fn default() -> Self {
        Op {
            name: "Obrys".into(),
            color: [230, 80, 60],
            kind: OpKind::Outline,
            power: 50.0,
            fill_power: 40.0,
            fill_speed: 1000.0,
            min_power: 0.0,
            speed: 1000.0,
            passes: 1,
            hatch: 0.1,
            hatch_angle: 0.0,
            inset: 0.05,
            hatch_rows: true,
            hatch_auto: true,
            hatch_over: 2.0,
            hatch_join: 15.0,
            air: false,
            enabled: true,
        }
    }
}

pub const OP_COLORS: [[u8; 3]; 8] = [
    [230, 80, 60],
    [60, 140, 230],
    [60, 180, 90],
    [210, 150, 40],
    [170, 90, 210],
    [40, 180, 190],
    [220, 90, 160],
    [130, 130, 130],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Dither {
    Gray,
    FloydSteinberg,
    Atkinson,
    Jarvis,
    Bayer,
    Threshold,
}

impl Dither {
    pub const ALL: [Dither; 6] =
        [Dither::Gray, Dither::FloydSteinberg, Dither::Atkinson, Dither::Jarvis, Dither::Bayer, Dither::Threshold];
    pub fn label(&self) -> &'static str {
        match self {
            Dither::Gray => "odstíny (výkon podle tónu)",
            Dither::FloydSteinberg => "Floyd–Steinberg",
            Dither::Atkinson => "Atkinson",
            Dither::Jarvis => "Jarvis",
            Dither::Bayer => "Bayer (mřížka)",
            Dither::Threshold => "práh (černobílá)",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct RasterCfg {
    /// rozteč řádků (mm)
    pub interval: f64,
    pub invert: bool,
    pub gamma: f64,
    /// −100..100
    pub brightness: f64,
    /// −100..100
    pub contrast: f64,
    pub dither: Dither,
    /// 0..1
    pub threshold: f64,
    /// řádky tam i zpět
    pub bidir: bool,
    /// nájezd/výběh mimo obrázek (mm)
    pub overscan: f64,
    /// řádky svisle místo vodorovně
    pub vertical: bool,
}

impl Default for RasterCfg {
    fn default() -> Self {
        RasterCfg {
            interval: 0.1,
            invert: false,
            gamma: 1.0,
            brightness: 0.0,
            contrast: 0.0,
            dither: Dither::Gray,
            threshold: 0.5,
            bidir: true,
            overscan: 2.0,
            vertical: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TextCfg {
    pub text: String,
    /// klíč písma v Project::fonts
    pub font: String,
    /// velikost písma = výška „em“ (mm), jako v Inkscapu
    pub size: f64,
    /// prostrkání (mm mezi znaky navíc)
    pub spacing: f64,
    /// řádkování (násobek velikosti)
    pub line_height: f64,
    pub align: Align,
}

impl Default for TextCfg {
    fn default() -> Self {
        TextCfg { text: "Text".into(), font: String::new(), size: 10.0, spacing: 0.0, line_height: 1.2, align: Align::Left }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum ObjKind {
    Text(TextCfg),
    Svg {
        #[serde(with = "b64")]
        data: Bytes,
        file: String,
    },
    Image {
        #[serde(with = "b64")]
        data: Bytes,
        file: String,
        raster: RasterCfg,
    },
}

/// Objekt na ploše. Geometrie má přirozenou velikost (nat_w × nat_h mm), na plochu se
/// umístí zvětšením sx/sy, otočením kolem středu a posunem: (x, y) = levý dolní roh
/// neotočeného obdélníku ve strojových souřadnicích.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Obj {
    pub id: u64,
    pub name: String,
    pub kind: ObjKind,
    pub x: f64,
    pub y: f64,
    pub sx: f64,
    pub sy: f64,
    /// otočení (°, proti směru hodin)
    pub rot: f64,
    /// index operace
    pub op: usize,
    pub visible: bool,
    pub locked: bool,
    /// přirozená velikost geometrie (mm) – dopočítá se při načtení
    #[serde(skip)]
    pub nat: Option<BBox>,
}

impl Default for Obj {
    fn default() -> Self {
        Obj {
            id: 0,
            name: String::new(),
            kind: ObjKind::Text(TextCfg::default()),
            x: 0.0,
            y: 0.0,
            sx: 1.0,
            sy: 1.0,
            rot: 0.0,
            op: 0,
            visible: true,
            locked: false,
            nat: None,
        }
    }
}

impl Obj {
    pub fn nat_wh(&self) -> (f64, f64) {
        match self.nat {
            Some(b) if !b.is_empty() => (b.w().max(1e-6), b.h().max(1e-6)),
            _ => (1.0, 1.0),
        }
    }
    pub fn size(&self) -> (f64, f64) {
        let (w, h) = self.nat_wh();
        (w * self.sx.abs(), h * self.sy.abs())
    }
    /// přirozené souřadnice geometrie → strojové
    pub fn xform(&self) -> Xf {
        let nb = self.nat.unwrap_or(BBox { x0: 0.0, y0: 0.0, x1: 1.0, y1: 1.0 });
        let (w, h) = self.size();
        // 1) posun geometrie do počátku, 2) zvětšení, 3) otočení kolem středu, 4) posun na x,y
        let t0 = Xf([1.0, 0.0, 0.0, 1.0, -nb.x0, -nb.y0]);
        // záporné zvětšení = zrcadlení v rámci obdélníku
        let (sx, sy) = (self.sx, self.sy);
        let sc = Xf([sx, 0.0, 0.0, sy, if sx < 0.0 { w } else { 0.0 }, if sy < 0.0 { h } else { 0.0 }]);
        let (c, s) = (self.rot.to_radians().cos(), self.rot.to_radians().sin());
        let (cx, cy) = (w / 2.0, h / 2.0);
        let rot = Xf([c, s, -s, c, cx - c * cx + s * cy + self.x, cy - s * cx - c * cy + self.y]);
        rot.then_after(&sc.then_after(&t0))
    }
    /// rohy otočeného obdélníku (strojové)
    pub fn corners(&self) -> [[f64; 2]; 4] {
        let (w, h) = self.size();
        let (c, s) = (self.rot.to_radians().cos(), self.rot.to_radians().sin());
        let (cx, cy) = (self.x + w / 2.0, self.y + h / 2.0);
        let r = |dx: f64, dy: f64| [cx + c * dx - s * dy, cy + s * dx + c * dy];
        [r(-w / 2.0, -h / 2.0), r(w / 2.0, -h / 2.0), r(w / 2.0, h / 2.0), r(-w / 2.0, h / 2.0)]
    }
    pub fn world_bbox(&self) -> BBox {
        let mut b = BBox::empty();
        for p in self.corners() {
            b.add(p);
        }
        b
    }
    pub fn contains(&self, p: [f64; 2]) -> bool {
        self.contains_margin(p, 0.0)
    }
    /// leží bod v obdélníku objektu rozšířeném o `m` mm?
    pub fn contains_margin(&self, p: [f64; 2], m: f64) -> bool {
        let (w, h) = self.size();
        let (c, s) = (self.rot.to_radians().cos(), self.rot.to_radians().sin());
        let (cx, cy) = (self.x + w / 2.0, self.y + h / 2.0);
        let (dx, dy) = (p[0] - cx, p[1] - cy);
        let lx = c * dx + s * dy;
        let ly = -s * dx + c * dy;
        lx.abs() <= w / 2.0 + m && ly.abs() <= h / 2.0 + m
    }
    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            ObjKind::Text(_) => "Text",
            ObjKind::Svg { .. } => "SVG",
            ObjKind::Image { .. } => "Bitmapa",
        }
    }
    pub fn is_image(&self) -> bool {
        matches!(self.kind, ObjKind::Image { .. })
    }
}

/// Způsob řízení laseru.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LaserMode {
    /// LinuxCNC: výkon M67/M68 E<aout> Q<0..qmax>
    LinuxCnc,
    /// GRBL $32=1 (S na G1)
    Grbl,
    /// M3/M4 S… před dráhou, M5 po ní
    M5,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Machine {
    pub mode: LaserMode,
    pub aout: u32,
    pub q_max: f64,
    pub s_max: f64,
    /// rychlost přejezdu (mm/min) – pro rámeček a odhad času
    pub travel: f64,
    pub use_z: bool,
    pub z_safe: f64,
    pub z_work: f64,
    /// pracovní plocha (mm) – jen pro zobrazení
    pub area_w: f64,
    pub area_h: f64,
    pub mirror_x: bool,
    pub return_home: bool,
    pub optimize: bool,
    pub frame_power: f64,
    pub header: String,
    pub footer: String,
    /// tolerance zploštění křivek (mm)
    pub tol: f64,
}

impl Default for Machine {
    fn default() -> Self {
        Machine {
            mode: LaserMode::LinuxCnc,
            aout: 0,
            q_max: 1.0,
            s_max: 1000.0,
            travel: 3000.0,
            use_z: false,
            z_safe: 5.0,
            z_work: 0.0,
            area_w: 600.0,
            area_h: 400.0,
            mirror_x: false,
            return_home: true,
            optimize: true,
            frame_power: 0.0,
            header: String::new(),
            footer: String::new(),
            tol: 0.02,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FontData {
    pub family: String,
    pub index: u32,
    #[serde(with = "b64")]
    pub data: Bytes,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Project {
    pub version: u32,
    pub objects: Vec<Obj>,
    pub ops: Vec<Op>,
    pub machine: Machine,
    /// vložená písma (klíč = „Rodina|řez“)
    pub fonts: std::collections::BTreeMap<String, FontData>,
    pub next_id: u64,
}

impl Default for Project {
    fn default() -> Self {
        Project {
            version: 2,
            objects: vec![],
            ops: vec![
                Op {
                    name: "Text".into(),
                    color: OP_COLORS[0],
                    kind: OpKind::FillOutline,
                    power: 50.0,
                    speed: 1000.0,
                    fill_power: 40.0,
                    fill_speed: 2000.0,
                    ..Op::default()
                },
                Op { name: "Obrys".into(), color: OP_COLORS[1], kind: OpKind::Outline, power: 50.0, speed: 1000.0, ..Op::default() },
                Op {
                    name: "Fotka".into(),
                    color: OP_COLORS[2],
                    kind: OpKind::Raster,
                    power: 60.0,
                    min_power: 5.0,
                    speed: 3000.0,
                    ..Op::default()
                },
            ],
            machine: Machine::default(),
            fonts: Default::default(),
            next_id: 1,
        }
    }
}

impl Project {
    pub fn new_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }
    /// první operace daného druhu (případně ji založí)
    pub fn op_for(&mut self, kind: OpKind) -> usize {
        let raster = kind == OpKind::Raster;
        if let Some(i) = self.ops.iter().position(|o| o.kind == kind) {
            return i;
        }
        if let Some(i) = self.ops.iter().position(|o| (o.kind == OpKind::Raster) == raster) {
            return i;
        }
        let n = self.ops.len();
        self.ops.push(Op {
            name: if raster { "Fotka".into() } else { "Obrys".into() },
            color: OP_COLORS[n % OP_COLORS.len()],
            kind,
            ..Op::default()
        });
        n
    }
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
    pub fn from_json(s: &str) -> Result<Project, String> {
        let mut p: Project = serde_json::from_str(s).map_err(|e| e.to_string())?;
        if p.version < 2 {
            // verze 1 měla u výplně jen jeden výkon a rychlost
            for op in p.ops.iter_mut().filter(|o| matches!(o.kind, OpKind::Fill | OpKind::FillOutline)) {
                op.fill_power = op.power;
                op.fill_speed = op.speed;
            }
            p.version = 2;
        }
        if p.ops.is_empty() {
            p.ops = Project::default().ops;
        }
        let max_id = p.objects.iter().map(|o| o.id).max().unwrap_or(0);
        p.next_id = p.next_id.max(max_id + 1);
        for o in &mut p.objects {
            o.op = o.op.min(p.ops.len() - 1);
        }
        Ok(p)
    }
}
