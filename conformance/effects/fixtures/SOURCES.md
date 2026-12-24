# Conformance fixture sources

The media the corpus (`../corpus.toml`) starts its scenarios with. Each was made for the corpus as the simplest file its scenario needs, copies nothing, and is the repository's own work under its licences, MIT OR Apache-2.0. The other files here (`probe.wat`, `pass.jsonl`, `fail.jsonl`, `sam-values.json`) are text the scenarios read, not assets.

| File | What it holds | Scenario | Licence |
|---|---|---|---|
| `photo.png` | 32 × 32 RGB, flat red (200, 30, 30) | T17: the template's own picture | MIT OR Apache-2.0 |
| `sam.png` | 32 × 32 RGB, flat green (30, 200, 30) | T17: the picture its Photo control is given | MIT OR Apache-2.0 |
| `missing-effect.ecproj` | a project of one 64 × 48 composition, `Card`, whose one solid, `Back`, has an effect nothing provides | T31: the project it exports | MIT OR Apache-2.0 |
| `tone.wav` | half a second of a 440 Hz sine, 16-bit mono PCM at 8 kHz | T15: the audio its WAV export mixes | MIT OR Apache-2.0 |

`missing-effect.ecproj` is what the command line at the pin (`tools/oracle.sh`) saves of a project whose effect came from a plug-in it had loaded. The plug-in is `probe.wat` under an id of its own, which nothing loads afterwards, T24's probe included. In an empty folder, with `<repository>` the checkout and `<oracle>` the path `tools/oracle.sh` prints:

```sh
sed 's/craftbridge\.conformance/craftbridge.unavailable/' <repository>/conformance/effects/fixtures/probe.wat > absent.wasm
env -i EFFECTCRAFT_CONFIG_DIR="$PWD/config" <oracle> run --json --empty \
  effect.plugins.load '{"path":"absent.wasm"}' \
  comp.new '{"name":"Card","width":64,"height":48,"duration":0.4,"frameRate":10}' \
  layer.newSolid '{"comp":1,"name":"Back","color":"#336699"}' \
  effect.apply '{"comp":1,"layers":["Back"],"effect":"Gate Probe"}' \
  file.saveAs '{"path":"missing-effect.ecproj"}'
```
