# linux-trainsim

A free train simulator for Linux, written in Rust with Bevy 0.20.1 and
Vulkan. It has two ways to play:

- **Routes and trains with OpenRails / MSTS content compatibility.** Drive
  the built-in routes and British trains, or load the OpenRails / MSTS
  `ROUTES` and `TRAINS` folders you already have on your computer.
- **Open World Mode.** Pick any start and end on the railway network, pick
  any train, and the game builds the world along the line from real open map
  and elevation data while you drive.

There is no timetable to obey, no account and no server. The game is
proprietary software; see [Licence](#licence) and [CREDITS.md](CREDITS.md).

## What is in the sim now

### Driving and physics

- **Explore Route** free drive on any route, with a start point and
  direction. **Timetable** is a stub: no timetable is loaded and nothing
  forces a schedule.
- **Per-car OpenRails-compatible physics**: mass, power, tractive effort,
  adhesion (Curtius-Kniffler with weather), Davis and curve resistance,
  gravity, air brakes, couplers, tilt and wheel slip. Traction curves and
  per-vehicle values from `.eng` and `.wag` files are used when present.
- **Built-in routes**: Cedar Valley Line, Pennine Moors Line and North
  Pennine Main Line. **Built-in trains**: GBRf Class 66 with HOA hoppers,
  InterCity 125 HST, Northern Class 158, Avanti Class 390 Pendolino (140 mph
  / 226 km/h) and BR green Class 08.
- **Signals, AWS and switches**: block signals with aspects, optional AWS
  signal warning (`K` in Options; `X` cancels), and `G` sets the next switch
  to normal or branch.
- **Speed limits and assist**: the HUD shows the current limit, the next
  limit and its distance. Overspeed only warns when the assist is off (`L`).
  The light brake assist slows the train; it never stops it.
- **Speed units**: km/h (default) or mph, set in Options (`F2`), for the HUD
  speed, speed limits, overspeed text and cab speed readouts. The choice is
  saved in `settings.ron`.
- **Save and resume**: `F6` saves the session, `F9` resumes it from the main
  menu or pause menu. Bad saves are refused with a reason.
- **Cameras**: `1` cab, `2` chase, `3` side, `4` overhead, `5` trackside,
  `6` free. `C` switches cab / chase, `B` snaps behind the train, `T`
  changes the trackside spot. In free view `I` / `K` move along the line,
  `J` / `L` strafe, `Q` / `E` move down / up, `Shift` is faster, `N` jumps
  to the next station and `M` to the next speed limit sign.
- **Sound**: generated built-in sounds (diesel idle and load, electric hum,
  wind, brake squeal, horn, AWS, signal cue, rail clacks) through Bevy audio
  (ALSA / PipeWire), plus OpenRails `.sms` sounds from the train and route
  content. `O` mutes; `-` / `=` change the volume; `F4` shows the sound list.
- **Content report**: pause menu **Content report** (`F10`) lists what
  loaded, what failed and why: folder, routes, trains, shapes, textures,
  scenery, terrain, audio and Open World data. The same lines go to the log.

### OpenRails / MSTS content compatibility

OpenRails and MSTS content is not shipped with the game. The loader reads
files the user already has on their own computer, with no conversion step.
Files may be UTF-16LE / BE, UTF-8 or `SIMISA@F` compressed text.

- **Routes**: `ROUTES` / `TRAINS` folder layouts, `.trk` files at any depth
  (up to eight folder levels, hidden folders skipped), `.tdb` track database
  and `tsection.dat` (route folder, `OpenRails/`, `GLOBAL/`, local
  `*tsection*.dat`). Route names come from the `.trk` `Name` block.
  `ACTIVITIES/*.act` files give the activity list.
- **World files**: text `.w` files with `Static` scenery, `TrackObj` track
  pieces and `RoadObj` road pieces, placed at their real positions, facings
  and scales when their shapes can be read. Streaming keeps scenery near the
  line.
- **Terrain**: real OpenRails terrain tiles (`.t` + `_y.raw` heights,
  shaders, patches and water level) are read, and the route's baked track is
  placed on that terrain. A route without `.t` files can supply a
  `terrain.ron` height grid; without either the ground is a flat plane.
- **Shapes and textures**: text `.s` shapes and binary SIMISA `.s` shapes
  (points, UVs, normals, matrices, hierarchy, images and `indexed_trilist`
  primitives), `.sd` descriptors, `.ace` textures (`SIMISA@F` / `SIMISA@@`,
  DXT1/3/5, 16-bit colour and structured channels), `.dds` and `.png`.
  Missing or unreadable textures draw a quiet natural fallback, and the
  content report says why. `.ppm` is only used with a `CC0.txt` marker.
- **Trains**: `.eng` / `.wag` files for mass, power, tractive effort, speed,
  brake force, shape, `Size` and per-vehicle physics values. `.con` consists
  are read and built from their engines and wagons. Each vehicle draws its
  shape's own meshes and textures; a box is the fallback when no shape can
  be read.
- **Cab views**: the content's `.cvf` cab view drives a 2D cab (background
  image, digital readouts, dials, gauges, levers, switches and buttons) with
  a `CABVIEW3D` shape and `ORTS3DCabHeadPos` when the train provides one.
  If no cab is found, the built-in fallback cab is used and a notice says
  so.
