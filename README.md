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
- Webseiten live, mit Ton und durchsichtig, Netzwerk-Streams, SRT, OMT, NDI®, Gäste per Browser-Videoanruf
- Titel mit eigenem Titel-Designer, Laufschrift, Uhr, Countdown, Punktestand, Datenquellen, Chat-Kommentare
- Wiederholungen in Zeitlupe aus mehreren Blickwinkeln, verzögerte Quellen

**Ausgabe**
- Aufnahme, Mehrfachaufnahme aller Quellen, Livestream zu mehreren Zielen (RTMP/SRT) mit Verzögerung
- 8 Ausgänge (SDI-Karte, SRT, OMT, NDI®), virtuelle Kamera (über den Treiber von OBS Studio), Vollbild-Ausgaben
- Läuft auch minimiert in voller Bildrate weiter

**Ton**
- Mischer mit Summe und 7 Bussen, Klangregler, Kompressor, Gate, VST3-Effekte, ASIO-Geräte, Lautheit nach EBU R 128

**Steuerung**
- Tasten, MIDI-Pulte mit Lämpchen, Browser (Handy/Tablet), HTTP, Text-Steuerung über TCP, Signallicht, Schwenkkameras
- Automatik-Regeln und Abläufe mit Werten, Bedingungen und Wiederholungen

**Neu in 0.3.0:** Ton aus Webseiten · VST3-Effekte (64 Bit) in jedem Tonkanal · ASIO-Geräte als Eingang, Abhörweg und Bus-Ausgang · Ausgabe über SDI-/HDMI-Karten der DeckLink-Familie (Treiber „Desktop Video“ nötig) · Lämpchen an MIDI-Pulten zeigen den Zustand.

Die SDI-Ausgabe ist gegen einen Nachbau der Schnittstelle geprüft, noch nicht mit einer echten Karte. VST- und ASIO-Teile laufen in eigenen Hilfsprozessen: Stürzt dort etwas ab, geht die Sendung weiter.

Das Programm ist eine eigenständige Neuentwicklung. Es enthält keinen Code, keine Grafiken und keine Texte
anderer Bildmischer-Programme.

## Herunterladen

Unter **Releases** liegt `TakeDeck-…-Setup.exe`: herunterladen, starten, „Installieren“ klicken. Es installiert nur für
das eigene Benutzerkonto und braucht keine Administratorrechte. Wer nichts installieren möchte, nimmt das ZIP: entpacken,
`takedeck.exe` starten (`libomt.dll` und `libvmx.dll` müssen im selben Ordner bleiben).

Das Setup ist nicht mit einem gekauften Zertifikat signiert. Windows zeigt deshalb beim ersten Start eventuell
„Der Computer wurde durch Windows geschützt“ → „Weitere Informationen“ → „Trotzdem ausführen“.

Für Videos, Aufnahme und Streaming wird das kostenlose Werkzeug [ffmpeg](https://ffmpeg.org/download.html) gebraucht.

**Updates:** Hilfe → „Nach Updates suchen“. Beim Start fragt TakeDeck bei GitHub nach einer neuen Version (abschaltbar);
installiert wird nur nach einem Klick und nie während einer Aufnahme oder eines Livestreams.

**Fehler melden:** Hilfe → „Fehler melden“. Der Bericht ist vorher ganz zu sehen und wird nie von selbst gesendet.

## Selbst bauen

```
cargo build --release
```

Ergebnis: `target\release\takedeck.exe` (die beiden OMT-Bibliotheken werden beim Bau daneben gelegt).
Setup: `bash tools/setup-bauen.sh` (Git Bash).

## Lizenzen

Siehe [THIRD-PARTY.md](THIRD-PARTY.md).
