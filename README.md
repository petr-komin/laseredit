# Laser Edit (Rust)

Příprava G-kódu pro laser řízený LinuxCNC: na jednu plochu se rozmístí **text** (písma TTF/OTF
ze systému), **SVG** (z Inkscapu, text v SVG nemusí být převedený na křivky) a **bitmapy**
(rastrové gravírování). Každý objekt má operaci (výkon, rychlost, obrys / šrafovaná výplň / rastr).
Souřadnice jsou strojové: zelený kříž = X0 Y0.

Nativní aplikace pro Linux (Rust, egui). Vznikla jako náhrada vlastní webové verze –
odpadá ztráta práce po obnovení stránky a stahování přes prohlížeč.

Typické použití: text + obrázek (bitmapa nebo SVG) → nastavit výkon a rychlost → G-code.
Kreslení čar a tvarů jako v Inkscapu není cílem.

Změny mezi verzemi: [CHANGELOG.md](CHANGELOG.md).

## Soubory

- `nazev.lep` – projekt (JSON, uvnitř i použitá písma a obrázky → přenáší se jeden soubor)
- `nazev.ngc` – G-code, vznikne vedle projektu při exportu (Ctrl+G)
- `nazev_ramecek.ngc` – objetí rámečku kolem práce (Soubor → Exportovat rámeček)
- automatické ukládání: `~/.local/share/laseredit/autosave.lep` (po pádu/zavření se obnoví)
- nastavení: `~/.config/laseredit/settings.json`

## Postup

1. Na počítači pro přípravu: text / SVG / obrázek, rozmístit, nastavit operace, Ctrl+G.
2. `.lep` a `.ngc` přenést na stroj (sftp).
3. Na stroji případně otevřít `.lep`, upravit výkon/rychlost operace, Ctrl+G → v AXIS Reload.

Bez okna: `laseredit --export projekt.lep` vytvoří `projekt.ngc`.

## Překlad a instalace

    ./install.sh          # sem, do ~/.local/bin (bez roota)
    ./install.sh HOST     # přes ssh/scp na počítač u stroje (stejná distribuce, překládá se jen tady)
    ./install.sh all      # obojí najednou; vzdálený počítač je $LASEREDIT_HOST (výchozí „drevo“)

Verzi ukáže titulek okna, Nápověda i `laseredit --version`.
Potřebuje Rust (cargo, edice 2024). Za běhu GTK3 (dialogy) a OpenGL (Mesa, stačí i softwarové).
Vyvíjeno a používáno na Debianu 13.

## Struktura

| soubor | co dělá |
|---|---|
| `model.rs` | projekt, objekty, operace, nastavení stroje (serde) |
| `geom.rs` | zploštění křivek, šrafování (sjednocení překryvů, odsazení), pořadí drah |
| `svgimp.rs` | import SVG přes usvg (mm, osa Y nahoru) |
| `text.rs` | sazba textu (rustybuzz – kerning), obrysy znaků |
| `raster.rs` | bitmapa → šedá → mřížka → řádky s výkonem (rozptyly, gama, jas, kontrast) |
| `gcode.rs` | G-code LinuxCNC (M67/M68 E… Q…), GRBL |
| `engine.rs` | mezipaměť geometrie, sestavení drah pro export |
| `app.rs` | okno (egui): plátno, panely, zpět/znovu, ukládání |

## Licence

GNU GPL verze 3 nebo novější ([LICENSE](LICENSE)). Program můžeš volně používat, upravovat
a šířit; upravené verze, které šíříš dál, musí zůstat pod stejnou licencí i se zdrojovým kódem.