- **Route sky and sound**: `ENVFILES/<season><weather>.env` sky layers and
  colours, and `.sms` sounds from the train, `ingame.sms`, `crossing.sms`
  and `.ws` world sound sources. The procedural sky and built-in sounds are
  the fallback.

### Open World Mode from real map data

Open World Mode has no fixed route files. The line can be any connected
standard gauge line covered by the map data. The world streams in 400 m
chunks around the train: terrain and track, nearby railway lines, buildings,
roads and paths, walls, fences, street furniture, platforms, signals,
catenary, water, trees and grass. [OPEN_WORLD.md](OPEN_WORLD.md) has the
longer notes and current limits.

The game uses OpenStreetMap for the line, buildings, roads, land cover,
stations and search; Copernicus DEM GLO-30 for ground heights; Natural Earth
for the map background; and Open-Meteo for live weather. On top of that, two
optional Great Britain datasets sharpen the map and the track:

- **OS Open Zoomstack** (GeoPackage, Great Britain): rail, stations, roads,
  buildings, woodland, contours and surface water. In `F2` Options use
  **Download OS maps data**, or put the `.gpkg` in `localdata/os/`. The file
  stays read-only and is never shipped.
- **Network Rail Track Model** (Shapefile zip, Great Britain): Railway
  Links and Railway Nodes for real track centrelines and switches. In `F2`
  Options use **Rail data site** and **Choose Track Model zip**, or put the
  `.zip` in `localdata/nwr/`. The zip is read straight from disk and never
  unpacked.

Both folders are under the repository root when the game runs from it, else
under the user data folder. When a dataset is missing, Open World works
from OpenStreetMap and the remaining data. The cache is at
`$XDG_DATA_HOME/linux-trainsim/openworld` (usually
`~/.local/share/linux-trainsim/openworld`); nothing is written into the
repository.

#### Start an Open World drive

1. In the main menu choose **Open World Mode**. The map opens on the area of
   the last drive (or central Scotland on the first run).
2. Search for a place in the search box and press Enter, or drag the map
   and use the wheel to zoom. Towns and stations carry labels.
3. Choose **Set start**, then click the map or a station. Choose **Set end**
   and do the same. Both points snap to the nearest standard gauge line.
4. The route preview shows the length, track count, OSM ways, how far each
   point snapped, and how much of the line is tagged electrified. **Swap**
   swaps the two points; **Clear** removes them.
5. Pick a train from the list under the map. Every train in the catalog
   works on any line.
6. Choose **Start Driving**. The game fetches the data it needs (and saves
   it in the local cache), builds the first chunks and starts the session.
   A later drive over the same area starts from the cache.

#### Open World graphics

- **Terrain**: Copernicus DEM ground shaped around the line so the track
  sits on a cutting or embankment. The ground blends five photo layers
  (grass, meadow, soil, rock, gravel) by OpenStreetMap land cover and slope.
- **Track and structures**: rail profile, sleepers, ballast shoulders,
  catenary masts, wires and droppers, signals, platforms and switch rails
  where lines join. Other railway lines nearby are drawn too (loops,
  sidings, yards, disused lines). Bridges, viaducts, tunnels, cuttings and
  embankments come from the OpenStreetMap tags on the rail ways.
