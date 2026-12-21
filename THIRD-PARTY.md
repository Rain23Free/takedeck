# Fremde Bausteine und Lizenzen

| Baustein | Lizenz | Wo |
|---|---|---|
| egui / eframe / egui_glow (Oberfläche) | MIT oder Apache-2.0 | `vendor/egui_glow` ist eine angepasste Kopie (Bild eines minimierten Fensters), Lizenztext in `vendor/egui_glow/LICENSE-MIT` |
| Open Media Transport, `libomt.dll` + `libvmx.dll` | MIT | `vendor/omt/`, Lizenztext in `vendor/omt/LICENSE.txt` |
| alle weiteren Rust-Bibliotheken | jeweils eigene, siehe `Cargo.lock` | werden von cargo geladen |

**NDI®** ist eine eingetragene Marke von Vizrt NDI AB. NDI wird nicht mitgeliefert. Wenn NDI genutzt
werden soll, lädt das Programm auf Wunsch die kostenlose NDI-Laufzeit vom Hersteller (https://ndi.video).

Namen von Streaming-Diensten und anderen Programmen werden nur genannt, um zu beschreiben, wohin gesendet
oder womit zusammengearbeitet wird. Sie gehören ihren jeweiligen Inhabern.
