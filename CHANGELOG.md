# Změny

Číslování: **0.X.0** = nové funkce, **0.X.Y** = opravy chyb.
Spuštěnou verzi ukáže titulek okna, menu Nápověda nebo `laseredit --version`
(za číslem je datum sestavení a commit).

## 0.3.0 – 2. 12. 2026

- Ikona aplikace (okno, panel úloh, menu aplikací).

## 0.2.1 – 2. 12. 2026

- Oprava: v textových polích nefungovala schránka (Ctrl+V / Ctrl+C / Ctrl+X).

## 0.2.0 – 27. 11. 2026

- Potvrzení před smazáním objektu (Enter = smazat, Esc = zrušit).
- Oblíbená písma: okno s náhledem všech písem (Úpravy → Oblíbená písma…),
  ve výběru písma jsou oblíbená nahoře, volitelně jen ona; ☆ vedle výběru písma přidá aktuální.
- Verze s datem sestavení v titulku, Nápovědě a `laseredit --version`.
- `./install.sh all` nainstaluje na tento počítač i na stroj najednou.

## 0.1.0 – 27. 11. 2026

První nativní verze (náhrada webové verze):

- Text z písem TTF/OTF (kerning), SVG z Inkscapu, bitmapy; více objektů na ploše,
  přesun, změna velikosti a otáčení myší, zarovnání k nule stroje.
- Operace sdílené objekty: obrys, výplň (šrafy), výplň + obrys s vlastním výkonem
  a rychlostí pro výplň, rastr (rozptyly, gama, jas, kontrast).
- Šrafování celými řádky (méně cukání stroje), směr podél delší strany.
- G-code pro LinuxCNC (M67/M68), GRBL; rámeček kolem práce.
- Projekt `.lep` obsahuje písma i obrázky; automatické ukládání, zpět/znovu.