- **Buildings and streets**: buildings on levelled pads from their
  footprints, with windows, doors, roofs and chimneys where the data gives
  wall and roof colours and roof shape. Roads, paths, walls, fences, street
  lamps, benches, shelters, bins, cycle stands, post boxes, fountains,
  gantries and shop buildings come from the map. A building whose footprint
  contains the line becomes an open-ended over-track shed.
- **Vegetation and water**: alpha-card trees, conifers, bushes, hedges and
  grass tufts; lake, pond and river surfaces with ripples, sheen, sun
  glitter and depth colour. Dry ground, rain wetness and snow follow the
  weather.
- **Sky**: physical sky, sun, moon with its phase, stars, clouds, fog,
  shadows and sunrise / sunset colours for the set time and date. Thunder
  storms add lightning and thunder.
- **Ray-traced water and glass**: runs when the graphics card can do the
  compute pass. The `F2` quality level (`G` in Options) switches it in Open
  World: off at Low, on at Medium and High. `OW_RT=0` forces it off for a
  run and `OW_RT=1` forces it on; `OW_RT_TILES` and `OW_RT_PX` set the
  reflection tile grid. With the pass off, water uses a plain sky
  reflection.

### Weather and time settings

All choices are in the `F2` Options screen and saved with the settings.

- **Fixed routes**: **Time of day** (`F7` / `F8` in Options or driving, 30
  minute steps) and **Weather** (`Y`): Clear, Overcast with rain, Fog or
  Snow. Weather changes traction adhesion, wetness and snow cover.
- **Open World - Time**: **Live** (real time at the place), **Fixed** (a
  chosen hour) or **Running** (a clock from a chosen start hour at a chosen
  speed, from real time up to 3600x). **Use live time** returns to Live.
  While driving, `F7` / `F8` step the fixed hour.
- **Open World - Weather**: **Live** from the Open-Meteo report for the
  place and time, or a fixed preset: Clear, Partly cloudy, Overcast, Rain,
  Heavy rain, Snow, Fog or Thunder. Wind speed and visibility can be set
  for a preset. **Use live weather** returns to Live. While driving, `Y`
  steps the weather. Live weather aims to refresh every 12 minutes and
  after the train moves more than 15 km; the last good report is cached.
- `OW_TIME=YYYY-MM-DDTHH:MM` fixes the local date and time at startup.
  `OW_WEATHER=clear|cloudy|drizzle|rain|showers|snow|thunder|fog` fixes a
  weather state and skips the network. `OW_WEATHER_OFFLINE=1` keeps the
  last cached report.

## F2 Options and F5 rescan

Press `F2` (or `Tab`) in the main menu. The Options screen has:

- Graphics quality, FSR upscaling, RCAS sharpening, sharpen strength, sound
  volume, mouse sensitivity.
- **Speed units**: km/h or mph.
- Speed limit assist, AWS signal warning.
- Time of day, Weather.
- **OpenRails content folder** with **Browse...** (`B`) and **Reload**.
- **OS maps data**: download, resume, stop, or cancel the OS Open Zoomstack
  GeoPackage.
- **Open World - Time** and **Open World - Weather** choices.
- **Network Rail Track Model**: **Rail data site** opens the download page;
  **Choose Track Model zip** picks a zip from your computer.

**F5** rescans the OpenRails content folder and updates the route and train
lists, the same as **Reload**. It does not need a restart.

### How to load OpenRails content

1. Start the game, press `F2`, then click **Browse...** in the OpenRails
   content folder row (or press `B`).
2. Browse to the folder that holds `ROUTES` and `TRAINS` (or to a route
   folder that holds a `.trk` file). A folder with a `.trk` inside is marked
   `[route found here]`; one with a `ROUTES` sub-folder is marked
   `[Routes folder]`.
3. Click **Use this folder** (or press `Space`). The line at the top shows
   what was found, or an error line.
4. Click **Cancel** or press `Esc` to return to Options. The folder is saved
   in `settings.ron` and loaded again at the next start. Use `F5` or
   **Reload** after adding content.
