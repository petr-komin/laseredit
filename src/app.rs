//! Okno aplikace: plátno ve strojových souřadnicích, panel objektů, operace, stroj, export.

use crate::engine::{self, Engine, IMG_MM_PER_PX};
use crate::gcode;
use crate::geom::{BBox, P};
use crate::model::*;
use crate::store::{self, Settings};
use crate::text;
use egui::{Color32, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

const UNDO_MAX: usize = 100;

const HELP: &str = "Plátno
  kolečko – zoom, prostřední / pravé tlačítko nebo mezerník + tažení – posun
  dvojklik do prázdna nebo F – zobrazit vše
  tažení objektu – posun (po 0,5 mm, se Shiftem volně)
  bílý čtvereček – zvětšení, kolečko nahoře – otočení (po 5°, se Shiftem volně)
  Shift/Ctrl + klik – výběr více objektů

Klávesy
  T nový text · Ctrl+E vložit SVG · Ctrl+I vložit obrázek
  šipky posun 1 mm (Shift 10 mm, Alt 0,1 mm)
  Delete smazat (s potvrzením) · Ctrl+D duplikovat · Ctrl+A vybrat vše · Esc zrušit výběr
  Ctrl+Z zpět · Ctrl+Y znovu
  Ctrl+S uložit · Ctrl+O otevřít · Ctrl+G exportovat G-code

Souřadnice jsou strojové: zelený kříž = X0 Y0, X/Y objektu = jeho levý dolní roh.
Export uloží projekt (.lep) a vedle něj G-code (.ngc) se stejným jménem.
Oblíbená písma (Úpravy → Oblíbená písma…, nebo ☆ vedle výběru písma) jsou ve výběru nahoře.
Projekt obsahuje i písma a obrázky – stačí přenést jeden soubor.";

#[derive(Clone)]
struct Snapshot {
    objects: Vec<Obj>,
    ops: Vec<Op>,
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    None,
    Pan,
    Move { start: P, last: P },
    Scale { anchor: P, start_w: f64, start_h: f64, start_sx: f64, start_sy: f64, start_x: f64, start_y: f64 },
    Rotate { center: P, start_angle: f64, start_rot: f64 },
}

pub struct LaserApp {
    proj: Project,
    path: Option<PathBuf>,
    engine: Engine,
    settings: Settings,
    sel: Vec<u64>,
    // pohled: střed (mm) a měřítko (px/mm)
    view_c: P,
    zoom: f64,
    fit_pending: bool,
    frames: u32,
    drag: Drag,
    // zpět / znovu
    committed: Snapshot,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    pending_since: Option<Instant>,
    // ukládání
    dirty: bool,
    autosave_due: Option<Instant>,
    // náhledy bitmap: id → (klíč, textura)
    textures: HashMap<u64, (String, egui::TextureHandle)>,
    show_fill: bool,
    font_filter: String,
    toast: Option<(String, Instant, bool)>,
    stats: Option<(String, Instant)>,
    space_down: bool,
    /// čeká na potvrzení smazání těchto objektů
    confirm_delete: Option<Vec<u64>>,
    /// okno oblíbených písem
    fonts_win: bool,
    fonts_win_filter: String,
    /// náhledy písem: rodina → obrysy (mm, účaří y=0)
    font_previews: HashMap<String, Option<Arc<Vec<Vec<P>>>>>,
    font_previews_text: String,
}

fn now_plus(s: u64) -> Instant {
    Instant::now() + Duration::from_secs(s)
}

impl LaserApp {
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Self {
        let mut style = (*cc.egui_ctx.global_style()).clone();
        style.spacing.item_spacing = vec2(6.0, 5.0);
        cc.egui_ctx.set_global_style(style);
        let settings = store::load_settings();
        let engine = Engine::new();
        install_fonts(&cc.egui_ctx, &engine);
        let mut app = LaserApp {
            proj: Project { machine: settings.machine.clone(), ..Project::default() },
            path: None,
            engine,
            settings,
            sel: vec![],
            view_c: [150.0, 100.0],
            zoom: 2.0,
            fit_pending: true,
            frames: 0,
            drag: Drag::None,
            committed: Snapshot { objects: vec![], ops: vec![] },
            undo: vec![],
            redo: vec![],
            pending_since: None,
            dirty: false,
            autosave_due: None,
            textures: HashMap::new(),
            show_fill: true,
            font_filter: String::new(),
            toast: None,
            stats: None,
            space_down: false,
            confirm_delete: None,
            fonts_win: false,
            fonts_win_filter: String::new(),
            font_previews: HashMap::new(),
            font_previews_text: String::new(),
        };
        if let Some(p) = open {
            app.open_path(&p);
        } else if let Some((proj, path)) = store::load_autosave() {
            app.proj = proj;
            app.path = path;
            app.dirty = true;
            app.notify("Obnoven poslední stav (automatické uložení).", false);
        }
        app.engine.update(&mut app.proj);
        app.committed = app.snapshot();
        app
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { objects: self.proj.objects.clone(), ops: self.proj.ops.clone() }
    }

    fn notify(&mut self, msg: impl Into<String>, err: bool) {
        self.toast = Some((msg.into(), Instant::now(), err));
    }

    /// Volá se po každé změně projektu (zpět se uloží až po dokončení úpravy).
    fn changed(&mut self) {
        self.pending_since = Some(Instant::now());
        self.dirty = true;
        self.autosave_due = Some(now_plus(3));
        self.stats = None;
    }

    fn commit_now(&mut self) {
        if self.pending_since.take().is_some() {
            let snap = self.snapshot();
            let prev = std::mem::replace(&mut self.committed, snap);
            self.undo.push(prev);
            if self.undo.len() > UNDO_MAX {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    fn do_undo(&mut self) {
        self.commit_now();
        if let Some(s) = self.undo.pop() {
            let cur = std::mem::replace(&mut self.committed, s.clone());
            self.redo.push(cur);
            self.proj.objects = s.objects;
            self.proj.ops = s.ops;
            self.after_restore();
        }
    }

    fn do_redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            let cur = std::mem::replace(&mut self.committed, s.clone());
            self.undo.push(cur);
            self.proj.objects = s.objects;
            self.proj.ops = s.ops;
            self.after_restore();
        }
    }

    fn after_restore(&mut self) {
        self.sel.retain(|id| self.proj.objects.iter().any(|o| o.id == *id));
        self.engine.update(&mut self.proj);
        self.dirty = true;
        self.autosave_due = Some(now_plus(3));
        self.stats = None;
    }

    fn reset_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.pending_since = None;
        self.committed = self.snapshot();
    }

    /* ---------- soubory ---------- */

    fn title(&self) -> String {
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string());
        format!("{}{} – Laser Edit {}", if self.dirty { "• " } else { "" }, name.unwrap_or_else(|| "nový projekt".into()), crate::VERSION)
    }

    fn job_name(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "kresba".into())
    }

    fn last_dir(&self) -> Option<PathBuf> {
        self.path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| self.settings.last_dir.clone())
    }

    fn new_project(&mut self) {
        self.proj = Project { machine: self.proj.machine.clone(), ..Project::default() };
        self.path = None;
        self.sel.clear();
        self.textures.clear();
        self.engine.update(&mut self.proj);
        self.reset_history();
        self.dirty = false;
        store::clear_autosave();
        self.fit_pending = true;
    }

    fn open_path(&mut self, p: &Path) {
        let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        match ext.as_str() {
            "lep" | "json" => match std::fs::read_to_string(p).map_err(|e| e.to_string()).and_then(|s| Project::from_json(&s)) {
                Ok(proj) => {
                    self.proj = proj;
                    self.path = Some(p.to_path_buf());
                    self.settings.last_dir = p.parent().map(Path::to_path_buf);
                    self.sel.clear();
                    self.textures.clear();
                    self.engine.update(&mut self.proj);
                    self.reset_history();
                    self.dirty = false;
                    self.fit_pending = true;
                    self.notify(format!("Otevřeno: {}", p.display()), false);
                }
                Err(e) => self.notify(format!("Projekt nejde otevřít: {e}"), true),
            },
            "svg" | "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "tif" | "tiff" => match std::fs::read(p) {
                Ok(data) => {
                    let name = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    self.settings.last_dir = p.parent().map(Path::to_path_buf);
                    if ext == "svg" { self.add_svg(data, name) } else { self.add_image(data, name) }
                }
                Err(e) => self.notify(format!("Soubor nejde načíst: {e}"), true),
            },
            _ => self.notify(format!("Neznámý typ souboru: {}", p.display()), true),
        }
    }

    fn dialog_open(&mut self) {
        let mut d = rfd::FileDialog::new()
            .add_filter("Laser Edit projekt", &["lep"])
            .add_filter("Vše podporované", &["lep", "svg", "png", "jpg", "jpeg", "bmp", "gif", "webp", "tif", "tiff"]);
        if let Some(dir) = self.last_dir() {
            d = d.set_directory(dir);
        }
        if let Some(p) = d.pick_file() {
            self.open_path(&p);
        }
    }

    fn dialog_insert(&mut self, svg: bool) {
        let mut d = rfd::FileDialog::new();
        d = if svg {
            d.add_filter("SVG", &["svg"])
        } else {
            d.add_filter("Obrázky", &["png", "jpg", "jpeg", "bmp", "gif", "webp", "tif", "tiff"])
        };
        if let Some(dir) = self.last_dir() {
            d = d.set_directory(dir);
        }
        if let Some(files) = d.pick_files() {
            for p in files {
                self.open_path(&p);
            }
        }
    }

    fn save(&mut self, save_as: bool) -> bool {
        let path = match (&self.path, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let mut d = rfd::FileDialog::new().add_filter("Laser Edit projekt", &["lep"]).set_file_name(format!("{}.lep", self.job_name()));
                if let Some(dir) = self.last_dir() {
                    d = d.set_directory(dir);
                }
                match d.save_file() {
                    Some(p) => {
                        if p.extension().is_none() { p.with_extension("lep") } else { p }
                    }
                    None => return false,
                }
            }
        };
        self.commit_now();
        match store::write_atomic(&path, self.proj.to_json().as_bytes()) {
            Ok(()) => {
                self.path = Some(path.clone());
                self.settings.last_dir = path.parent().map(Path::to_path_buf);
                self.dirty = false;
                store::save_autosave(&self.proj, self.path.as_deref());
                self.autosave_due = None;
                true
            }
            Err(e) => {
                self.notify(format!("Uložení selhalo: {e}"), true);
                false
            }
        }
    }

    /// Ctrl+G: uloží projekt a vedle něj G-code (.ngc) pro LinuxCNC.
    fn export(&mut self) {
        if self.proj.objects.is_empty() {
            self.notify("Není co exportovat – vlož text, SVG nebo obrázek.", true);
            return;
        }
        if !self.save(false) {
            return;
        }
        let Some(path) = self.path.clone() else { return };
        let ngc = path.with_extension("ngc");
        let (jobs, warnings) = self.engine.jobs(&self.proj);
        if jobs.is_empty() {
            self.notify("Žádná dráha k pálení (operace vypnuté nebo objekty skryté).", true);
            return;
        }
        let g = gcode::build(&jobs, &self.proj.machine, &self.job_name());
        match store::write_atomic(&ngc, g.text.as_bytes()) {
            Ok(()) => {
                let mut msg = format!("G-code uložen: {}\nčas ≈ {}, pálení {:.1} m", ngc.display(), fmt_time(g.seconds), g.burn / 1000.0);
                for w in warnings {
                    msg.push_str("\n⚠ ");
                    msg.push_str(&w);
                }
                self.notify(msg, false);
            }
            Err(e) => self.notify(format!("G-code nejde uložit: {e}"), true),
        }
    }

    fn export_frame(&mut self) {
        if !self.save(false) {
            return;
        }
        let Some(path) = self.path.clone() else { return };
        let (jobs, _) = self.engine.jobs(&self.proj);
        let Some(b) = engine::jobs_bbox(&jobs) else {
            self.notify("Není z čeho udělat rámeček.", true);
            return;
        };
        let pts = [[b.x0, b.y0], [b.x1, b.y0], [b.x1, b.y1], [b.x0, b.y1], [b.x0, b.y0]];
        let name = format!("{}_ramecek", self.job_name());
        let txt = gcode::frame(&pts, self.proj.machine.frame_power, &self.proj.machine, &name);
        let p = path.with_file_name(format!("{name}.ngc"));
        match store::write_atomic(&p, txt.as_bytes()) {
            Ok(()) => self.notify(
                format!("Rámeček uložen: {}\nX {:.1}…{:.1}  Y {:.1}…{:.1} mm", p.display(), b.x0, b.x1, b.y0, b.y1),
                false,
            ),
            Err(e) => self.notify(format!("Rámeček nejde uložit: {e}"), true),
        }
    }

    /* ---------- objekty ---------- */

    fn add_obj(&mut self, mut o: Obj) {
        o.id = self.proj.new_id();
        self.proj.objects.push(o);
        let id = self.proj.objects.last().unwrap().id;
        self.engine.update(&mut self.proj);
        let g = self.engine.geo.get(&id);
        let err = g.and_then(|g| g.error.clone());
        let warns = g.map(|g| g.warnings.clone()).unwrap_or_default();
        let o = self.proj.objects.last_mut().unwrap();
        if o.is_image() {
            // obrázek: šířka max. 100 mm
            let (w, _) = o.nat_wh();
            let s = (100.0 / w).min(1.0);
            o.sx = s;
            o.sy = s;
        }
        let (w, h) = o.size();
        let p = [(self.view_c[0] - w / 2.0).round(), (self.view_c[1] - h / 2.0).round()];
        let o = self.proj.objects.last_mut().unwrap();
        o.x = p[0];
        o.y = p[1];
        self.sel = vec![id];
        self.changed();
        if let Some(e) = err {
            self.notify(e, true);
        } else if !warns.is_empty() {
            self.notify(warns.join("\n"), false);
        }
    }

    fn add_text(&mut self) {
        let font = self.engine.default_font_key();
        let op = self.proj.op_for(OpKind::Fill);
        let o = Obj { name: "Text".into(), kind: ObjKind::Text(TextCfg { font, ..TextCfg::default() }), op, ..Obj::default() };
        self.add_obj(o);
    }

    fn add_svg(&mut self, data: Vec<u8>, file: String) {
        let op = self.proj.op_for(OpKind::Outline);
        let o = Obj { name: file.clone(), kind: ObjKind::Svg { data: Arc::new(data), file }, op, ..Obj::default() };
        self.add_obj(o);
    }

    fn add_image(&mut self, data: Vec<u8>, file: String) {
        let op = self.proj.op_for(OpKind::Raster);
        let o = Obj {
            name: file.clone(),
            kind: ObjKind::Image { data: Arc::new(data), file, raster: RasterCfg::default() },
            op,
            ..Obj::default()
        };
        self.add_obj(o);
    }

    /// Smazání vybraných objektů – nejdřív se zeptá (viz confirm_delete_ui).
    fn delete_sel(&mut self) {
        if !self.sel.is_empty() {
            self.confirm_delete = Some(self.sel.clone());
        }
    }

    fn delete_ids(&mut self, ids: &[u64]) {
        self.proj.objects.retain(|o| !ids.contains(&o.id));
        self.sel.retain(|id| !ids.contains(id));
        self.changed();
    }

    /// Obrysy ukázkového textu v daném písmu (pro náhled), s mezipamětí.
    fn font_preview(&mut self, family: &str) -> Option<Arc<Vec<Vec<P>>>> {
        if self.font_previews_text != self.settings.preview_text {
            self.font_previews.clear();
            self.font_previews_text = self.settings.preview_text.clone();
        }
        if let Some(p) = self.font_previews.get(family) {
            return p.clone();
        }
        let r = self.engine.fonts.load(family, "Regular").and_then(|fd| {
            let cfg = TextCfg { text: self.settings.preview_text.lines().next().unwrap_or("").to_string(), size: 10.0, ..TextCfg::default() };
            let shapes = text::layout(&cfg, &fd, 0.05).ok()?;
            Some(Arc::new(shapes.into_iter().flat_map(|sh| sh.polys).map(|mut p| {
                if p.closed && !p.pts.is_empty() {
                    p.pts.push(p.pts[0]);
                }
                p.pts
            }).collect::<Vec<_>>()))
        });
        self.font_previews.insert(family.to_string(), r.clone());
        r
    }

    /// Okno „Oblíbená písma“: seznam všech písem s náhledem a zaškrtnutím oblíbených.
    fn fonts_window(&mut self, ctx: &egui::Context) {
        if !self.fonts_win {
            return;
        }
        let mut open = true;
        let mut save = false;
        egui::Window::new("Oblíbená písma")
            .open(&mut open)
            .default_size([560.0, 620.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.label("Zaškrtni písma, která používáš. Ve výběru písma budou nahoře se ★, případně jen ona (volba „jen oblíbená“).");
                egui::Grid::new("fw_top").num_columns(2).show(ui, |ui| {
                    ui.label("Hledat");
                    ui.add(egui::TextEdit::singleline(&mut self.fonts_win_filter).hint_text("název písma…").desired_width(250.0));
                    ui.end_row();
                    ui.label("Ukázka");
                    save |= ui.add(egui::TextEdit::singleline(&mut self.settings.preview_text).desired_width(250.0)).lost_focus();
                    ui.end_row();
                });
                ui.horizontal(|ui| {
                    save |= ui.checkbox(&mut self.settings.fav_only, "ve výběru písma jen oblíbená").changed();
                    ui.label(egui::RichText::new(format!("oblíbených: {}", self.settings.fav_fonts.len())).weak());
                    if !self.settings.fav_fonts.is_empty() && ui.small_button("zrušit všechna").clicked() {
                        self.settings.fav_fonts.clear();
                        save = true;
                    }
                });
                ui.separator();
                let f = self.fonts_win_filter.to_lowercase();
                // oblíbená nahoře, pak ostatní
                let mut list: Vec<String> = self.engine.fonts.families.iter().filter(|n| f.is_empty() || n.to_lowercase().contains(&f)).cloned().collect();
                list.sort_by_key(|n| !self.settings.fav_fonts.contains(n));
                let row_h = 46.0;
                egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, row_h, list.len(), |ui, range| {
                    for name in &list[range] {
                        let mut fav = self.settings.fav_fonts.contains(name);
                        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h - ui.spacing().item_spacing.y), Sense::click());
                        let vis = ui.visuals();
                        if resp.hovered() {
                            ui.painter().rect_filled(rect, 3.0, vis.widgets.hovered.weak_bg_fill);
                        } else if fav {
                            ui.painter().rect_filled(rect, 3.0, vis.faint_bg_color);
                        }
                        // hvězda + název
                        let star = if fav { "★" } else { "☆" };
                        let star_col = if fav { Color32::from_rgb(240, 190, 60) } else { vis.weak_text_color() };
                        ui.painter().text(rect.left_center() + vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, star, egui::FontId::proportional(18.0), star_col);
                        ui.painter().text(
                            rect.left_top() + vec2(34.0, 4.0),
                            egui::Align2::LEFT_TOP,
                            name,
                            egui::FontId::proportional(13.0),
                            vis.text_color(),
                        );
                        // náhled obrysů
                        let prev_rect = Rect::from_min_max(pos2(rect.left() + 34.0, rect.top() + 20.0), pos2(rect.right() - 6.0, rect.bottom() - 3.0));
                        match self.font_preview(name) {
                            Some(polys) => {
                                // 10 mm písmo: výška verzálek ~7 mm → škálovat na výšku řádku
                                let k = prev_rect.height() / 9.0;
                                let base = prev_rect.bottom() - 2.5 * k;
                                let clip = ui.painter().with_clip_rect(prev_rect);
                                let col = ui.visuals().strong_text_color();
                                for pts in polys.iter() {
                                    let v: Vec<Pos2> = pts.iter().map(|p| pos2(prev_rect.left() + p[0] as f32 * k, base - p[1] as f32 * k)).collect();
                                    if v.first().is_some_and(|p| p.x > prev_rect.right()) {
                                        continue;
                                    }
                                    clip.add(egui::Shape::line(v, Stroke::new(1.0, col)));
                                }
                            }
                            None => {
                                ui.painter().text(prev_rect.left_center(), egui::Align2::LEFT_CENTER, "(náhled nejde vytvořit)", egui::FontId::proportional(11.0), ui.visuals().weak_text_color());
                            }
                        }
                        if resp.on_hover_text("kliknutím přidat / odebrat z oblíbených").clicked() {
                            fav = !fav;
                            if fav {
                                self.settings.fav_fonts.push(name.clone());
                            } else {
                                self.settings.fav_fonts.retain(|n| n != name);
                            }
                            save = true;
                        }
                    }
                });
            });
        if save {
            store::save_settings(&self.settings);
        }
        if !open {
            self.fonts_win = false;
            store::save_settings(&self.settings);
        }
    }

    fn confirm_delete_ui(&mut self, ctx: &egui::Context) {
        let Some(ids) = self.confirm_delete.clone() else { return };
        let names: Vec<String> = self.proj.objects.iter().filter(|o| ids.contains(&o.id)).map(|o| o.name.clone()).collect();
        if names.is_empty() {
            self.confirm_delete = None;
            return;
        }
        let mut answer: Option<bool> = None;
        // okno se při prvním snímku jen měří – bez překreslení by se ukázalo až po pohybu myši
        ctx.request_repaint();
        let r = egui::Modal::new(egui::Id::unique("confirm_delete")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.heading("Smazat?");
            ui.add_space(4.0);
            if names.len() == 1 {
                ui.label(format!("Opravdu smazat objekt „{}“?", names[0]));
            } else {
                let list = names.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
                let more = if names.len() > 5 { format!(" a dalších {}", names.len() - 5) } else { String::new() };
                ui.label(format!("Opravdu smazat {} objektů ({list}{more})?", names.len()));
            }
            ui.label(egui::RichText::new("Vrátit jde i potom přes Ctrl+Z.").weak());
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let del = ui.add(egui::Button::new(egui::RichText::new("Smazat").strong()).fill(Color32::from_rgb(130, 40, 40)));
                if del.clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                    answer = Some(true);
                }
                if ui.button("Zrušit").clicked() {
                    answer = Some(false);
                }
                ui.label(egui::RichText::new("Enter = smazat, Esc = zrušit").weak().small());
            });
        });
        if r.should_close() && answer.is_none() {
            answer = Some(false);
        }
        match answer {
            Some(true) => {
                self.confirm_delete = None;
                self.delete_ids(&ids);
            }
            Some(false) => self.confirm_delete = None,
            None => {}
        }
    }

    fn duplicate_sel(&mut self) {
        let mut new_sel = vec![];
        let copies: Vec<Obj> = self.proj.objects.iter().filter(|o| self.sel.contains(&o.id)).cloned().collect();
        for mut o in copies {
            o.id = self.proj.new_id();
            o.x += 5.0;
            o.y -= 5.0;
            new_sel.push(o.id);
            self.proj.objects.push(o);
        }
        if !new_sel.is_empty() {
            self.sel = new_sel;
            self.engine.update(&mut self.proj);
            self.changed();
        }
    }

    fn move_sel(&mut self, dx: f64, dy: f64) {
        let sel = self.sel.clone();
        let mut any = false;
        for o in self.proj.objects.iter_mut().filter(|o| sel.contains(&o.id) && !o.locked) {
            o.x += dx;
            o.y += dy;
            any = true;
        }
        if any {
            self.changed();
        }
    }

    fn sel_bbox(&self) -> Option<BBox> {
        let mut b = BBox::empty();
        for o in self.proj.objects.iter().filter(|o| self.sel.contains(&o.id)) {
            b.union(&o.world_bbox());
        }
        if b.is_empty() { None } else { Some(b) }
    }

    fn all_bbox(&self) -> Option<BBox> {
        let mut b = BBox::empty();
        for o in self.proj.objects.iter().filter(|o| o.visible) {
            b.union(&o.world_bbox());
        }
        if b.is_empty() { None } else { Some(b) }
    }

    /* ---------- pohled ---------- */

    fn to_screen(&self, rect: Rect, p: P) -> Pos2 {
        let c = rect.center();
        pos2(
            c.x + ((p[0] - self.view_c[0]) * self.zoom) as f32,
            c.y - ((p[1] - self.view_c[1]) * self.zoom) as f32,
        )
    }

    fn to_world(&self, rect: Rect, s: Pos2) -> P {
        let c = rect.center();
        [self.view_c[0] + (s.x - c.x) as f64 / self.zoom, self.view_c[1] - (s.y - c.y) as f64 / self.zoom]
    }

    fn fit(&mut self, rect: Rect) {
        let m = &self.proj.machine;
        let mut b = self.all_bbox().unwrap_or(BBox { x0: 0.0, y0: 0.0, x1: m.area_w, y1: m.area_h });
        b.add([0.0, 0.0]);
        let (w, h) = (b.w().max(10.0), b.h().max(10.0));
        self.zoom = ((rect.width() as f64 - 60.0) / w).min((rect.height() as f64 - 60.0) / h).clamp(0.05, 200.0);
        self.view_c = [(b.x0 + b.x1) / 2.0, (b.y0 + b.y1) / 2.0];
    }

    /* ---------- klávesy ---------- */

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.confirm_delete.is_some() {
            return; // klávesy si bere potvrzovací okno
        }
        let typing = ctx.egui_wants_keyboard_input();
        let ctrl = Modifiers::COMMAND;
        let act = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if act(ctrl, Key::S) {
            self.save(false);
        }
        if act(ctrl | Modifiers::SHIFT, Key::S) {
            self.save(true);
        }
        if act(ctrl, Key::O) {
            self.dialog_open();
        }
        if act(ctrl, Key::G) {
            self.export();
        }
        if act(ctrl, Key::I) {
            self.dialog_insert(false);
        }
        if act(ctrl, Key::E) {
            self.dialog_insert(true);
        }
        if typing {
            return;
        }
        if act(ctrl | Modifiers::SHIFT, Key::Z) || act(ctrl, Key::Y) {
            self.do_redo();
        }
        if act(ctrl, Key::Z) {
            self.do_undo();
        }
        if act(ctrl, Key::D) {
            self.duplicate_sel();
        }
        if act(ctrl, Key::A) {
            self.sel = self.proj.objects.iter().map(|o| o.id).collect();
        }
        if act(Modifiers::NONE, Key::Delete) || act(Modifiers::NONE, Key::Backspace) {
            self.delete_sel();
        }
        if act(Modifiers::NONE, Key::T) {
            self.add_text();
        }
        if act(Modifiers::NONE, Key::Escape) {
            self.sel.clear();
        }
        for (m, step) in [(Modifiers::NONE, 1.0), (Modifiers::SHIFT, 10.0), (Modifiers::ALT, 0.1)] {
            if act(m, Key::ArrowLeft) {
                self.move_sel(-step, 0.0);
            }
            if act(m, Key::ArrowRight) {
                self.move_sel(step, 0.0);
            }
            if act(m, Key::ArrowUp) {
                self.move_sel(0.0, step);
            }
            if act(m, Key::ArrowDown) {
                self.move_sel(0.0, -step);
            }
        }
        if act(Modifiers::NONE, Key::F) {
            self.fit_pending = true;
        }
        self.space_down = ctx.input(|i| i.key_down(Key::Space));
    }

    /* ---------- horní lišta ---------- */

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("Soubor", |ui| {
                if ui.button("Nový projekt").clicked() {
                    self.new_project();
                }
                if ui.add(egui::Button::new("Otevřít…").shortcut_text("Ctrl+O")).clicked() {
                    self.dialog_open();
                }
                ui.separator();
                if ui.add(egui::Button::new("Uložit").shortcut_text("Ctrl+S")).clicked() {
                    self.save(false);
                }
                if ui.add(egui::Button::new("Uložit jako…").shortcut_text("Ctrl+Shift+S")).clicked() {
                    self.save(true);
                }
                ui.separator();
                if ui.add(egui::Button::new("Exportovat G-code").shortcut_text("Ctrl+G")).clicked() {
                    self.export();
                }
                if ui.button("Exportovat rámeček").clicked() {
                    self.export_frame();
                }
            });
            ui.menu_button("Úpravy", |ui| {
                if ui.add_enabled(!self.undo.is_empty() || self.pending_since.is_some(), egui::Button::new("Zpět").shortcut_text("Ctrl+Z")).clicked() {
                    self.do_undo();
                }
                if ui.add_enabled(!self.redo.is_empty(), egui::Button::new("Znovu").shortcut_text("Ctrl+Y")).clicked() {
                    self.do_redo();
                }
                ui.separator();
                if ui.add(egui::Button::new("Duplikovat").shortcut_text("Ctrl+D")).clicked() {
                    self.duplicate_sel();
                }
                if ui.add(egui::Button::new("Smazat").shortcut_text("Delete")).clicked() {
                    self.delete_sel();
                }
                ui.separator();
                if ui.button("Oblíbená písma…").clicked() {
                    self.fonts_win = true;
                }
            });
            ui.menu_button("Nápověda", |ui| {
                ui.strong(format!("Laser Edit {}", crate::VERSION));
                ui.separator();
                ui.label(HELP);
            });
            ui.separator();
            if ui.button("+ Text").on_hover_text("Nový text (T)").clicked() {
                self.add_text();
            }
            if ui.button("+ SVG…").on_hover_text("Vložit SVG (Ctrl+E)").clicked() {
                self.dialog_insert(true);
            }
            if ui.button("+ Obrázek…").on_hover_text("Vložit bitmapu (Ctrl+I)").clicked() {
                self.dialog_insert(false);
            }
            ui.separator();
            if ui.button("Celé").on_hover_text("Zobrazit vše (F)").clicked() {
                self.fit_pending = true;
            }
            ui.checkbox(&mut self.show_fill, "náhled výplně");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let b = egui::Button::new(egui::RichText::new("Exportovat G-code").strong()).fill(Color32::from_rgb(40, 90, 60));
                if ui.add(b).on_hover_text("Uloží projekt (.lep) a vedle něj G-code (.ngc) – Ctrl+G").clicked() {
                    self.export();
                }
            });
        });
    }

    /* ---------- levý panel: objekty a vlastnosti ---------- */

    fn objects_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Objekty");
        if self.proj.objects.is_empty() {
            ui.label(egui::RichText::new("Žádné objekty. Přidej text (T), SVG nebo obrázek, případně soubor přetáhni do okna.").weak());
        }
        let mut changed = false;
        let mut select: Option<(u64, bool)> = None;
        let mut move_req: Option<(usize, i32)> = None;
        let n = self.proj.objects.len();
        egui::ScrollArea::vertical().id_salt("objlist").max_height(200.0).show(ui, |ui| {
            // nahoře je objekt kreslený navrch (konec seznamu)
            for i in (0..n).rev() {
                let o = &mut self.proj.objects[i];
                let op_col = self.proj.ops.get(o.op).map(|op| op.color).unwrap_or([128, 128, 128]);
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut o.visible, "").on_hover_text("viditelný / pálit").changed();
                    let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                    ui.painter().rect_filled(r, 2.0, Color32::from_rgb(op_col[0], op_col[1], op_col[2]));
                    let selected = self.sel.contains(&o.id);
                    let label = format!("{} · {}{}", o.kind_label(), o.name, if o.locked { " 🔒" } else { "" });
                    let resp = ui.selectable_label(selected, label);
                    if resp.clicked() {
                        select = Some((o.id, ui.input(|i| i.modifiers.shift || i.modifiers.command)));
                    }
                    if selected {
                        if ui.small_button("⏶").on_hover_text("dopředu").clicked() {
                            move_req = Some((i, 1));
                        }
                        if ui.small_button("⏷").on_hover_text("dozadu").clicked() {
                            move_req = Some((i, -1));
                        }
                    }
                });
            }
        });
        if let Some((id, add)) = select {
            if add {
                if let Some(k) = self.sel.iter().position(|s| *s == id) {
                    self.sel.remove(k);
                } else {
                    self.sel.push(id);
                }
            } else {
                self.sel = vec![id];
            }
        }
        if let Some((i, d)) = move_req {
            let j = i as i32 + d;
            if j >= 0 && (j as usize) < n {
                self.proj.objects.swap(i, j as usize);
                changed = true;
            }
        }
        if changed {
            self.changed();
        }
        ui.separator();
        if self.sel.len() == 1 {
            let id = self.sel[0];
            self.props(ui, id);
        } else if self.sel.len() > 1 {
            ui.label(format!("Vybráno {} objektů", self.sel.len()));
            let ops: Vec<String> = self.proj.ops.iter().map(|o| o.name.clone()).collect();
            let mut set_op = None;
            ui.horizontal(|ui| {
                ui.label("Operace:");
                egui::ComboBox::from_id_salt("multi_op").selected_text("—").show_ui(ui, |ui| {
                    for (i, n) in ops.iter().enumerate() {
                        if ui.selectable_label(false, n).clicked() {
                            set_op = Some(i);
                        }
                    }
                });
            });
            if let Some(op) = set_op {
                let sel = self.sel.clone();
                for o in self.proj.objects.iter_mut().filter(|o| sel.contains(&o.id)) {
                    o.op = op;
                }
                self.changed();
            }
            self.align_buttons(ui);
        }
    }

    fn align_buttons(&mut self, ui: &mut egui::Ui) {
        let Some(sb) = self.sel_bbox() else { return };
        let multi = self.sel.len() > 1;
        ui.label(egui::RichText::new(if multi { "Zarovnat k sobě" } else { "Zarovnat k nule stroje" }).weak());
        let (x0, x1, y0, y1) = if multi { (sb.x0, sb.x1, sb.y0, sb.y1) } else { (0.0, 0.0, 0.0, 0.0) };
        let mut act: Option<u8> = None;
        ui.horizontal(|ui| {
            for (k, t, tip) in [
                (0u8, "⇤", "levé okraje"),
                (1, "↔", "středy vodorovně"),
                (2, "⇥", "pravé okraje"),
                (3, "⤒", "horní okraje"),
                (4, "↕", "středy svisle"),
                (5, "⤓", "dolní okraje"),
            ] {
                if ui.button(t).on_hover_text(tip).clicked() {
                    act = Some(k);
                }
            }
        });
        if let Some(k) = act {
            let sel = self.sel.clone();
            for o in self.proj.objects.iter_mut().filter(|o| sel.contains(&o.id) && !o.locked) {
                let b = o.world_bbox();
                let (dx, dy) = match k {
                    0 => (x0 - b.x0, 0.0),
                    1 => ((x0 + x1) / 2.0 - (b.x0 + b.x1) / 2.0, 0.0),
                    2 => (x1 - b.x1, 0.0),
                    3 => (0.0, y1 - b.y1),
                    4 => (0.0, (y0 + y1) / 2.0 - (b.y0 + b.y1) / 2.0),
                    _ => (0.0, y0 - b.y0),
                };
                o.x += dx;
                o.y += dy;
            }
            self.changed();
        }
    }

    fn props(&mut self, ui: &mut egui::Ui, id: u64) {
        let Some(idx) = self.proj.objects.iter().position(|o| o.id == id) else { return };
        let mut changed = false;
        let ops: Vec<(String, OpKind, [u8; 3])> = self.proj.ops.iter().map(|o| (o.name.clone(), o.kind, o.color)).collect();
        let families = &self.engine.fonts.families;
        let geo_err = self.engine.geo.get(&id).and_then(|g| g.error.clone());
        let mut font_change: Option<String> = None;
        let mut fav_dirty = false;
        {
            let o = &mut self.proj.objects[idx];
            ui.horizontal(|ui| {
                ui.label("Název");
                changed |= ui.text_edit_singleline(&mut o.name).changed();
            });
            if let Some(e) = &geo_err {
                ui.colored_label(Color32::LIGHT_RED, format!("⚠ {e}"));
            }
            // poloha a velikost (strojové souřadnice, levý dolní roh)
            let (w, h) = o.size();
            let (nw, nh) = o.nat_wh();
            egui::Grid::new("pos").num_columns(4).spacing([6.0, 4.0]).show(ui, |ui| {
                ui.label("X");
                changed |= ui.add(egui::DragValue::new(&mut o.x).speed(0.5).max_decimals(2).suffix(" mm")).changed();
                ui.label("Y");
                changed |= ui.add(egui::DragValue::new(&mut o.y).speed(0.5).max_decimals(2).suffix(" mm")).changed();
                ui.end_row();
                let mut ww = w;
                let mut hh = h;
                ui.label("Š");
                if ui.add(egui::DragValue::new(&mut ww).speed(0.5).max_decimals(2).range(0.1..=5000.0).suffix(" mm")).changed() {
                    let k = ww / nw;
                    let ratio = o.sy.abs() / o.sx.abs();
                    o.sx = k.copysign(o.sx);
                    if self.settings.lock_ratio {
                        o.sy = (k * ratio).copysign(o.sy);
                    }
                    changed = true;
                }
                ui.label("V");
                if ui.add(egui::DragValue::new(&mut hh).speed(0.5).max_decimals(2).range(0.1..=5000.0).suffix(" mm")).changed() {
                    let k = hh / nh;
                    let ratio = o.sx.abs() / o.sy.abs();
                    o.sy = k.copysign(o.sy);
                    if self.settings.lock_ratio {
                        o.sx = (k * ratio).copysign(o.sx);
                    }
                    changed = true;
                }
                ui.end_row();
                ui.label("Otočení");
                changed |= ui.add(egui::DragValue::new(&mut o.rot).speed(1.0).max_decimals(1).suffix(" °")).changed();
                ui.checkbox(&mut self.settings.lock_ratio, "poměr");
                ui.end_row();
            });
            ui.horizontal(|ui| {
                if ui.button("⟲ 90°").clicked() {
                    o.rot = (o.rot + 90.0) % 360.0;
                    changed = true;
                }
                if ui.button("⇋ zrcadlit").on_hover_text("zrcadlit vodorovně").clicked() {
                    o.sx = -o.sx;
                    changed = true;
                }
                if ui.button("1:1").on_hover_text("přirozená velikost").clicked() {
                    o.sx = 1f64.copysign(o.sx);
                    o.sy = 1f64.copysign(o.sy);
                    changed = true;
                }
                changed |= ui.checkbox(&mut o.locked, "🔒").on_hover_text("zamknout polohu").changed();
            });
            // operace
            ui.horizontal(|ui| {
                ui.label("Operace");
                let cur = ops.get(o.op).map(|x| x.0.clone()).unwrap_or_default();
                egui::ComboBox::from_id_salt("obj_op").selected_text(cur).show_ui(ui, |ui| {
                    for (i, (n, k, c)) in ops.iter().enumerate() {
                        let ok = (*k == OpKind::Raster) == o.is_image();
                        let txt = egui::RichText::new(format!("■ {n} ({})", k.label())).color(if ok {
                            Color32::from_rgb(c[0], c[1], c[2])
                        } else {
                            Color32::GRAY
                        });
                        changed |= ui.selectable_value(&mut o.op, i, txt).changed();
                    }
                });
            });
            if let Some((_, k, _)) = ops.get(o.op) {
                if (*k == OpKind::Raster) != o.is_image() {
                    ui.colored_label(
                        Color32::YELLOW,
                        if o.is_image() { "⚠ bitmapa potřebuje rastrovou operaci" } else { "⚠ vektor nejde pálit rastrovou operací" },
                    );
                }
            }
            ui.separator();
            match &mut o.kind {
                ObjKind::Text(t) => {
                    ui.label("Text");
                    changed |= ui.add(egui::TextEdit::multiline(&mut t.text).desired_rows(2).desired_width(f32::INFINITY)).changed();
                    let (fam, style) = text::split_key(&t.font);
                    ui.horizontal(|ui| {
                        ui.label("Písmo");
                        let favs = &mut self.settings.fav_fonts;
                        let fav_only = &mut self.settings.fav_only;
                        egui::ComboBox::from_id_salt("font").selected_text(&fam).width(170.0).height(450.0).show_ui(ui, |ui| {
                            ui.add(egui::TextEdit::singleline(&mut self.font_filter).hint_text("hledat…"));
                            ui.horizontal(|ui| {
                                ui.checkbox(fav_only, "jen oblíbená");
                                if ui.small_button("upravit…").on_hover_text("vybrat oblíbená písma s náhledem").clicked() {
                                    self.fonts_win = true;
                                }
                            });
                            ui.separator();
                            let f = self.font_filter.to_lowercase();
                            let hit = |n: &String| f.is_empty() || n.to_lowercase().contains(&f);
                            let mut fav_sorted: Vec<&String> = favs.iter().filter(|n| families.contains(n) && hit(n)).collect();
                            fav_sorted.sort_by_key(|n| n.to_lowercase());
                            for name in &fav_sorted {
                                if ui.selectable_label(**name == fam, format!("★ {name}")).clicked() {
                                    font_change = Some(text::font_key(name, &style));
                                }
                            }
                            if !*fav_only || favs.is_empty() {
                                if !fav_sorted.is_empty() {
                                    ui.separator();
                                }
                                for name in families.iter().filter(|n| hit(n) && !favs.contains(n)) {
                                    if ui.selectable_label(*name == fam, name).clicked() {
                                        font_change = Some(text::font_key(name, &style));
                                    }
                                }
                            } else if fav_sorted.is_empty() {
                                ui.label(egui::RichText::new("žádné oblíbené neodpovídá").weak());
                            }
                        });
                        let is_fav = favs.contains(&fam);
                        if ui
                            .button(if is_fav { "★" } else { "☆" })
                            .on_hover_text(if is_fav { "odebrat z oblíbených" } else { "přidat do oblíbených" })
                            .clicked()
                        {
                            if is_fav {
                                favs.retain(|n| *n != fam);
                            } else {
                                favs.push(fam.clone());
                            }
                            fav_dirty = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Řez");
                        for s in text::STYLES {
                            if ui.selectable_label(style == s, s).clicked() {
                                font_change = Some(text::font_key(&fam, s));
                            }
                        }
                    });
                    egui::Grid::new("txt").num_columns(2).show(ui, |ui| {
                        ui.label("Velikost").on_hover_text("velikost písma (em) jako v Inkscapu");
                        changed |= ui.add(egui::DragValue::new(&mut t.size).speed(0.2).range(0.5..=1000.0).max_decimals(2).suffix(" mm")).changed();
                        ui.end_row();
                        ui.label("Prostrkání");
                        changed |= ui.add(egui::DragValue::new(&mut t.spacing).speed(0.05).range(-50.0..=100.0).max_decimals(2).suffix(" mm")).changed();
                        ui.end_row();
                        ui.label("Řádkování");
                        changed |= ui.add(egui::DragValue::new(&mut t.line_height).speed(0.01).range(0.5..=5.0).max_decimals(2).suffix(" ×")).changed();
                        ui.end_row();
                        ui.label("Zarovnání");
                        ui.horizontal(|ui| {
                            changed |= ui.selectable_value(&mut t.align, Align::Left, "vlevo").changed();
                            changed |= ui.selectable_value(&mut t.align, Align::Center, "na střed").changed();
                            changed |= ui.selectable_value(&mut t.align, Align::Right, "vpravo").changed();
                        });
                        ui.end_row();
                    });
                    if (o.sx.abs() - 1.0).abs() > 1e-6 || (o.sy.abs() - 1.0).abs() > 1e-6 {
                        ui.label(
                            egui::RichText::new(format!("zvětšeno {:.0} % × {:.0} %", o.sx.abs() * 100.0, o.sy.abs() * 100.0)).weak(),
                        );
                    }
                }
                ObjKind::Svg { file, .. } => {
                    ui.label(format!("SVG: {file}"));
                    ui.label(egui::RichText::new(format!("přirozená velikost {nw:.1} × {nh:.1} mm")).weak());
                }
                ObjKind::Image { file, raster: r, .. } => {
                    ui.label(format!("Bitmapa: {file}"));
                    let px = (nw / IMG_MM_PER_PX, nh / IMG_MM_PER_PX);
                    ui.label(
                        egui::RichText::new(format!("{:.0} × {:.0} px → {:.0} DPI", px.0, px.1, px.0 / (w / 25.4))).weak(),
                    );
                    egui::Grid::new("rast").num_columns(2).show(ui, |ui| {
                        ui.label("Rozteč řádků");
                        changed |= ui.add(egui::DragValue::new(&mut r.interval).speed(0.005).range(0.03..=2.0).max_decimals(3).suffix(" mm")).changed();
                        ui.end_row();
                        ui.label("Rozptyl");
                        egui::ComboBox::from_id_salt("dith").selected_text(r.dither.label()).show_ui(ui, |ui| {
                            for d in Dither::ALL {
                                changed |= ui.selectable_value(&mut r.dither, d, d.label()).changed();
                            }
                        });
                        ui.end_row();
                        if r.dither == Dither::Threshold || r.dither != Dither::Gray && r.dither != Dither::Bayer {
                            ui.label("Práh");
                            changed |= ui.add(egui::Slider::new(&mut r.threshold, 0.05..=0.95)).changed();
                            ui.end_row();
                        }
                        ui.label("Jas");
                        changed |= ui.add(egui::Slider::new(&mut r.brightness, -100.0..=100.0)).changed();
                        ui.end_row();
                        ui.label("Kontrast");
                        changed |= ui.add(egui::Slider::new(&mut r.contrast, -100.0..=100.0)).changed();
                        ui.end_row();
                        ui.label("Gama");
                        changed |= ui.add(egui::Slider::new(&mut r.gamma, 0.2..=3.0)).changed();
                        ui.end_row();
                        ui.label("Nájezd");
                        changed |= ui.add(egui::DragValue::new(&mut r.overscan).speed(0.1).range(0.0..=20.0).suffix(" mm")).changed();
                        ui.end_row();
                    });
                    ui.horizontal(|ui| {
                        changed |= ui.checkbox(&mut r.invert, "negativ").changed();
                        changed |= ui.checkbox(&mut r.bidir, "tam i zpět").changed();
                        changed |= ui.checkbox(&mut r.vertical, "svisle").changed();
                    });
                }
            }
        }
        if let Some(k) = font_change {
            if self.engine.ensure_font(&mut self.proj, &k) {
                if let ObjKind::Text(t) = &mut self.proj.objects[idx].kind {
                    t.font = k;
                }
                changed = true;
            } else {
                self.notify(format!("Písmo {k} se nepodařilo načíst."), true);
            }
        }
        ui.separator();
        self.align_buttons(ui);
        ui.horizontal(|ui| {
            if ui.button("Duplikovat").clicked() {
                self.duplicate_sel();
            }
            if ui.button("Smazat").clicked() {
                self.delete_sel();
            }
        });
        if fav_dirty {
            store::save_settings(&self.settings);
        }
        if changed {
            self.engine.update(&mut self.proj);
            self.changed();
        }
    }

    /* ---------- pravý panel: operace, stroj, statistika ---------- */

    fn ops_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Operace");
        ui.label(
            egui::RichText::new(
                "Nastavení laseru sdílené všemi objekty, které operaci používají (počet je u názvu). \
                 Operace vybraného objektu je zvýrazněná. Pálí se shora dolů.",
            )
            .weak()
            .small(),
        );
        let mut changed = false;
        let mut remove: Option<usize> = None;
        let mut swap: Option<(usize, usize)> = None;
        let counts: Vec<usize> = (0..self.proj.ops.len()).map(|i| self.proj.objects.iter().filter(|o| o.op == i).count()).collect();
        let n = self.proj.ops.len();
        let sel_ops: Vec<usize> = self.proj.objects.iter().filter(|o| self.sel.contains(&o.id)).map(|o| o.op).collect();
        for (i, op) in self.proj.ops.iter_mut().enumerate() {
            let c = Color32::from_rgb(op.color[0], op.color[1], op.color[2]);
            let active = sel_ops.contains(&i);
            let frame = egui::Frame::group(ui.style()).stroke(if active { Stroke::new(2.5, c) } else { Stroke::new(1.0, c.gamma_multiply(0.6)) });
            let frame = if active { frame.fill(c.gamma_multiply(0.12)) } else { frame };
            frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    changed |= ui.checkbox(&mut op.enabled, "").on_hover_text("pálit tuto operaci").changed();
                    let mut col = op.color;
                    if ui.color_edit_button_srgb(&mut col).changed() {
                        op.color = col;
                        changed = true;
                    }
                    changed |= ui.add(egui::TextEdit::singleline(&mut op.name).desired_width(110.0)).changed();
                    ui.label(egui::RichText::new(format!("{}×", counts[i])).weak()).on_hover_text("počet objektů");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("✕").on_hover_text("smazat operaci").clicked() {
                            remove = Some(i);
                        }
                        if i + 1 < n && ui.small_button("⏷").clicked() {
                            swap = Some((i, i + 1));
                        }
                        if i > 0 && ui.small_button("⏶").clicked() {
                            swap = Some((i - 1, i));
                        }
                    });
                });
                egui::Grid::new(("opg", i)).num_columns(4).spacing([6.0, 3.0]).show(ui, |ui| {
                    ui.label("Druh");
                    egui::ComboBox::from_id_salt(("opk", i)).selected_text(op.kind.label()).width(110.0).show_ui(ui, |ui| {
                        for k in [OpKind::Outline, OpKind::Fill, OpKind::FillOutline, OpKind::Raster] {
                            changed |= ui.selectable_value(&mut op.kind, k, k.label()).changed();
                        }
                    });
                    ui.label("Průchody");
                    changed |= ui.add(egui::DragValue::new(&mut op.passes).range(1..=50)).changed();
                    ui.end_row();
                    if matches!(op.kind, OpKind::Fill | OpKind::FillOutline) {
                        ui.label(if op.kind == OpKind::Fill { "Výkon" } else { "Výplň" }).on_hover_text("výkon a rychlost šrafování");
                        changed |= ui.add(pw(&mut op.fill_power)).changed();
                        ui.label("Rychlost");
                        changed |= ui.add(sp(&mut op.fill_speed)).changed();
                        ui.end_row();
                    }
                    if op.kind != OpKind::Fill {
                        ui.label(match op.kind {
                            OpKind::Raster => "Výkon max",
                            OpKind::FillOutline => "Obrys",
                            _ => "Výkon",
                        });
                        changed |= ui.add(pw(&mut op.power)).changed();
                        ui.label("Rychlost");
                        changed |= ui.add(sp(&mut op.speed)).changed();
                        ui.end_row();
                    }
                    if op.kind == OpKind::Raster {
                        ui.label("Výkon min");
                        changed |= ui
                            .add(egui::DragValue::new(&mut op.min_power).speed(0.2).range(0.0..=100.0).max_decimals(1).suffix(" %"))
                            .on_hover_text("výkon pro nejsvětlejší pálený tón")
                            .changed();
                        ui.end_row();
                    }
                    if matches!(op.kind, OpKind::Fill | OpKind::FillOutline) {
                        ui.label("Šrafy");
                        egui::ComboBox::from_id_salt(("hrow", i))
                            .selected_text(if op.hatch_rows { "celé řádky" } else { "nejkratší cesta" })
                            .width(110.0)
                            .show_ui(ui, |ui| {
                                changed |= ui
                                    .selectable_value(&mut op.hatch_rows, true, "celé řádky")
                                    .on_hover_text("řádek jede přes celý tvar, mezery projede s vypnutým laserem – stroj necuká")
                                    .changed();
                                changed |= ui
                                    .selectable_value(&mut op.hatch_rows, false, "nejkratší cesta")
                                    .on_hover_text("každá čárka zvlášť, nejkratší dráha – hodně otoček")
                                    .changed();
                            });
                        changed |= ui.checkbox(&mut op.hatch_auto, "směr podél delší strany").changed();
                        ui.end_row();
                        if op.hatch_rows {
                            ui.label("Nájezd");
                            changed |= ui
                                .add(egui::DragValue::new(&mut op.hatch_over).speed(0.1).range(0.0..=20.0).max_decimals(1).suffix(" mm"))
                                .on_hover_text("brzdění a otočka za okrajem tvaru – okraje se nepřepálí")
                                .changed();
                            ui.label("Spojit do");
                            changed |= ui
                                .add(egui::DragValue::new(&mut op.hatch_join).speed(0.5).range(0.0..=500.0).max_decimals(0).suffix(" mm"))
                                .on_hover_text("mezery kratší než tolik se projedou s vypnutým laserem, delší přejezdem G0")
                                .changed();
                            ui.end_row();
                        }
                        ui.label("Rozteč");
                        changed |= ui.add(egui::DragValue::new(&mut op.hatch).speed(0.005).range(0.02..=5.0).max_decimals(3).suffix(" mm")).changed();
                        ui.label("Úhel");
                        changed |= ui.add(egui::DragValue::new(&mut op.hatch_angle).speed(1.0).range(-180.0..=180.0).suffix(" °")).changed();
                        ui.end_row();
                    }
                    if op.kind == OpKind::FillOutline {
                        ui.label("Odsazení");
                        changed |= ui
                            .add(egui::DragValue::new(&mut op.inset).speed(0.01).range(0.0..=2.0).max_decimals(2).suffix(" mm"))
                            .on_hover_text("výplň kousek od obrysu, ať se okraj nepálí dvakrát")
                            .changed();
                        ui.end_row();
                    }
                });
                changed |= ui.checkbox(&mut op.air, "ofuk (M8)").changed();
            });
        }
        if let Some((a, b)) = swap {
            self.proj.ops.swap(a, b);
            for o in self.proj.objects.iter_mut() {
                if o.op == a {
                    o.op = b;
                } else if o.op == b {
                    o.op = a;
                }
            }
            changed = true;
        }
        if let Some(i) = remove {
            if counts[i] > 0 {
                self.notify("Operaci používají objekty – nejdřív jim přiřaď jinou.", true);
            } else if self.proj.ops.len() > 1 {
                self.proj.ops.remove(i);
                for o in self.proj.objects.iter_mut() {
                    if o.op > i {
                        o.op -= 1;
                    }
                }
                changed = true;
            }
        }
        ui.horizontal(|ui| {
            if ui.button("+ operace").clicked() {
                let k = self.proj.ops.len();
                self.proj.ops.push(Op { name: format!("Operace {}", k + 1), color: OP_COLORS[k % OP_COLORS.len()], ..Op::default() });
                changed = true;
            }
        });
        if changed {
            self.changed();
        }
    }

    fn machine_panel(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        egui::CollapsingHeader::new("Stroj a G-code").default_open(false).show(ui, |ui| {
            let m = &mut self.proj.machine;
            egui::Grid::new("mach").num_columns(2).spacing([6.0, 4.0]).show(ui, |ui| {
                ui.label("Řízení");
                egui::ComboBox::from_id_salt("mode")
                    .selected_text(match m.mode {
                        LaserMode::LinuxCnc => "LinuxCNC (M67/M68)",
                        LaserMode::Grbl => "GRBL $32=1",
                        LaserMode::M5 => "M3/M4…M5",
                    })
                    .show_ui(ui, |ui| {
                        changed |= ui.selectable_value(&mut m.mode, LaserMode::LinuxCnc, "LinuxCNC (M67/M68)").changed();
                        changed |= ui.selectable_value(&mut m.mode, LaserMode::Grbl, "GRBL $32=1").changed();
                        changed |= ui.selectable_value(&mut m.mode, LaserMode::M5, "M3/M4…M5").changed();
                    });
                ui.end_row();
                if m.mode == LaserMode::LinuxCnc {
                    ui.label("Analogový výstup E").on_hover_text("motion.analog-out-NN");
                    changed |= ui.add(egui::DragValue::new(&mut m.aout).range(0..=63)).changed();
                    ui.end_row();
                    ui.label("Q při 100 %");
                    changed |= ui.add(egui::DragValue::new(&mut m.q_max).speed(0.1).range(0.001..=10000.0)).changed();
                    ui.end_row();
                } else {
                    ui.label("S při 100 %");
                    changed |= ui.add(egui::DragValue::new(&mut m.s_max).speed(10.0).range(1.0..=100000.0)).changed();
                    ui.end_row();
                }
                ui.label("Přejezd");
                changed |= ui.add(egui::DragValue::new(&mut m.travel).speed(50.0).range(1.0..=100000.0).suffix(" mm/min")).changed();
                ui.end_row();
                ui.label("Pracovní plocha");
                ui.horizontal(|ui| {
                    changed |= ui.add(egui::DragValue::new(&mut m.area_w).speed(5.0).range(10.0..=5000.0)).changed();
                    ui.label("×");
                    changed |= ui.add(egui::DragValue::new(&mut m.area_h).speed(5.0).range(10.0..=5000.0).suffix(" mm")).changed();
                });
                ui.end_row();
                ui.label("Výkon rámečku");
                changed |= ui.add(egui::DragValue::new(&mut m.frame_power).speed(0.2).range(0.0..=100.0).suffix(" %")).on_hover_text("0 = laser při rámečku nesvítí").changed();
                ui.end_row();
                ui.label("Přesnost křivek");
                changed |= ui.add(egui::DragValue::new(&mut m.tol).speed(0.001).range(0.001..=0.5).max_decimals(3).suffix(" mm")).changed();
                ui.end_row();
            });
            changed |= ui.checkbox(&mut m.use_z, "Osa Z: bezpečná výška a zaostření").changed();
            if m.use_z {
                ui.horizontal(|ui| {
                    ui.label("Z bezpečná");
                    changed |= ui.add(egui::DragValue::new(&mut m.z_safe).speed(0.5)).changed();
                    ui.label("pracovní");
                    changed |= ui.add(egui::DragValue::new(&mut m.z_work).speed(0.1)).changed();
                });
            }
            changed |= ui.checkbox(&mut m.mirror_x, "Zrcadlit X (zadní strana)").changed();
            changed |= ui.checkbox(&mut m.return_home, "Na konci přejet na X0 Y0").changed();
            changed |= ui.checkbox(&mut m.optimize, "Optimalizovat pořadí drah").changed();
            ui.label("Vlastní začátek G-kódu");
            changed |= ui.add(egui::TextEdit::multiline(&mut m.header).code_editor().desired_rows(2).desired_width(f32::INFINITY)).changed();
            ui.label("Vlastní konec G-kódu");
            changed |= ui.add(egui::TextEdit::multiline(&mut m.footer).code_editor().desired_rows(2).desired_width(f32::INFINITY)).changed();
        });
        if changed {
            self.settings.machine = self.proj.machine.clone();
            self.engine.update(&mut self.proj);
            self.changed();
        }
    }

    fn stats_panel(&mut self, ui: &mut egui::Ui) {
        // odhad se přepočítá nejdřív 0,7 s po poslední změně
        let fresh = self.stats.as_ref().is_some_and(|(_, t)| t.elapsed() < Duration::from_secs(3600));
        if !fresh && self.pending_since.is_none_or(|t| t.elapsed() > Duration::from_millis(700)) {
            let (jobs, warnings) = self.engine.jobs(&self.proj);
            let s = if jobs.is_empty() {
                "Nic k pálení.".to_string()
            } else {
                let g = gcode::build(&jobs, &self.proj.machine, "");
                let b = engine::jobs_bbox(&jobs).unwrap();
                let mut s = format!(
                    "Čas ≈ {}\nPálení {:.2} m, přejezdy {:.2} m\nRozsah X {:.1} … {:.1}\n            Y {:.1} … {:.1} mm",
                    fmt_time(g.seconds),
                    g.burn / 1000.0,
                    g.travel / 1000.0,
                    b.x0,
                    b.x1,
                    b.y0,
                    b.y1
                );
                if b.x0 < -1e-6 || b.y0 < -1e-6 {
                    s.push_str("\n⚠ část práce je v záporných souřadnicích");
                }
                for w in warnings {
                    s.push_str("\n⚠ ");
                    s.push_str(&w);
                }
                s
            };
            self.stats = Some((s, Instant::now()));
        }
        if let Some((s, _)) = &self.stats {
            ui.label(egui::RichText::new(s).monospace().small());
        } else {
            ui.label(egui::RichText::new("počítám…").weak());
        }
    }

    /* ---------- plátno ---------- */

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = resp.rect;
        self.frames += 1;
        if self.fit_pending {
            self.fit(rect);
            // první snímky ještě nemají ustálené panely
            self.fit_pending = self.frames < 3;
        }
        painter.rect_filled(rect, 0.0, Color32::from_rgb(28, 30, 34));
        let ptr = resp.hover_pos();

        // zoom kolečkem kolem kurzoru
        if let Some(pp) = ptr {
            let (scroll, zoom_d) = ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
            let mut f = zoom_d as f64;
            if scroll.y != 0.0 && !ui.input(|i| i.modifiers.shift) {
                f *= (scroll.y as f64 * 0.0025).exp();
            }
            if (f - 1.0).abs() > 1e-6 {
                let before = self.to_world(rect, pp);
                self.zoom = (self.zoom * f).clamp(0.05, 500.0);
                let after = self.to_world(rect, pp);
                self.view_c[0] += before[0] - after[0];
                self.view_c[1] += before[1] - after[1];
            }
        }

        self.draw_grid(&painter, rect);
        self.draw_objects(ui.ctx(), &painter, rect);
        self.draw_selection(&painter, rect);

        // interakce
        let wpos = ptr.map(|p| self.to_world(rect, p));
        let handle = wpos.and_then(|w| self.handle_at(rect, w));
        if let Some(h) = handle {
            ui.ctx().set_cursor_icon(if h == 0 { egui::CursorIcon::ResizeNeSw } else { egui::CursorIcon::Alias });
        }
        let middle = ui.input(|i| i.pointer.middle_down());
        if resp.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin()).or(resp.interact_pointer_pos());
            let p = origin.map(|p| self.to_world(rect, p)).unwrap_or([0.0, 0.0]);
            if middle || self.space_down || ui.input(|i| i.pointer.secondary_down()) {
                self.drag = Drag::Pan;
            } else if let Some(h) = self.handle_at(rect, p) {
                let o = self.proj.objects.iter().find(|o| o.id == self.sel[0]).unwrap();
                let (w, h0) = o.size();
                let c = o.corners();
                self.drag = if h == 0 {
                    Drag::Scale { anchor: c[0], start_w: w, start_h: h0, start_sx: o.sx, start_sy: o.sy, start_x: o.x, start_y: o.y }
                } else {
                    let ctr = [o.x + w / 2.0, o.y + h0 / 2.0];
                    Drag::Rotate { center: ctr, start_angle: (p[1] - ctr[1]).atan2(p[0] - ctr[0]), start_rot: o.rot }
                };
            } else {
                let hit = self.hit(p);
                match hit {
                    Some(id) => {
                        if !self.sel.contains(&id) {
                            self.sel = vec![id];
                        }
                        self.drag = Drag::Move { start: p, last: p };
                    }
                    None => {
                        self.sel.clear();
                        self.drag = Drag::Pan;
                    }
                }
            }
        }
        if resp.dragged() {
            match self.drag {
                Drag::Pan => {
                    let d = resp.drag_delta();
                    self.view_c[0] -= d.x as f64 / self.zoom;
                    self.view_c[1] += d.y as f64 / self.zoom;
                }
                Drag::Move { start, last } => {
                    if let Some(p) = resp.interact_pointer_pos().map(|p| self.to_world(rect, p)) {
                        // přichytávání na 0,5 mm se Shift vypne
                        let snap = !ui.input(|i| i.modifiers.shift);
                        let mut tot = [p[0] - start[0], p[1] - start[1]];
                        if snap {
                            tot = [(tot[0] * 2.0).round() / 2.0, (tot[1] * 2.0).round() / 2.0];
                        }
                        let d = [tot[0] - (last[0] - start[0]), tot[1] - (last[1] - start[1])];
                        if d[0] != 0.0 || d[1] != 0.0 {
                            self.move_sel(d[0], d[1]);
                            self.drag = Drag::Move { start, last: [start[0] + tot[0], start[1] + tot[1]] };
                        }
                    }
                }
                Drag::Scale { anchor, start_w, start_h, start_sx, start_sy, start_x, start_y } => {
                    if let Some(p) = resp.interact_pointer_pos().map(|p| self.to_world(rect, p)) {
                        let id = self.sel[0];
                        let o = self.proj.objects.iter_mut().find(|o| o.id == id).unwrap();
                        // průmět do os objektu
                        let (c, s) = (o.rot.to_radians().cos(), o.rot.to_radians().sin());
                        let (dx, dy) = (p[0] - anchor[0], p[1] - anchor[1]);
                        let lx = c * dx + s * dy;
                        let ly = -s * dx + c * dy;
                        let k = ((lx / start_w).max(ly / start_h)).max(0.01);
                        o.sx = start_sx * k;
                        o.sy = start_sy * k;
                        // levý dolní roh (kotva) zůstává na místě
                        let (w, h) = o.size();
                        let (w0, h0) = (start_w, start_h);
                        let cx0 = start_x + w0 / 2.0;
                        let cy0 = start_y + h0 / 2.0;
                        let a0 = [cx0 + c * (-w0 / 2.0) - s * (-h0 / 2.0), cy0 + s * (-w0 / 2.0) + c * (-h0 / 2.0)];
                        let off = [c * (-w / 2.0) - s * (-h / 2.0), s * (-w / 2.0) + c * (-h / 2.0)];
                        o.x = a0[0] - off[0] - w / 2.0;
                        o.y = a0[1] - off[1] - h / 2.0;
                        self.changed();
                    }
                }
                Drag::Rotate { center, start_angle, start_rot } => {
                    if let Some(p) = resp.interact_pointer_pos().map(|p| self.to_world(rect, p)) {
                        let a = (p[1] - center[1]).atan2(p[0] - center[0]);
                        let mut r = start_rot + (a - start_angle).to_degrees();
                        if !ui.input(|i| i.modifiers.shift) {
                            r = (r / 5.0).round() * 5.0;
                        }
                        let id = self.sel[0];
                        let o = self.proj.objects.iter_mut().find(|o| o.id == id).unwrap();
                        o.rot = r.rem_euclid(360.0);
                        self.changed();
                    }
                }
                Drag::None => {}
            }
        }
        if resp.drag_stopped() {
            self.drag = Drag::None;
        }
        if resp.clicked() {
            if let Some(p) = wpos {
                let add = ui.input(|i| i.modifiers.shift || i.modifiers.command);
                match self.hit(p) {
                    Some(id) if add => {
                        if let Some(k) = self.sel.iter().position(|s| *s == id) {
                            self.sel.remove(k);
                        } else {
                            self.sel.push(id);
                        }
                    }
                    Some(id) => self.sel = vec![id],
                    None if !add => self.sel.clear(),
                    None => {}
                }
            }
        }
        if resp.double_clicked() {
            self.fit_pending = self.hit(wpos.unwrap_or([0.0, 0.0])).is_none();
        }

        // souřadnice kurzoru
        if let Some(w) = wpos {
            painter.text(
                rect.left_bottom() + vec2(8.0, -6.0),
                egui::Align2::LEFT_BOTTOM,
                format!("X {:.1}  Y {:.1} mm   ·   {:.0} %", w[0], w[1], self.zoom / 3.78 * 100.0),
                egui::FontId::monospace(12.0),
                Color32::from_gray(170),
            );
        }
    }

    fn hit(&self, p: P) -> Option<u64> {
        let objs = || self.proj.objects.iter().rev().filter(|o| o.visible);
        // nejdřív přesný zásah, pak s tolerancí 5 px (malé texty při oddálení)
        objs()
            .find(|o| o.contains(p))
            .or_else(|| objs().find(|o| o.contains_margin(p, 5.0 / self.zoom)))
            .map(|o| o.id)
    }

    /// 0 = zvětšovací úchyt (pravý horní roh), 1 = otáčecí úchyt
    fn handle_at(&self, rect: Rect, p: P) -> Option<u8> {
        if self.sel.len() != 1 {
            return None;
        }
        let o = self.proj.objects.iter().find(|o| o.id == self.sel[0])?;
        if o.locked {
            return None;
        }
        let r = 7.0 / self.zoom;
        let c = o.corners();
        if (p[0] - c[2][0]).hypot(p[1] - c[2][1]) < r {
            return Some(0);
        }
        let rh = self.rot_handle(o);
        if (p[0] - rh[0]).hypot(p[1] - rh[1]) < r {
            return Some(1);
        }
        let _ = rect;
        None
    }

    fn rot_handle(&self, o: &Obj) -> P {
        let c = o.corners();
        let top = [(c[2][0] + c[3][0]) / 2.0, (c[2][1] + c[3][1]) / 2.0];
        let (cs, sn) = (o.rot.to_radians().cos(), o.rot.to_radians().sin());
        let d = 22.0 / self.zoom;
        [top[0] - sn * d, top[1] + cs * d]
    }

    fn draw_grid(&self, painter: &egui::Painter, rect: Rect) {
        let m = &self.proj.machine;
        // pracovní plocha
        let a = self.to_screen(rect, [0.0, 0.0]);
        let b = self.to_screen(rect, [m.area_w, m.area_h]);
        let area = Rect::from_two_pos(a, b);
        painter.rect_filled(area, 0.0, Color32::from_rgb(214, 190, 150)); // dřevo
        // mřížka
        let step = [1.0, 5.0, 10.0, 50.0, 100.0].into_iter().find(|s| s * self.zoom >= 12.0).unwrap_or(500.0);
        let w0 = self.to_world(rect, rect.left_bottom());
        let w1 = self.to_world(rect, rect.right_top());
        let col_minor = Color32::from_rgba_unmultiplied(0, 0, 0, 22);
        let col_major = Color32::from_rgba_unmultiplied(0, 0, 0, 50);
        let mut x = (w0[0].max(0.0) / step).ceil() * step;
        while x <= w1[0].min(m.area_w) {
            let major = (x / (step * 10.0)).fract().abs() < 1e-9;
            let s = self.to_screen(rect, [x, 0.0]).x;
            painter.line_segment([pos2(s, area.top()), pos2(s, area.bottom())], Stroke::new(1.0, if major { col_major } else { col_minor }));
            x += step;
        }
        let mut y = (w0[1].max(0.0) / step).ceil() * step;
        while y <= w1[1].min(m.area_h) {
            let major = (y / (step * 10.0)).fract().abs() < 1e-9;
            let s = self.to_screen(rect, [0.0, y]).y;
            painter.line_segment([pos2(area.left(), s), pos2(area.right(), s)], Stroke::new(1.0, if major { col_major } else { col_minor }));
            y += step;
        }
        painter.rect_stroke(area, 0.0, Stroke::new(1.0, Color32::from_gray(90)), StrokeKind::Outside);
        // nula stroje
        let o = self.to_screen(rect, [0.0, 0.0]);
        let g = Color32::from_rgb(40, 200, 80);
        painter.line_segment([o + vec2(-14.0, 0.0), o + vec2(40.0, 0.0)], Stroke::new(2.0, g));
        painter.line_segment([o + vec2(0.0, 14.0), o + vec2(0.0, -40.0)], Stroke::new(2.0, g));
        painter.text(o + vec2(42.0, 0.0), egui::Align2::LEFT_CENTER, "X", egui::FontId::proportional(11.0), g);
        painter.text(o + vec2(0.0, -42.0), egui::Align2::CENTER_BOTTOM, "Y", egui::FontId::proportional(11.0), g);
        // pravítka
        let mut x = (w0[0] / (step * 2.0)).ceil() * step * 2.0;
        while x <= w1[0] {
            let s = self.to_screen(rect, [x, 0.0]).x;
            painter.text(pos2(s + 2.0, rect.top() + 2.0), egui::Align2::LEFT_TOP, format!("{x:.0}"), egui::FontId::monospace(10.0), Color32::from_gray(140));
            x += step * 2.0;
        }
        let mut y = (w0[1] / (step * 2.0)).ceil() * step * 2.0;
        while y <= w1[1] {
            let s = self.to_screen(rect, [0.0, y]).y;
            painter.text(pos2(rect.left() + 2.0, s - 1.0), egui::Align2::LEFT_BOTTOM, format!("{y:.0}"), egui::FontId::monospace(10.0), Color32::from_gray(140));
            y += step * 2.0;
        }
    }

    fn draw_objects(&mut self, ctx: &egui::Context, painter: &egui::Painter, rect: Rect) {
        let dragging = self.drag != Drag::None;
        let objs: Vec<Obj> = self.proj.objects.clone();
        for o in &objs {
            if !o.visible {
                continue;
            }
            let op = self.proj.ops.get(o.op).cloned().unwrap_or_default();
            let col = Color32::from_rgb(op.color[0], op.color[1], op.color[2]);
            let col = if op.enabled { col } else { col.gamma_multiply(0.35) };
            if o.is_image() {
                self.draw_image(ctx, painter, rect, o, &op, dragging);
                continue;
            }
            // výplň (šrafy) – náhled
            if self.show_fill && matches!(op.kind, OpKind::Fill | OpKind::FillOutline) {
                // při malém zvětšení se šrafy slijí → stačí každá n-tá
                if let Some((h, off)) = self.engine.preview_hatch(o, &op, !dragging) {
                    let px = op.hatch * self.zoom;
                    let every = if px < 1.5 { (1.5 / px).ceil() as usize } else { 1 };
                    let stroke = Stroke::new(if px < 1.5 { 1.0 } else { (px as f32 * 0.6).clamp(1.0, 3.0) }, col.gamma_multiply(0.75));
                    for s in h.iter().step_by(every) {
                        let a = [s[0][0] + off[0], s[0][1] + off[1]];
                        let b = [s[1][0] + off[0], s[1][1] + off[1]];
                        painter.line_segment([self.to_screen(rect, a), self.to_screen(rect, b)], stroke);
                    }
                }
            }
            let stroke = Stroke::new(if op.kind == OpKind::Outline || op.kind == OpKind::FillOutline { 1.5 } else { 1.0 }, col);
            for sh in self.engine.world_shapes(o) {
                for p in sh.polys {
                    let pts: Vec<Pos2> = p.pts.iter().map(|q| self.to_screen(rect, *q)).collect();
                    painter.add(egui::Shape::line(pts, stroke));
                }
            }
        }
    }

    fn draw_image(&mut self, ctx: &egui::Context, painter: &egui::Painter, rect: Rect, o: &Obj, op: &Op, dragging: bool) {
        let ObjKind::Image { raster: rc, .. } = &o.kind else { return };
        let (w, h) = o.size();
        let key = format!("{w:.3}|{h:.3}|{}|{}|{}|{}", serde_json::to_string(rc).unwrap_or_default(), op.min_power, op.power, op.kind == OpKind::Raster);
        let need = self.textures.get(&o.id).is_none_or(|(k, _)| *k != key);
        if need && (!dragging || !self.textures.contains_key(&o.id)) {
            if let Some((grid, _, _)) = self.engine.raster_grid(o) {
                let (min_p, max_p) = if op.kind == OpKind::Raster { (op.min_power, op.power) } else { (0.0, 100.0) };
                let (pw, ph, rgba) = crate::raster::preview(&grid, min_p, max_p, 2048);
                let img = egui::ColorImage::from_rgba_unmultiplied([pw, ph], &rgba);
                let tex = ctx.load_texture(format!("img{}", o.id), img, egui::TextureOptions::LINEAR);
                self.textures.insert(o.id, (key, tex));
            }
        }
        let c = o.corners();
        if let Some((_, tex)) = self.textures.get(&o.id) {
            let mut mesh = egui::Mesh::with_texture(tex.id());
            let (fx, fy) = (o.sx < 0.0, o.sy < 0.0);
            let uv = |u: f32, v: f32| pos2(if fx { 1.0 - u } else { u }, if fy { 1.0 - v } else { v });
            // rohy: levý dolní, pravý dolní, pravý horní, levý horní
            let uvs = [uv(0.0, 1.0), uv(1.0, 1.0), uv(1.0, 0.0), uv(0.0, 0.0)];
            for (p, t) in c.iter().zip(uvs) {
                mesh.vertices.push(egui::epaint::Vertex { pos: self.to_screen(rect, *p), uv: t, color: Color32::WHITE });
            }
            mesh.add_triangle(0, 1, 2);
            mesh.add_triangle(0, 2, 3);
            painter.add(egui::Shape::mesh(mesh));
        }
        let col = Color32::from_rgb(op.color[0], op.color[1], op.color[2]).gamma_multiply(0.6);
        let mut pts: Vec<Pos2> = c.iter().map(|p| self.to_screen(rect, *p)).collect();
        pts.push(pts[0]);
        painter.add(egui::Shape::dashed_line(&pts, Stroke::new(1.0, col), 4.0, 4.0));
    }

    fn draw_selection(&self, painter: &egui::Painter, rect: Rect) {
        let blue = Color32::from_rgb(60, 150, 255);
        for o in self.proj.objects.iter().filter(|o| self.sel.contains(&o.id)) {
            let c = o.corners();
            let mut pts: Vec<Pos2> = c.iter().map(|p| self.to_screen(rect, *p)).collect();
            pts.push(pts[0]);
            painter.add(egui::Shape::dashed_line(&pts, Stroke::new(1.2, blue), 5.0, 3.0));
            // levý dolní roh = poloha X/Y
            painter.circle_filled(pts[0], 3.0, blue);
            if self.sel.len() == 1 && !o.locked {
                let tr = pts[2];
                painter.rect_filled(Rect::from_center_size(tr, vec2(9.0, 9.0)), 1.0, Color32::WHITE);
                painter.rect_stroke(Rect::from_center_size(tr, vec2(9.0, 9.0)), 1.0, Stroke::new(1.5, blue), StrokeKind::Inside);
                let rh = self.to_screen(rect, self.rot_handle(o));
                let top = pos2((pts[2].x + pts[3].x) / 2.0, (pts[2].y + pts[3].y) / 2.0);
                painter.line_segment([top, rh], Stroke::new(1.0, blue));
                painter.circle_filled(rh, 5.0, Color32::WHITE);
                painter.circle_stroke(rh, 5.0, Stroke::new(1.5, blue));
            }
        }
    }

    fn handle_drops(&mut self, ctx: &egui::Context) {
        let files: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        for f in files {
            self.open_path(&f);
        }
    }

    fn housekeeping(&mut self, ctx: &egui::Context) {
        // zpět: uložit stav po dokončení úpravy (puštěné tlačítko myši, chvíle klidu)
        if let Some(t) = self.pending_since {
            let busy = ctx.input(|i| i.pointer.any_down());
            if !busy && t.elapsed() > Duration::from_millis(600) {
                self.commit_now();
            } else {
                ctx.request_repaint_after(Duration::from_millis(300));
            }
        }
        if let Some(due) = self.autosave_due {
            if Instant::now() >= due {
                store::save_autosave(&self.proj, self.path.as_deref());
                store::save_settings(&self.settings);
                self.autosave_due = None;
            } else {
                ctx.request_repaint_after(due - Instant::now());
            }
        }
        if self.stats.is_none() {
            ctx.request_repaint_after(Duration::from_millis(800));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.title()));
    }

    fn toast_ui(&mut self, ctx: &egui::Context) {
        let Some((msg, t, err)) = self.toast.clone() else { return };
        let life = if err { 8.0 } else { 5.0 + msg.lines().count() as f32 };
        if t.elapsed().as_secs_f32() > life {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        egui::Area::new(egui::Id::unique("toast")).anchor(egui::Align2::CENTER_TOP, vec2(0.0, 40.0)).show(ctx, |ui| {
            egui::Frame::popup(ui.style())
                .fill(if err { Color32::from_rgb(90, 30, 30) } else { Color32::from_rgb(30, 60, 45) })
                .show(ui, |ui| {
                    ui.label(egui::RichText::new(&msg).color(Color32::WHITE));
                    if ui.small_button("zavřít").clicked() {
                        self.toast = None;
                    }
                });
        });
    }
}

