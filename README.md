# TakeDeck

Eigener Live-Bildmischer für Windows, geschrieben in Rust mit egui.

![TakeDeck](docs/screenshot.png)

- Vorschau und Sendung, Übergänge (Schnitt, Blende, Zoom, Wischen, Schieben), Schwarzblende
- Quellen: Kameras, Mikrofone, Video- und Musikdateien, Bildschirm, Bilder, Diashow, Titel, Laufschrift, Uhr, Testbild
- Netzwerk-Video: SRT, OMT (eingebaut), NDI® (mit der kostenlosen NDI-Laufzeit)
- Aufnahme, Mehrfachaufnahme, Livestream (RTMP/SRT), Zweitausgabe, Ablaufliste
- Tonmischer mit Bussen, Gäste per Browser-Videoanruf, Fernsteuerung im Browser, MIDI-Pulte

Das Programm ist eine eigenständige Neuentwicklung. Es enthält keinen Code, keine Grafiken und keine Texte
anderer Bildmischer-Programme.

## Herunterladen

Die fertige Fassung liegt unter **Releases** als ZIP: entpacken, `takedeck.exe` starten.
`libomt.dll` und `libvmx.dll` müssen im selben Ordner bleiben. Für Aufnahme und Streaming wird
`ffmpeg` gebraucht.

## Selbst bauen

```
cargo build --release
```

Ergebnis: `target\release\takedeck.exe` (die beiden OMT-Bibliotheken werden beim Bau daneben gelegt).

## Lizenzen

Siehe [THIRD-PARTY.md](THIRD-PARTY.md).
