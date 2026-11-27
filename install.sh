#!/bin/sh
# Instalace Laser Edit do ~/.local (bez roota).
#   ./install.sh            – přeloží a nainstaluje na tomto počítači
#   ./install.sh drevo      – přeloží a nainstaluje přes ssh na počítač „drevo“ (u stroje)
#   ./install.sh all        – obojí (tento počítač + $LASEREDIT_HOST, výchozí „drevo“)
set -e
REMOTE="${LASEREDIT_HOST:-drevo}"
cd "$(dirname "$0")"
cargo build --release
BIN=target/release/laseredit
echo "Sestaveno: $("$BIN" --version)"

# v zástupci plná cesta – ~/.local/bin nemusí být v PATH grafického sezení
FIX_DESKTOP='sed -i "s|^Exec=laseredit |Exec=$HOME/.local/bin/laseredit |" ~/.local/share/applications/laseredit.desktop'

install_local() {
    mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/mime/packages
    # přes dočasný soubor a přejmenování – projde i když aplikace právě běží
    install -m 755 "$BIN" ~/.local/bin/laseredit.new
    mv ~/.local/bin/laseredit.new ~/.local/bin/laseredit
    install -m 644 laseredit.desktop ~/.local/share/applications/laseredit.desktop
    install -m 644 laseredit-mime.xml ~/.local/share/mime/packages/laseredit.xml
    eval "$FIX_DESKTOP"
    update-mime-database ~/.local/share/mime 2>/dev/null || true
    update-desktop-database ~/.local/share/applications 2>/dev/null || true
    xdg-mime default laseredit.desktop application/x-laseredit 2>/dev/null || true
    echo "Nainstalováno sem: $(~/.local/bin/laseredit --version)"
}

install_remote() {
    HOST="$1"
    ssh "$HOST" 'mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/mime/packages'
    scp -q "$BIN" "$HOST":.local/bin/laseredit.new
    scp -q laseredit.desktop "$HOST":.local/share/applications/laseredit.desktop
    scp -q laseredit-mime.xml "$HOST":.local/share/mime/packages/laseredit.xml
    ssh "$HOST" "chmod 755 ~/.local/bin/laseredit.new && mv ~/.local/bin/laseredit.new ~/.local/bin/laseredit; $FIX_DESKTOP;"'
        update-mime-database ~/.local/share/mime 2>/dev/null; update-desktop-database ~/.local/share/applications 2>/dev/null;
        xdg-mime default laseredit.desktop application/x-laseredit 2>/dev/null;
        echo "Nainstalováno na $(hostname): $(~/.local/bin/laseredit --version)"'
}

case "$1" in
    "") install_local ;;
    all) install_local; install_remote "$REMOTE" ;;
    *) install_remote "$1" ;;
esac
