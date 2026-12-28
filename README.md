# TakeDeck

Eigener Live-Bildmischer für Windows, geschrieben in Rust mit egui.

![TakeDeck](docs/screenshot.png)

**Bild**
- Vorschau und Sendung, 4 Übergangs-Tasten, Hebel, viele Übergangsarten, 8 Stinger mit Transparenz, „Verwandeln“
- 8 Einblendungs-Kanäle, 10 Ebenen je Quelle, Bild-im-Bild, zusätzliche Bildmischungen, virtuelles Studio
- Farbkorrektur, LUT (.cube), Ausstanzen von Grün/Blau/Schwarz, Zuschnitt, Drehen, weiche Fahrten
- Messgeräte: Helligkeit, Rot-Grün-Blau, Farbkreis, Verteilung

**Quellen**
- Kameras, Videos (auch mit Transparenz), Musik, Bilder, Diashow, Bildfolgen, Listen, Bildschirm und Fenster
- Webseiten live und durchsichtig, Netzwerk-Streams, SRT, OMT, NDI®, Gäste per Browser-Videoanruf
- Titel mit eigenem Titel-Designer, Laufschrift, Uhr, Countdown, Punktestand, Datenquellen, Chat-Kommentare
- Wiederholungen in Zeitlupe aus mehreren Blickwinkeln, verzögerte Quellen

**Ausgabe**
- Aufnahme, Mehrfachaufnahme aller Quellen, Livestream zu mehreren Zielen (RTMP/SRT) mit Verzögerung
- 8 Netzwerk-Ausgänge (SRT, OMT, NDI®), virtuelle Kamera (über den Treiber von OBS Studio), Vollbild-Ausgaben
- Läuft auch minimiert in voller Bildrate weiter

**Ton**
- Mischer mit Summe und 7 Bussen, Klangregler, Kompressor, Gate, Lautheit nach EBU R 128

**Steuerung**
- Tasten, MIDI-Pulte, Browser (Handy/Tablet), HTTP, Text-Steuerung über TCP, Signallicht, Schwenkkameras
- Automatik-Regeln und Abläufe mit Werten, Bedingungen und Wiederholungen

**Noch nicht enthalten:** VST-Effekte, ASIO, Ausgabe über SDI-Karten, Ton aus Webseiten, Rückmeldung an MIDI-Lämpchen.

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