5. Go back to the main menu. Routes found in the folder appear in the route
   list by their real names, marked `[OpenRails]`. Trains from the folder
   are marked `(OpenRails)`.
6. Press **Start driving** (or `Enter`).
7. While driving, press `Esc`, then `F10` (or click **Content report**) to
   see what loaded and what failed.

The self-made sample is at `assets/openrails/SampleLine` and
`assets/openrails/Trains/Sample`. Pick `assets/openrails` in the browser to
load both.

## Keys

The in-game **Key Commands** page (`F1`) shows the same list.

### Driving

| Key | Action |
| --- | --- |
| `W` / `Up`, `S` / `Down` | Throttle up / down |
| `D` / `Right`, `A` / `Left` | Brake apply / release |
| `R` | Reverser |
| `Space` | Horn |
| `H` | Bell (hold) |
| `O` | Mute sound |
| `-` / `=` | Sound volume down / up |
| `F4` | Sound list |
| `X` | Cancel AWS warning |
| `G` | Next switch: normal / branch |
| `F6` | Save session |
| `F9` | Load saved session |
| `F3` | FPS counter on / off |
| `Z` | Electric supply warning override |
| `F7` / `F8` | Time back / forward (30 minutes) |
| `Y` | Next weather |

### Views

| Key | Action |
| --- | --- |
| `1`..`6` | Cab, chase, side, overhead, trackside, free |
| `C` | Switch cab / chase |
| `B` | Snap chase camera behind the train |
| `T` | Next trackside spot |
| Right mouse | Look / orbit |
| Mouse wheel | Zoom / move free camera |
| `I` / `K` | Free camera: move along the line |
| `J` / `L` | Free camera: strafe left / right |
| `Q` / `E` | Free camera: lower / raise |
| `Shift` | Free camera: move faster |
| `N` | Free camera: next station |
| `M` | Free camera: next speed limit sign |

### Pause menu and main menu

| Key | Action |
| --- | --- |
| `Esc` | Pause / continue (main menu: quit) |
| `Enter` | Continue (main menu: start) |
| `F6` | Save your game |
| `F9` | Load saved session |
| `F1` | Key Commands |
| `F10` | Content report |
| `Backspace` | Restart |
| `F12` | Hide / show the on-screen display |
| `Left` / `Right` | Main menu: route |
| `Up` / `Down` | Main menu: locomotive / consist |
| `M` | Main menu: activity |
| `[` / `]` | Main menu: start point |
| `V` | Main menu: direction |
| `F2` or `Tab` | Main menu: Options |

### Options and content browser

| Key | Action |
| --- | --- |
| `B` | Browse content folder |
| `G` | Graphics quality |
| `S` | Sharpening on / off |
| `Z` / `X` | Sharpening strength down / up |
| `-` / `=` | Sound volume |
| `,` / `.` | Mouse sensitivity |
| `U` | Speed units km/h / mph |
| `L` | Speed limit assist |
| `K` | AWS signal warning |
| `F7` / `F8` | Time of day |
| `Y` | Weather |
| `F5` | Reload content folder |
| `Esc` or `Backspace` | Back |
| Browser: `Up` / `Down`, `PageUp` / `PageDown` | Pick folder |
| Browser: `Enter` | Open folder (or choose zip) |
| Browser: `Space` | Use this folder (or choose zip) |
| Browser: `Backspace` | Up one folder |
| Browser: `Esc` | Cancel |

Map screen: drag with the mouse to pan, wheel to zoom, click to set the
point being picked, and `Enter` in the search box to run the search.

## Build and run on Linux

The game is Linux-only and needs a working Vulkan driver, Rust (edition 2024
toolchain), X11 or Wayland, and the system libraries below. Install Rust
with `rustup` if needed.

### CachyOS / Arch

```sh
sudo pacman -S --needed base-devel clang pkgconf rustup \
    libxkbcommon wayland libx11 libxcursor libxi libxrandr libxinerama \
    alsa-lib vulkan-radeon
rustup default stable
git clone https://github.com/hop272/linux-trainsim-.git
cd linux-trainsim-
cargo run --release
```

**Sound needs `alsa-lib`.** Without it, Bevy audio cannot open a sound
device and the game runs silently. PipeWire or PulseAudio with ALSA support
also works, because Bevy audio uses the ALSA interface.

