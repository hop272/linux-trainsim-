# Credits and licences

linux-trainsim is open source. All content in this repository is either
written for this project or generated in code. No copyrighted MSTS or
OpenRails content is included.

## Code and libraries (open source crates)

| Project | Licence | Use |
| --- | --- | --- |
| [Bevy](https://bevyengine.org) 0.20.1 | MIT OR Apache-2.0 | Engine: rendering, UI, audio, input, windowing |
| [ron](https://github.com/ron-rs/ron) 0.12.3 | MIT OR Apache-2.0 | Route and train data files |
| [serde](https://serde.rs) 1.0.230 | MIT OR Apache-2.0 | Data file decoding |
| Rust standard library and the crates Bevy pulls in | MIT OR Apache-2.0 (see each crate) | Build and run time |

The game links against system libraries (Vulkan loader, X11, Wayland,
ALSA, libxkbcommon). These are not bundled with this repository.

## Game content (all self-made or generated, CC0 1.0)

The following were made by this project and are released under
[CC0 1.0 Universal](https://creativecommons.org/publicdomain/zero/1.0/):

- **Train models** (`src/train.rs`): the GBRf Class 66 with HOA hoppers,
  the InterCity 125 HST (two Class 43 power cars and four Mk3 coaches),
  and the Northern Class 158 two-car DMU are built as multi-part meshes in
  code (no downloaded glTF models). Liveries are approximate
  interpretations; no trade marks or logos are included.
- **Train specs** (`assets/trains.ron`): powertrain, mass, tractive
  effort, brake force and maximum speeds are real published figures
  (rounded; from public class references such as Wikipedia class pages
  and Railway Performance Society data). Facts are not copyrightable and
  no text was copied from those sources.
- **Audio** (`src/audio.rs`): diesel idle, diesel under load, wind, brake
  squeal, two-tone horn, AWS warning tone, rail-joint clack and electric
  hum. All eight sounds are synthesized in code as 16-bit WAV data at
  session start. No recorded files are shipped.
- **Textures and sky** (`src/graphics.rs`): ballast, rail, sleeper,
  grass, gravel (base colour and normal maps) and the sky gradient with
  clouds and sun glow. All are generated in code with value noise.
- **Routes** (`assets/route.ron`, `assets/routes/pennine.ron`): Cedar
  Valley Line and Pennine Moors Line, written for this project. Their
  speed limits, limit zones and station lists are made up for the game.
- **Speed limit signs and OpenRails scenery stand-ins** (`src/world.rs`):
  round speed signs and the simple conifers, bushes, buildings and crates
  drawn for `.w` scenery objects are built in code from Bevy primitives.
- **Save format and drive modes** (`src/save.rs`, `src/drive.rs`): original
  code. No new third-party crates were added in stage 3.
- **Stage 4 code** (`src/topology.rs`, `src/signals.rs`, `src/shapes.rs`,
  `src/cab.rs` and changes in `src/world.rs`, `src/hud.rs`, `src/route.rs`,
  `src/openrails.rs`, `src/settings.rs`, `src/main.rs`, `src/menu.rs`):
  track node graph, signal aspect logic, AWS warning, `.s` shape reader,
  cab interior, signal posts and heads. Original code; no new crates.
- **North Pennine Main Line** (`assets/routes/northline.ron`): a self-made
  CC0 sample route (20.0 km, two stations plus Fell End, a passing loop, a
  siding junction, 11 signals). Names, distances and speeds are invented for
  the game; it is not real railway data.
- **Stage 5 code** (`src/environment.rs`, `src/shapes.rs`, `src/openrails.rs`,
  `src/world.rs`, `src/cab.rs`, `src/hud.rs`, `src/settings.rs`, `src/menu.rs`,
  `src/signals.rs`, `src/train.rs`, `src/audio.rs`, `src/graphics.rs`,
  `src/main.rs`): time of day and weather, night lamps, live switch changes,
  terrain heightfield, DDS/ACE texture readers, multi-material shapes,
  electric hum, clearer cab and HUD strip. Original code; no new crates.
- **Class 390 and Class 08** (`assets/trains.ron`, `src/train.rs`): meshes
  built in code and performance figures from public class references. The
  liveries are approximate; no trade marks or logos are included.
- **Sample terrain** (`assets/openrails/SampleLine/terrain.ron`): a self-made
  CC0 height grid of 17 x 17 samples for the sample route.
- **Sample shapes and textures** (`assets/openrails/SampleLine/sample.s`,
  `sample_tree.s`, `textures/CC0.txt`, `textures/brick.ppm`,
  `textures/foliage.ppm`): real `.s` geometry written for this project, and
  8x8 / 16x16 PPM textures generated in code, all CC0. The texture folder
  carries a `CC0.txt` marker that the loader checks.
- **World scenery** (`src/world.rs`): terrain, station, water tower,
  barn, telegraph poles, trees and bushes, all built in code.
- **OpenRails loader and sample** (`src/openrails.rs`,
  `assets/openrails/`): the loader is original code. The sample route
  `SampleLine` (2.2 km, with a placed building and a tree in `sample.w`)
  and the sample train (`SampleDiesel.eng`, `SampleHopper.wag`) were
  written for this project and are CC0. They
  follow the *format* of MSTS/OpenRails text files; no MSTS or OpenRails
  files, shapes, routes or trains are redistributed.

- **Stage 6 code** (`src/simisa.rs`, `src/content.rs`, `src/shapes.rs`,
  `src/openrails.rs`, `src/trains.rs`, `src/train.rs`, `src/menu.rs`,
  `src/audio.rs`, `src/signals.rs`, `src/world.rs`, `src/main.rs`): SIMISA
  `SIMISA@F` decompression (pure-Rust inflate), binary `.s` shape reader,
  ACE / DDS / PNG / PPM texture reader, placeholder texture, recursive
  `ROUTES` / `TRAINS` scan, `.eng` / `.wag` `WagonShape` and `Size` loading,
  train shape drawing, folder browser, route and train lists, menu layout
  for small screens, content report page and log lines, AWS warning tone
  and wind ambience. Original code; no new crates. The file formats follow
  the Open Rails project's published source code
  (https://github.com/openrails/openrails, GPL-3.0): `SBR.cs`, `TokenID.cs`,
  `STFReader.cs`, `ShapeFile.cs`, `AceFile.cs`, `WorldFile.cs`,
  `EngineFile.cs`, `WagonFile.cs` and `MSTSWagon.cs` were read as the format
  reference. No Open Rails code or content is copied or linked into this
  game; this game is not derived from Open Rails source.

## Not included

- No MSTS or OpenRails routes, trains, sounds, shapes, textures or other
  assets are included or downloaded. The loader only reads files the user
  already has on their own computer.
- Microsoft Train Simulator, Open Rails and railway company names and
  logos are the property of their owners. They are used here only as
  factual references (class names, numbers and specifications).
