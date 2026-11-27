//! G-code pro laser (port core-gcode.js): LinuxCNC (M67/M68 analog), GRBL.

use crate::geom::P;
use crate::model::{LaserMode, Machine, Op};
use std::fmt::Write;

pub struct Chain {
    pub pts: Vec<P>,
    /// výkon % pro každý bod (rastr); None = konstantní výkon operace
    pub pw: Option<Vec<f64>>,
}

pub struct OpJob {
    /// nastavení pro tento průjezd (u výplně s výkonem a rychlostí výplně)
    pub op: Op,
    pub chains: Vec<Chain>,
}

fn f3(n: f64) -> String {
    let r = (n * 1000.0).round() / 1000.0;
    let mut s = format!("{r:.3}");
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" { "0".into() } else { s }
}

/// LinuxCNC: komentáře v závorkách a bez diakritiky
fn ascii(t: &str) -> String {
    const MAP: [(&str, &str); 30] = [
        ("á", "a"), ("č", "c"), ("ď", "d"), ("é", "e"), ("ě", "e"), ("í", "i"), ("ň", "n"), ("ó", "o"), ("ř", "r"), ("š", "s"),
        ("ť", "t"), ("ú", "u"), ("ů", "u"), ("ý", "y"), ("ž", "z"), ("Á", "A"), ("Č", "C"), ("Ď", "D"), ("É", "E"), ("Ě", "E"),
        ("Í", "I"), ("Ň", "N"), ("Ó", "O"), ("Ř", "R"), ("Š", "S"), ("Ť", "T"), ("Ú", "U"), ("Ů", "U"), ("Ý", "Y"), ("Ž", "Z"),
    ];
    let mut s = t.to_string();
    for (a, b) in MAP {
        s = s.replace(a, b);
    }
    s.chars()
        .filter(|c| *c != '(' && *c != ')')
        .map(|c| if (' '..='~').contains(&c) { c } else { '?' })
        .collect()
}

struct Dialect<'a> {
    m: &'a Machine,
}

impl Dialect<'_> {
    fn lc(&self) -> bool {
        self.m.mode == LaserMode::LinuxCnc
    }
    fn comment(&self, t: &str) -> String {
        if self.lc() { format!("({})", ascii(t)) } else { format!("; {t}") }
    }
    fn q(&self, pct: f64) -> String {
        f3((pct / 100.0).clamp(0.0, 1.0) * self.m.q_max)
    }
    fn s(&self, pct: f64) -> String {
        format!("{}", (pct / 100.0 * self.m.s_max).round() as i64)
    }
    fn level(&self, pct: f64) -> String {
        if self.lc() { self.q(pct) } else { self.s(pct) }
    }
    fn power_label(&self, pct: f64) -> String {
        if self.lc() { format!("Q{}", self.q(pct)) } else { format!("S{}", self.s(pct)) }
    }
    fn off_now(&self) -> String {
        if self.lc() { format!("M68 E{} Q0", self.m.aout) } else { "M5 S0".into() }
    }
    fn off_sync(&self) -> String {
        if self.lc() { format!("M67 E{} Q0", self.m.aout) } else { "M5".into() }
    }
    fn on_sync(&self, pct: f64) -> String {
        if self.lc() { format!("M67 E{} Q{}", self.m.aout, self.q(pct)) } else { format!("M4 S{}", self.s(pct)) }
    }
}

pub struct GcodeOut {
    pub text: String,
    pub burn: f64,
    pub travel: f64,
    /// odhad času (s)
    pub seconds: f64,
}