### Ubuntu / Debian

```sh
sudo apt install build-essential pkg-config libasound2-dev \
    libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev \
    libxrandr-dev libxinerama-dev libvulkan1 mesa-vulkan-drivers
```

Then `cargo run --release`. On a laptop, start with Low or Medium quality
in Options.

### Headless or missing display libraries

If a plain cargo command fails on `wayland-sys` or other display libraries,
or you need to run without a display, use the recipe in
`tools/proof_display.sh`. It downloads the needed Ubuntu packages into a
private temp folder, starts Xvfb with software Vulkan (Mesa lavapipe), sets
the library paths, runs your command and removes the temp folder:

```sh
tools/proof_display.sh cargo build --release --offline
```

## Checks and test recipe

The tests are self-contained and use synthetic, self-made fixtures only.
They pass with no real OS or Network Rail data, no network and no OpenRails
content.

```sh
cargo fmt --all --check
cargo test --release --offline
cargo build --release --offline
```

The test suite covers the physics (traction, adhesion, brakes, couplers,
resistance, placement), built-in trains including the Pendolino 140 mph top
speed, the settings file and speed unit conversion / toggle default, the
OpenRails loaders (tracks, terrain, shapes, textures, cab views, sound,
activities and trains), the Open World map, route planning, terrain, OS and
Network Rail readers with made-up data, and the menu logic.

`tools/test_openworld_proof.py` runs the Python proof harness self-tests:

```sh
python3 -m unittest tools/test_openworld_proof.py
```

It checks the made-up OS GeoPackage and Network Rail zip builders, the
made-up corridor route plan and terrain grid, and cleanup. It never
downloads or unpacks the real OS Open Zoomstack or Network Rail Track Model
zips.

## Proof tools

`tools/proof_display.sh` is the headless display wrapper described above.

`tools/openworld_proof.py` is the Open World proof harness. It builds a
route from OpenStreetMap railway geometry (or from a made-up corridor), can
make a small made-up OS GeoPackage and Network Rail Track Model zip from
that geometry in a private temp folder, runs the game headless through
`proof_display.sh`, saves screenshots and removes the temp folder. It never
downloads or unpacks the real OS or Network Rail zips.

```sh
python3 tools/openworld_proof.py --route stirling --shots /tmp/ow-proof
python3 tools/openworld_proof.py --made-up-rail 56.17633,-3.96038 \
    --shots /tmp/ow-proof --report-only
```

Routes include `stirling`, `bristol` and `rannoch`, or give
`--from-lat/--from-lon` and `--to-lat/--to-lon`. Other options include
`--lineside-s`, `--site`, `--report-only`, `--made-up-valley`,
`--cache-dir` and `--auto-only`.

Automatic shots inside the game are driven by environment variables: set
`OW_AUTO_DIR` to a folder and the game plans the route from
`OW_AUTO_FROM_LAT/LON` and `OW_AUTO_TO_LAT/LON` (default Stirling to
Dunblane), saves views such as `01_chase`, `02_driver_eye`,
`03_tree_line` and `04_water`, and exits. Extra variables:
`OW_AUTO_CHASE_S=40,1600`, `OW_AUTO_LINESIDE_S=339,7500`,
`OW_AUTO_LINESIDE_SIDE=1`, `OW_AUTO_LINESIDE_DIST=25`,
`OW_AUTO_LINESIDE_HEIGHT=8`, `OW_AUTO_ONLY=01,05`, `OW_AUTO_SETTLE=3`,
`OW_AUTO_AHEAD=1500`, `OW_AUTO_SITE_REPORT`, `OW_AUTO_SITE_VIEWS` and
`OW_AUTO_REPORT_ONLY`. `OW_MAP_SHOT=<dir>` (and optional `OW_MAP_ZOOM=13`,
`OW_MAP_PICK`) opens the map, saves `map.png` and exits. `OW_PERF_FRAMES` and
`OW_PERF_SECONDS` measure frame cost and log the result. `OW_NO_MIPS=1` and
`OW_ANISO=1` shorten software render proof runs. `OW_PROOF_GROUND_GRID` and
`OW_PROOF_CORRIDOR_FILE` are proof-only test inputs. `OW_PROOF_DISPLAY=1`
stops `openworld_proof.py` from re-entering `proof_display.sh`.

