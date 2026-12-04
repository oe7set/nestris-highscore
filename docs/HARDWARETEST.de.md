# Phase 0: Ziel-PC prüfen und messen

Bevor die eigentliche App gebaut wird, prüfen wir auf dem All-in-One-Touch-PC drei Dinge:

1. Schafft die CPU die Capture (nestris-station) und lässt noch Luft für die GUI?
2. Wie viel RAM bleibt übrig?
3. Läuft Slint direkt auf dem Bildschirm (ohne Desktop), und funktioniert Touch?

Die Ergebnisse trägst du am Ende in die Tabelle unten ein. Danach entscheiden wir den Renderer (`femtovg` oder `software`).

Dauer: ca. 1 Stunde.

## 1. Debian installieren

- Debian 12 (bookworm) oder 13 (trixie), amd64, Netinstall.
- In der Softwareauswahl (tasksel) **nur** „SSH-Server“ und „Standard-Systemwerkzeuge“ wählen, **keine** Desktop-Umgebung. Die Station braucht keinen Desktop.
- Benutzer z. B. `retro` anlegen. Danach per SSH vom Windows-PC aus weiterarbeiten.

## 2. System-Infos sammeln

Kopiere die Ausgabe der folgenden Befehle in eine Textdatei (`hwinfo.txt`):

```sh
lscpu | head -20                       # CPU-Modell, Kerne, Takt
free -m                                # RAM
lspci -k | grep -A3 -Ei 'vga|display'  # Grafikchip und Treiber
ls -l /dev/dri/                        # muss card0 (bzw. card1) und renderD128 zeigen
cat /sys/class/drm/card*-*/modes | sort -u   # Auflösungen des Panels (1366x768 erwartet)
sudo apt install -y libinput-tools v4l-utils mosquitto mosquitto-clients
sudo libinput list-devices | grep -A2 -i touch   # Touchscreen erkannt?
v4l2-ctl --list-devices                # Capture-Karte
ls -l /dev/v4l/by-id/
```

## 3. Capture messen (nestris-station)

Das Paket bauen, am Windows-PC in `nestris-core` (siehe `nestris-core/docs/STATION_ANLEITUNG.de.md`, Abschnitt 1):

```powershell
./tools/build-station-deb.ps1     # → dist\nestris-station_*.deb
```

Dann auf die Station kopieren und installieren:

```sh
sudo apt install ./nestris-station_*.deb
```

In `/etc/nestris-station/station.toml` setzen:
- `[station] id = "hs-1"`,
- `[mqtt] host = "127.0.0.1"`,
- `capture.device` auf den Pfad aus `/dev/v4l/by-id/`,
- `[rfid] enabled = false`, falls kein Leser angeschlossen ist.

Messen, während auf der NES **ein echtes Spiel läuft** (mindestens 60 s im Spiel):

```sh
sudo systemctl stop nestris-station
sudo -u nestris nestris-station bench -c /etc/nestris-station/station.toml --seconds 60
```

Notieren:
- verarbeitete und gelieferte fps,
- Drop-Rate,
- Engine-ms p50/p95,
- CPU-Last.

Dann im Normalbetrieb laufen lassen:

```sh
sudo systemctl start nestris-station
mosquitto_sub -h 127.0.0.1 -v -t 'retroverse/nestris/#' | grep -v /live   # status, events
ps -o rss=,cmd= -C nestris-station,ffmpeg   # RAM in KB pro Prozess
free -m                                     # Gesamt-RAM im Betrieb
top -d 2                                    # CPU-Verteilung, mit "1" pro Kern
```

## 4. Slint-Test (`hs-probe`)

Am Windows-PC in `nestris-highscore` bauen. Dafür muss Docker Desktop laufen:

```powershell
./tools/build-linux.ps1           # → dist\linux\hs-probe
```

Auf die Station kopieren:

```sh
scp dist/linux/hs-probe retro@<ip>:~
```

Auf der Station die Laufzeit-Bibliotheken installieren und den Benutzer für Grafik und Touch berechtigen:

```sh
sudo apt install -y libinput10 libudev1 libxkbcommon0 libgbm1 libdrm2 libegl1 libgles2 fontconfig
sudo usermod -aG video,input retro      # danach neu anmelden
```

Am **Konsolen-Login direkt am Gerät** (tty1, nicht per SSH) starten:

```sh
SLINT_BACKEND=linuxkms-femtovg ./hs-probe      # mit OpenGL ES
SLINT_BACKEND=linuxkms-software ./hs-probe     # Fallback ohne GPU
```

Testen:
- Erscheint das Bild in voller Größe (1366×768)?
- Antippen: Sitzt der rote Kreis dort, wo der Finger war? Ist das in allen vier Ecken so? Leuchten die Felder 1–18 beim Drücken?
- Die oben angezeigte CPU- und RAM-Zeile mit laufender Board-Animation (10 Hz) und ohne ablesen.
- **Gleichzeitig** muss die Capture laufen: `nestris-station` als Dienst gestartet, NES im Spiel. In einer SSH-Sitzung `top` beobachten und prüfen, ob die Station Bilder verwirft (Drop-Rate im `status`-Topic: `dropped_frames`).
- Beenden mit dem Knopf „BEENDEN“ oder Strg+C per Tastatur.

Wenn das Bild gedreht ist oder Touch nicht passt, notiere es. Der Touchscreen braucht dann eine Kalibrier-Matrix (libinput `LIBINPUT_CALIBRATION_MATRIX` per udev), und die bauen wir in Phase 9 ins Paket ein.

## 5. Ergebnisse

| Messung | Wert |
|---|---|
| CPU-Modell / Kerne / Takt | |
| RAM gesamt / frei mit laufender Station | |
| Grafikchip / Treiber | |
| Panel-Auflösung | |
| Touch erkannt (Name aus libinput) / Treffer genau? | |
| Capture-Karte (`/dev/v4l/by-id/…`) | |
| bench: fps verarbeitet / geliefert / Drops | |
| bench: Engine ms p50 / p95, CPU % | |
| RSS nestris-station + ffmpeg | |
| hs-probe femtovg: läuft? CPU % mit/ohne Animation, RAM | |
| hs-probe software: läuft? CPU % mit/ohne Animation, RAM | |
| Drops der Station, während hs-probe animiert | |

Schick mir die Tabelle und `hwinfo.txt`. Damit legen wir den Renderer fest und tragen das Budget in `docs/ARCHITECTURE.md` ein.
