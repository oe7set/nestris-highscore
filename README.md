# NESTris Highscore-Station (`nestris-hs`)

Eigenständige Highscore-Station für Classic NES Tetris (Retroverse, Wattens).
Ein Debian-All-in-One-Touch-PC zeichnet die Spiele auf und zeigt:

- **Bestenlisten:** All-Time, Heute/Event, persönliche Bestleistungen, letzte Spiele
- **Check-in/Check-out** ohne RFID (Namen wählen oder neuen Spielertag anlegen), RFID optional
- **„WER HAT GESPIELT?“:** Spiele ohne eingecheckten Spieler können nachträglich zugeordnet werden
- **Replays:** Board-Replay aus der NGF-Aufnahme
- **Verstecktes Einstellungsmenü** mit PIN (5× aufs Logo tippen)
- **Sync mit nestris-ltm:** Spiele, Spieler und Aufnahmen gehen an den Host, sobald einer konfiguriert ist, auch nachträglich

Die GUI ist nativ (Rust + [Slint](https://slint.dev), ohne Browser und ohne Desktop) und im Stil von NES Tetris gehalten. So bleibt genug CPU für die Capture.

```
NES ─► Capture-Karte ─► nestris-station ──MQTT──► mosquitto ──► nestris-hs ──HTTP──► nestris-ltm (optional)
                         (nestris-core)  ──NGF-PUT──────────────►  SQLite · Touch-UI
```

## Dokumentation

| Dokument | Inhalt |
|---|---|
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Aufbau, Entscheidungen, Datenmodell, Ressourcen-Budget (EN) |
| [docs/UI.md](docs/UI.md) | Screens, Abläufe, NES-Stilregeln (EN) |
| [docs/SYNC.md](docs/SYNC.md) | Sync-Protokoll Station ⇄ nestris-ltm (EN) |
| [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) | Tests, Simulator, End-to-End mit echter Station (EN) |
| [docs/HARDWARETEST.de.md](docs/HARDWARETEST.de.md) | Phase 0: Ziel-PC prüfen und messen (DE) |
| `docs/INSTALL_ANLEITUNG.de.md` | Installation auf Debian (DE, kommt mit Phase 9) |
| `docs/BEDIENUNG.de.md` | Bedienung für Spieler und Crew (DE, kommt mit Phase 10) |

## Entwicklung

```powershell
cargo test --workspace
cargo run -p nestris-hs -- config        # effektive Konfiguration
cargo run -p nestris-hs -- --windowed    # App im Fenster (braucht lokalen Mosquitto)
cargo run -p nestris-hs -- sim --games 2 # simuliert nestris-station
cargo run -p nestris-hs -- --headless    # ohne Oberfläche
```

Konfiguration: [packaging/config.example.toml](packaging/config.example.toml).

## Roadmap

| # | Inhalt | Stand |
|---|---|---|
| 0 | Hardware-Test auf dem Ziel-PC (CPU/RAM, Slint auf KMS + Touch) | ✅ (Messung mit laufendem Spiel offen) |
| 1 | Repo-Gerüst, Konfiguration, `hs-core` (Check-in-Automat, Claim, Ranglisten, PIN, Sync-Regeln) | ✅ |
| 2 | SQLite-Store, Ingest (MQTT, NGF-Upload-Endpoint), Simulator | ✅ |
| 3 | Slint-Grundgerüst: NES-Theme, Komponenten, Home mit Listen, Live-Ansicht | ✅ |
| 4 | Check-in/out, neuer Spieler, Live-Screen, Game Over, „Wer hat gespielt?“ | ✅ |
| 5 | Replay + Spielerseite | ✅ |
| 6 | PIN-Menü (Spiele/Spieler bearbeiten und löschen, Highscore-Reset, Events) | ✅ |
| 7 | nestris-ltm 0.8.0: Sync-Endpoints | |
| 8 | Sync-Worker | |
| 9 | Debian-Paket, systemd, mosquitto, Updates | Kiosk-Einrichtung ✅ (`docs/KIOSK.de.md`), .deb und Updates offen |
| 10 | Anleitungen Installation und Bedienung | |

## Lizenz

GPL-3.0-or-later, siehe [LICENSE](LICENSE) und [NOTICE](NOTICE).