`tools/openworld/build_basemap.py` builds `assets/openworld/basemap.bin`
from Natural Earth vector data.

## Data sources and credits

The full notices are in [CREDITS.md](CREDITS.md) and
[THIRD_PARTY.md](THIRD_PARTY.md). The credit lines shown by the game are:

- **OpenStreetMap**: Map data © OpenStreetMap contributors, ODbL 1.0.
  Railway lines, stations, platforms, buildings, roads, water, land use,
  woodland and trees come from the Overpass API and are cached under the
  user's data folder. Search uses OpenStreetMap Nominatim.
- **OS Open Zoomstack**: Contains OS data © Crown copyright and database
  right. Licensed under the Open Government Licence v3.0. The player
  downloads the GeoPackage through Options; the game reads it read-only and
  does not ship it.
- **Network Rail Track Model**: Contains Network Rail Track Model data ©
  Network Rail (Open Government Licence v3.0). The player downloads the zip
  from raildata.org.uk and picks it in Options; the game reads it read-only
  and does not ship or unpack it.
- **Copernicus DEM GLO-30**: Elevation: Copernicus DEM GLO-30 © DLR e.V.
  2010-2014, Airbus DS GmbH, ESA.
- **Natural Earth**: map background (public domain).
- **Open-Meteo**: Weather data by Open-Meteo.com (CC BY 4.0). Free access is
  for non-commercial use; the credit line is shown on the map screen and in
  the content report.
- **VasTexture**: the PBR photo textures in `assets/openworld/textures/`
  are optimised CC0 1.0 samples from the VasTexture dataset (Zenodo record
  12629301 and Hugging Face `FlyingFrog/VastTextures`).
- **Liberation Sans** fonts: SIL Open Font License 1.1.
- **AMD FidelityFX FSR1** shader (`src/shaders/fsr.wesl`): MIT, Copyright
  (C) 2021 Advanced Micro Devices, Inc.

OpenRails and MSTS content is not shipped with the game. Our code follows
OpenRails behaviour and formulas; no OpenRails GPL code is copied or linked.

## Known limits

- `.s` shapes: distance level 0 only, `indexed_trilist` primitives only, no
  animations or skinning, no interlaced PNG, and ACE formats outside the
  supported list. Text `.s` files with `matrix` blocks are not transformed.
- `.w` files must be text (UTF-16 or `SIMISA@F` compressed text). Binary
  world files are not read. Scenery is kept near the loaded track line.
- Terrain: real OpenRails `.t` / `_y.raw` tiles are read, or `terrain.ron`;
  without them the ground is a flat plane.
- Textures that are missing or unreadable use the fallback texture, not a
  plain colour. Shapes that refer to another file type (for example `.bmp`
  or `.tga`) need a supported format (`.ace`, `.dds` or `.png`).
- Signal logic is simple block logic; there is no interlocking. Signals
  never stop the train. Timetable mode is a stub.
- Audio needs a working ALSA / PipeWire device. Without one the game runs
  silently.
- Open World is built within about 240 m of the line and terrain within
  about 360 m; farther away only fog and sky remain. The first drive over an
  area needs network access (or a warm cache).
- Other Open World railway lines are fixed tracks; junctions on the driven
  line have switch rails, but the points are not movable.
- Live weather is forecast model data on a grid, not a station observation.
  Fog, thunder, snow cover and the moon come from models or generated
  effects as described in [OPEN_WORLD.md](OPEN_WORLD.md).
- Ray-traced water and glass need a graphics card that can run the compute
  pass; proof shots use software Vulkan with the plain sky reflection.
- Desktop GPU frame rate, real sound output and real OpenRails content need
  checking on your own machine.

## Licence

linux-trainsim is proprietary software. The game code and the game content
are proprietary: copyright (c) 2026 Struan Mountford, all rights reserved.
The source is visible for reference only. People may buy and play a released
copy of the game for their own personal use. See [LICENSE](LICENSE).

## Credits

See [CREDITS.md](CREDITS.md) and [THIRD_PARTY.md](THIRD_PARTY.md). All game
content is self-made or generated in code; no copyrighted MSTS/OpenRails
content is included.
