//! Laser Edit – příprava G-kódu pro laser (LinuxCNC): text, SVG a bitmapy na jedné ploše.

mod app;
mod engine;
mod gcode;
mod geom;
mod model;
mod raster;
mod store;
mod svgimp;
mod text;

/// verze a datum sestavení, např. „0.1.0 (27.11.2026 14:30)“
pub const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), " (", env!("LE_BUILD"), ")");

/// `laseredit --export projekt.lep` – vytvoří projekt.ngc bez otevření okna.
fn export_cli(path: &std::path::Path) -> Result<String, String> {
    let s = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut proj = model::Project::from_json(&s)?;
    let mut eng = engine::Engine::new();
    eng.update(&mut proj);
    for o in &proj.objects {
        if let Some(e) = eng.geo.get(&o.id).and_then(|g| g.error.as_ref()) {
            eprintln!("⚠ {}: {e}", o.name);
        }
    }
    let (jobs, warnings) = eng.jobs(&proj);
    for w in warnings {
        eprintln!("⚠ {w}");
    }
    if jobs.is_empty() {
        return Err("žádná dráha k pálení".into());
    }
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let g = gcode::build(&jobs, &proj.machine, &name);
    let out = path.with_extension("ngc");
    store::write_atomic(&out, g.text.as_bytes()).map_err(|e| e.to_string())?;
    let b = engine::jobs_bbox(&jobs).unwrap();
    Ok(format!(
        "{}: {} řádků, pálení {:.2} m, čas ≈ {:.0} min, X {:.1}…{:.1} Y {:.1}…{:.1} mm",
        out.display(),
        g.text.lines().count(),
        g.burn / 1000.0,
        g.seconds / 60.0,
        b.x0,
        b.x1,
        b.y0,
        b.y1
    ))
}

/// Ikona okna (panel úloh, Alt+Tab) – vložená do programu.
fn icon() -> Option<egui::IconData> {
    let img = image::load_from_memory(include_bytes!("../assets/laseredit.png")).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(egui::IconData { rgba: img.into_raw(), width, height })
}

fn main() -> eframe::Result<()> {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "--version" || a == "-V") {
        println!("Laser Edit {VERSION}");
        return Ok(());
    }
    if args.first().is_some_and(|a| a == "--export") {
        let mut ok = true;
        for p in &args[1..] {
            match export_cli(std::path::Path::new(p)) {
                Ok(m) => println!("{m}"),
                Err(e) => {
                    eprintln!("chyba: {e}");
                    ok = false;
                }
            }
        }
        std::process::exit(if ok { 0 } else { 1 });
    }
    let open = args.first().map(std::path::PathBuf::from);
    let mut viewport = egui::ViewportBuilder::default();
    if let Some(i) = icon() {
        viewport = viewport.with_icon(i);
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_title("Laser Edit")
            .with_app_id("laseredit")
            .with_inner_size([1400.0, 900.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("Laser Edit", options, Box::new(move |cc| Ok(Box::new(app::LaserApp::new(cc, open)))))
}
