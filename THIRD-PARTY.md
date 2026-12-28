# Fremde Bausteine und Lizenzen

| Baustein | Lizenz | Wo |
|---|---|---|
| egui / eframe / egui_glow (Oberfläche) | MIT oder Apache-2.0 | `vendor/egui_glow` (Bild auch bei minimiertem Fenster, Video über die Grafikkarte) und `vendor/eframe` (kein Bremsen beim Minimieren) sind angepasste Kopien, Lizenztext jeweils in `LICENSE-MIT` |
| Open Media Transport, `libomt.dll` + `libvmx.dll` | MIT | `vendor/omt/`, Lizenztext in `vendor/omt/LICENSE.txt` |
| `vst3` (Schnittstelle für VST3-Effekte) | MIT oder Apache-2.0 | wird von cargo geladen |
| alle weiteren Rust-Bibliotheken | jeweils eigene, siehe `Cargo.lock` | werden von cargo geladen |

**NDI®** ist eine eingetragene Marke von Vizrt NDI AB. NDI wird nicht mitgeliefert. Wenn NDI genutzt
werden soll, lädt das Programm auf Wunsch die kostenlose NDI-Laufzeit vom Hersteller (https://ndi.video).

**VST** und **ASIO** sind Marken der Steinberg Media Technologies GmbH. Effekte und ASIO-Treiber werden nicht
mitgeliefert; TakeDeck spricht an, was auf dem Rechner installiert ist.

**DeckLink** und **Desktop Video** sind Marken von Blackmagic Design. Der Treiber wird nicht mitgeliefert;
TakeDeck ruft die mit ihm installierte Schnittstelle auf.

Namen von Streaming-Diensten und anderen Programmen werden nur genannt, um zu beschreiben, wohin gesendet
oder womit zusammengearbeitet wird. Sie gehören ihren jeweiligen Inhabern.