pub fn build(jobs: &[OpJob], m: &Machine, name: &str) -> GcodeOut {
    let d = Dialect { m };
    let mut l: Vec<String> = Vec::new();
    let tx = |p: &P| format!("X{} Y{}", f3(p[0]), f3(p[1]));
    let now = chrono::Local::now().format("%d.%m.%Y %H:%M");
    l.push(d.comment(&format!("{name} - LaserEdit, {now}")));
    for j in jobs {
        let op = &j.op;
        l.push(d.comment(&format!(
            " {}: {}% ({}) F{} x{}",
            op.name,
            f3(op.power),
            d.power_label(op.power),
            f3(op.speed),
            op.passes
        )));
    }
    match m.mode {
        LaserMode::Grbl => l.push(d.comment("vyzaduje GRBL laser mode ($32=1)")),
        LaserMode::LinuxCnc => l.push(d.comment(&format!(
            "laser: analogovy vystup E{}, Q 0..{}; M3/M4/M5 laser neovladaji",
            m.aout,
            f3(m.q_max)
        ))),
        LaserMode::M5 => {}
    }
    l.extend(["G21", "G90", "G17", "G94"].map(String::from));
    l.push(d.off_now());
    l.extend(m.header.lines().filter(|s| !s.trim().is_empty()).map(String::from));

    let mut air_on = false;
    let mut z_done = false;
    let (mut burn, mut travel, mut secs) = (0.0, 0.0, 0.0);
    let mut cur: P = [0.0, 0.0];
    for j in jobs {
        let op = &j.op;
        if j.chains.is_empty() {
            continue;
        }
        l.push(String::new());
        l.push(d.comment(&format!("===== {} =====", op.name)));
        if op.air && !air_on {
            l.push("M8".into());
            air_on = true;
        }
        if !op.air && air_on {
            l.push("M9".into());
            air_on = false;
        }
        let speed = op.speed.max(1.0);
        for pass in 1..=op.passes.max(1) {
            if op.passes > 1 {
                l.push(d.comment(&format!("pruchod {pass}/{}", op.passes)));
            }
            if m.mode == LaserMode::Grbl {
                l.push("M4 S0".into());
            }
            let mut last_f: Option<f64> = None;
            for ch in &j.chains {
                let p = &ch.pts;
                if p.len() < 2 {
                    continue;
                }
                let t = (p[0][0] - cur[0]).hypot(p[0][1] - cur[1]);
                travel += t;
                secs += t / m.travel.max(1.0) * 60.0;
                if m.use_z && !z_done {
                    l.push(format!("G0 Z{}", f3(m.z_safe)));
                    l.push(format!("G0 {}", tx(&p[0])));
                    l.push(format!("G0 Z{}", f3(m.z_work)));
                    z_done = true;
                } else {
                    l.push(format!("G0 {}", tx(&p[0])));
                }
                let mut last_p: Option<f64> = None;
                if ch.pw.is_none() && m.mode != LaserMode::Grbl {
                    l.push(if m.mode == LaserMode::M5 { format!("M4 S{}", d.s(op.power)) } else { d.on_sync(op.power) });
                    last_p = Some(op.power);
                }
                for i in 1..p.len() {
                    let seg = (p[i][0] - p[i - 1][0]).hypot(p[i][1] - p[i - 1][1]);
                    let power = ch.pw.as_ref().map(|v| v[i]).unwrap_or(op.power);
                    if power > 0.0 {
                        burn += seg;
                    }
                    secs += seg / speed * 60.0;
                    let mut line = format!("G1 {}", tx(&p[i]));
                    if last_p != Some(power) {
                        match m.mode {
                            LaserMode::Grbl => {
                                let _ = write!(line, " S{}", d.level(power));
                            }
                            LaserMode::M5 => l.push(if power > 0.0 { format!("M4 S{}", d.level(power)) } else { "M5".into() }),
                            // LinuxCNC: M67 se projeví přesně na začátku tohoto G1
                            LaserMode::LinuxCnc => l.push(d.on_sync(power)),
                        }
                        last_p = Some(power);
                    }
                    if last_f != Some(speed) {
                        let _ = write!(line, " F{}", f3(speed));
                        last_f = Some(speed);
                    }
                    l.push(line);
                }
                // LinuxCNC: M67 Q0 se projeví na začátku dalšího pohybu – dráha se dopálí celá
                if m.mode != LaserMode::Grbl && last_p != Some(0.0) {
                    l.push(d.off_sync());
                }
                cur = *p.last().unwrap();
            }
            if m.mode == LaserMode::Grbl {
                l.push("M5 S0".into());
            }
        }
    }
    if air_on {
        l.push("M9".into());
    }
    l.push(String::new());
    l.push(d.off_now());
    if m.use_z {
        l.push(format!("G0 Z{}", f3(m.z_safe)));
    }
    l.extend(m.footer.lines().filter(|s| !s.trim().is_empty()).map(String::from));
    if m.return_home {
        l.push("G0 X0 Y0".into());
        secs += cur[0].hypot(cur[1]) / m.travel.max(1.0) * 60.0;
    }
    l.push("M2".into());
    let mut text = l.join("\n");
    text.push('\n');
    GcodeOut { text, burn, travel, seconds: secs }
}

/// Rámeček kolem práce (pts = rohy, uzavřené), pct = výkon % (0 = laser nesvítí).
pub fn frame(pts: &[P], pct: f64, m: &Machine, name: &str) -> String {
    let d = Dialect { m };
    let tx = |p: &P| format!("X{} Y{}", f3(p[0]), f3(p[1]));
    let mut l = vec![
        d.comment(&format!(
            "ramecek {name} {}",
            if pct > 0.0 { format!("vykon {}", d.power_label(pct)) } else { "laser vypnuty".into() }
        )),
        "G21".into(),
        "G90".into(),
        d.off_now(),
    ];
    if m.use_z {
        l.push(format!("G0 Z{}", f3(m.z_safe)));
    }
    l.push(format!("G0 {}", tx(&pts[0])));
    if m.use_z {
        l.push(format!("G0 Z{}", f3(m.z_work)));
    }
    if pct > 0.0 {
        l.push(if d.lc() { d.on_sync(pct) } else { format!("M3 S{}", d.level(pct)) });
    }
    for (i, p) in pts.iter().skip(1).enumerate() {
        l.push(if i == 0 { format!("G1 {} F{}", tx(p), f3(m.travel)) } else { format!("G1 {}", tx(p)) });
    }
    l.push(d.off_now());
    if m.use_z {
        l.push(format!("G0 Z{}", f3(m.z_safe)));
    }
    if m.return_home {
        l.push("G0 X0 Y0".into());
    }
    l.push("M2".into());
    l.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linuxcnc_square() {
        let op = Op { name: "Řez".into(), power: 50.0, speed: 600.0, ..Op::default() };
        let m = Machine::default();
        let jobs = [OpJob {
            op: op.clone(),
            chains: vec![Chain { pts: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], pw: None }],
        }];
        let g = build(&jobs, &m, "test");
        assert!(g.text.contains("( Rez: 50% Q0.5 F600 x1)"), "{}", g.text);
        assert!(g.text.contains("M67 E0 Q0.5\nG1 X10 Y0 F600\nG1 X10 Y10\nM67 E0 Q0\n"), "{}", g.text);
        assert!(g.text.ends_with("G0 X0 Y0\nM2\n"));
        assert!((g.burn - 20.0).abs() < 1e-9);
    }

    #[test]
    fn f3_format() {
        assert_eq!(f3(1.0), "1");
        assert_eq!(f3(-0.0001), "0");
        assert_eq!(f3(2.5), "2.5");
        assert_eq!(f3(0.12345), "0.123");
    }
}
