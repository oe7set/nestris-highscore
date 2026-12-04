#!/bin/sh
# Set up a Linux Mint / Debian touch PC as a highscore station kiosk.
# Run as root from this directory, with the nestris-hs binary next to it:
#   sudo sh setup-station.sh [--state-dir DIR] [--fps 50]
# Safe to run again (every step overwrites its own files only).
# Needs nestris-station and mosquitto installed (see docs/INSTALL).
set -eu
cd "$(dirname "$0")"
STATE_DIR=/var/lib/nestris-hs
FPS=""
KIOSK_USER=tetris
while [ $# -gt 0 ]; do
    case "$1" in
        --state-dir) STATE_DIR="$2"; shift 2 ;;
        --fps) FPS="$2"; shift 2 ;;
        --user) KIOSK_USER="$2"; shift 2 ;;
        *) echo "unknown option $1" >&2; exit 2 ;;
    esac
done
[ "$(id -u)" = 0 ] || { echo "run as root (sudo)" >&2; exit 1; }
step() { echo "==> $*"; }

step "packages (feh for the logo, plymouth script themes)"
DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends feh plymouth-themes >/dev/null

step "nestris-hs to /opt/nestris-hs, config /etc/nestris-hs/config.toml"
install -d /opt/nestris-hs /etc/nestris-hs /usr/share/nestris-hs
install -m 755 nestris-hs /opt/nestris-hs/nestris-hs
install -m 644 plymouth-retroverse/logo.png /usr/share/nestris-hs/logo.png
install -d -o "$KIOSK_USER" -g "$KIOSK_USER" "$STATE_DIR"
if [ ! -f /etc/nestris-hs/config.toml ]; then
    sed "s#^state_dir = .*#state_dir = \"$STATE_DIR\"#" config.example.toml > /etc/nestris-hs/config.toml
fi
# The kiosk user reads the config and owns the state.
chgrp "$KIOSK_USER" /etc/nestris-hs/config.toml
chmod 640 /etc/nestris-hs/config.toml

step "kiosk session (autologin, no desktop, no pointer, no blanking)"
install -m 755 nestris-hs-session /usr/local/bin/nestris-hs-session
install -m 644 nestris-hs-kiosk.desktop /usr/share/xsessions/nestris-hs-kiosk.desktop
sed "s/^autologin-user=.*/autologin-user=$KIOSK_USER/" 90-nestris-hs.conf \
    > /etc/lightdm/lightdm.conf.d/90-nestris-hs.conf

step "boot: GRUB (reboot=pci, hidden, no recordfail menu) and Retroverse splash"
install -m 644 99-retroverse.cfg /etc/default/grub.d/99-retroverse.cfg
update-grub 2>/dev/null
install -d /usr/share/plymouth/themes/retroverse
install -m 644 plymouth-retroverse/* /usr/share/plymouth/themes/retroverse/
update-alternatives --install /usr/share/plymouth/themes/default.plymouth default.plymouth \
    /usr/share/plymouth/themes/retroverse/retroverse.plymouth 200 >/dev/null
update-alternatives --set default.plymouth /usr/share/plymouth/themes/retroverse/retroverse.plymouth
update-initramfs -u >/dev/null 2>&1

step "slim down: services a kiosk does not need"
for s in cups cups-browsed bluetooth blueman-mechanism ModemManager kerneloops \
         openvpn casper-md5check switcheroo-control avahi-daemon \
         NetworkManager-wait-online; do
    systemctl disable --now "$s.service" >/dev/null 2>&1 || true
done
systemctl disable --now avahi-daemon.socket cups.socket cups.path >/dev/null 2>&1 || true
# No background updates eating CPU during an event (update by hand).
systemctl disable --now apt-daily.timer apt-daily-upgrade.timer >/dev/null 2>&1 || true

if [ -n "$FPS" ] && [ -f /etc/nestris-station/station.toml ]; then
    step "nestris-station capture rate $FPS fps"
    python3 - "$FPS" <<'PY'
import re, sys
p = "/etc/nestris-station/station.toml"
s = open(p).read()
fps = float(sys.argv[1])
head, sep, rest = s.partition("[capture]")
if not sep:
    sys.exit("no [capture] section")
body, nxt, tail = rest.partition("\n[")
if re.search(r"^fps\s*=", body, re.M):
    body = re.sub(r"^fps\s*=.*$", f"fps = {fps}", body, flags=re.M)
else:
    body = body.rstrip("\n") + f"\nfps = {fps}\n"
open(p, "w").write(head + sep + body + nxt + tail)
PY
fi

step "done: reboot to start the kiosk (sudo reboot)"
