// Datum sestavení a commit do verze (LE_BUILD), aby šlo poznat, která verze běží.
use std::process::Command;

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd).args(args).output().ok()?;
    if !o.status.success() {
        return None;
    }
    let s = String::from_utf8(o.stdout).ok()?.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn main() {
    let mut b = run("date", &["+%d.%m.%Y %H:%M"]).unwrap_or_default();
    if let Some(h) = run("git", &["rev-parse", "--short", "HEAD"]) {
        // „+“ = sestaveno z neuložených (necommitnutých) změn
        let dirty = run("git", &["status", "--porcelain", "--untracked-files=no"]).is_some();
        b = format!("{b}, {h}{}", if dirty { "+" } else { "" });
    }
    println!("cargo:rustc-env=LE_BUILD={b}");
    // přegenerovat při změně zdrojáků nebo po commitu
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/index");
}
