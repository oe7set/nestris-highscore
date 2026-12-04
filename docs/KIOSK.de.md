# Highscore-Station als Kiosk einrichten

Der Touch-PC startet ohne Desktop direkt in die Highscore-Anzeige:

1. Beim Einschalten erscheint kein GRUB-Menü, auch nicht nach einem Stromausfall.
2. Während des Hochfahrens ist das Retroverse-Logo zu sehen (Plymouth-Theme `retroverse`).
3. LightDM meldet den Benutzer `tetris` automatisch an, in die Sitzung „NESTris Highscore (Kiosk)“.
4. Bis das Programm steht, bleibt das Logo sichtbar. Dann startet nestris-hs im Vollbild.

Zur Sitzung gehören außerdem:

- Es gibt keinen Mauszeiger; der Bildschirm schaltet sich nie ab.
- Beendet sich nestris-hs, startet es nach 2 Sekunden neu.

## Einrichten

Voraussetzung: nestris-station und mosquitto sind installiert und laufen.
Vom Entwicklungs-PC aus:

```powershell
tools\build-linux.ps1 -Package nestris-hs
```

Danach diese Dateien in einen Ordner auf dem Station-PC kopieren:

- den Inhalt von `packaging/station/`
- `packaging/config.example.toml`
- `dist/linux/nestris-hs`

Auf dem Station-PC:

```sh
sudo sh setup-station.sh --fps 50          # neue Station: Daten in /var/lib/nestris-hs
sudo sh setup-station.sh --state-dir /home/tetris/hs/state --fps 50   # bestehende Daten weiterverwenden
sudo reboot
```

Das Skript kann man jederzeit wieder ausführen, z. B. für eine neue
nestris-hs-Version. Die Konfiguration `/etc/nestris-hs/config.toml` wird nur
beim ersten Mal angelegt.

Das Skript erledigt:

| Was | Wo |
|---|---|
| Programm | `/opt/nestris-hs/nestris-hs` |
| Konfiguration | `/etc/nestris-hs/config.toml` |
| Kiosk-Sitzung | `/usr/local/bin/nestris-hs-session`, `/usr/share/xsessions/nestris-hs-kiosk.desktop` |
| Autologin, kein Mauszeiger | `/etc/lightdm/lightdm.conf.d/90-nestris-hs.conf` |
| GRUB: versteckt, `reboot=pci` (sonst hängt das Kabini-Board beim Neustart), `consoleblank=0`, kein 30-s-Menü nach Stromausfall | `/etc/default/grub.d/99-retroverse.cfg` |
| Startlogo | `/usr/share/plymouth/themes/retroverse/` |
| Entschlacken: Drucker, Bluetooth, Modem, Avahi, OpenVPN, Kerneloops, automatische apt-Updates aus | systemd |
| Capture-Rate (`--fps`) | `/etc/nestris-station/station.toml`, `[capture] fps` |

**PAL oder NTSC:** Ein PAL-NES läuft mit 50 Hz, also `--fps 50`. Mit 60 fps
schafft der schwache PC die Auswertung nicht mehr. Dann gehen Frames
verloren, und die Anzeige hinkt dem Spiel hinterher. Mit 50 fps gemessen
(Dezember 2026): keine verworfenen Frames, Frame-Alter p95 ~20 ms statt
~114 ms, CPU ~75 % statt ~95 %. Prüfen lässt sich das im versteckten Menü
unter DIAGNOSE.

## Wartung

- Log: `journalctl -t nestris-hs -f`
- nestris-hs neu starten: `pkill -x nestris-hs` (die Sitzung startet es neu)
- Ganze Sitzung neu: `sudo systemctl restart lightdm`
- Desktop statt Kiosk: `sudo rm /etc/lightdm/lightdm.conf.d/90-nestris-hs.conf && sudo systemctl restart lightdm`.
  Zurück zum Kiosk: das Setup-Skript erneut ausführen.
- Fernwartung: SSH und RustDesk bleiben aktiv.
- Updates des Systems laufen nicht mehr automatisch. Bei Bedarf von Hand
  einspielen: `sudo apt update && sudo apt upgrade`, aber nicht während einer
  Veranstaltung.

Noch offen (Phase 9): .deb-Paket, Updates über das Menü, Rechte für `sudo` einschränken.