/// Doplní systémové písmo DejaVu Sans jako záložní (šipky a symboly, které vestavěné písmo nemá).
fn install_fonts(ctx: &egui::Context, engine: &Engine) {
    let mut defs = egui::FontDefinitions::default();
    let mut added = false;
    for (fam, name) in [("DejaVu Sans", "dejavu"), ("Noto Sans Symbols2", "symbols2")] {
        if let Some(fd) = engine.fonts.load(fam, "Regular") {
            let mut f = egui::FontData::from_owned(fd.data.to_vec());
            f.index = fd.index;
            defs.font_data.insert(name.into(), Arc::new(f));
            for fam in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                defs.families.entry(fam).or_default().push(name.into());
            }
            added = true;
        }
    }
    if added {
        ctx.set_fonts(defs);
    }
}

fn pw(v: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(v).speed(0.2).range(0.0..=100.0).max_decimals(1).suffix(" %")
}

fn sp(v: &mut f64) -> egui::DragValue<'_> {
    egui::DragValue::new(v).speed(10.0).range(1.0..=100000.0).max_decimals(0).suffix(" mm/min")
}

fn fmt_time(s: f64) -> String {
    let s = s.round() as u64;
    if s >= 3600 {
        format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
    } else {
        format!("{} min {:02} s", s / 60, s % 60)
    }
}

impl eframe::App for LaserApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_drops(&ctx);
        self.shortcuts(&ctx);
        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::Panel::left("left").resizable(true).default_size(300.0).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("leftscroll").show(ui, |ui| self.objects_panel(ui));
        });
        egui::Panel::right("right").resizable(true).default_size(330.0).show(ui, |ui| {
            egui::Panel::bottom("stats").show(ui, |ui| {
                ui.add_space(4.0);
                self.stats_panel(ui);
                ui.add_space(4.0);
            });
            egui::ScrollArea::vertical().id_salt("rightscroll").show(ui, |ui| {
                self.ops_panel(ui);
                ui.add_space(8.0);
                self.machine_panel(ui);
            });
        });
        egui::CentralPanel::no_frame().show(ui, |ui| self.canvas(ui));
        self.fonts_window(&ctx);
        self.confirm_delete_ui(&ctx);
        self.toast_ui(&ctx);
        self.housekeeping(&ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.commit_now();
        store::save_autosave(&self.proj, self.path.as_deref());
        store::save_settings(&self.settings);
    }
}
