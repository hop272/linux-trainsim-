# Open World mode

Open World mode is a driving mode of `linux-trainsim` with no fixed route
files. You pick any start and end on the railway network, pick a train, and
the game builds the world around the line from real open data while you
drive. The line can be any connected standard gauge line in
OpenStreetMap, in any country the map data covers.

The world is streamed in 400 m chunks along the line. Each chunk holds the
terrain and track under and beside the train, the nearby railway lines,
buildings, roads, walls and fences, street lamps, platforms, signals,
catenary and water. A chunk stays in memory for a while after the train
passes it.

## Start a drive

1. In the main menu choose **Open World Mode**. The map opens on the area of
   the last route you started (or on Scotland on the very first run).
2. Find a place: type in the search box and press Enter, or drag the map
   (mouse) and use the wheel to zoom.
3. Choose **Set start**, then click the map or a station. Choose **Set end**
   and do the same. Both points snap to the nearest standard gauge line.
4. The map shows the route preview: length, track count, OSM ways, how far
   each point snapped and how much of the line is tagged electrified.
   **Swap** swaps the two points; **Clear** removes them.
5. Pick a train from the list under the map. All trains in the game catalog
   can be used on any route.
6. Choose **Start Driving**. The game fetches the map and elevation data it
   needs (saved in a local cache), builds the first chunks and starts the
   session.

Data sources: OpenStreetMap (Overpass API) for the line, buildings, roads
and land cover; OpenStreetMap Nominatim for the search; Natural Earth for
the map background; Copernicus DEM GLO-30 for ground heights.

## Controls

The normal driving and camera keys work in Open World mode:

- `W` / `S` throttle up / down, `D` brake apply, `A` brake release,
  `R` reverser, `Space` horn, `O` mute.
- `1` cab, `2` chase, `3` side, `4` overhead, `5` trackside, `6` free
  camera. `C` switches cab / chase. `B` snaps the chase camera behind the
  train. Right mouse looks and orbits; the wheel zooms the free camera.
- `Esc` pauses. The pause menu has the content report (`F10`) and the
  key list (`F1`). `F12` hides or shows the on-screen display.

Map screen: mouse drag pans, wheel zooms, click sets the point that is
being picked; `Enter` in the search box runs the search.

## Settings

- **Time and date**: `F7` / `F8` move the time by 30 minutes. To set a
  moment at startup, use `OW_TIME=YYYY-MM-DDTHH:MM` (local time). The sun,
  sky, shadows and ambient light follow it.
- **FPS counter**: `F3` turns the frame counter on or off.
- **Ray tracing**: ray-traced water and glass reflections run when the
  graphics card can do the compute pass. The Options menu (`G`) quality
  level is the switch: in Open World the reflection pass is off at Low and
  on at Medium and High; it reads the level when a drive starts, so start
  the drive again after a change. `OW_RT=0` turns the pass off for a run
  and `OW_RT=1` forces it on; with the pass off the water uses a plain sky
  reflection.
- **Weather**: `Y` shows the next weather state.
- **Graphics quality**: Options menu, `G`; sharpening `S`, strength `Z`/`X`.

Other environment variables: `OW_RT_TILES` and `OW_RT_PX` set the ray
tracing tile grid; `LINUX_TRAINSIM_OPENWORLD_DIR` moves the cache folder.

## Graphics features

- **Terrain**: Copernicus DEM height inside the corridor, shaped around
  the line so the track sits on a cutting or an embankment with a gentle
  slope, never a wall. Lakes get a flat water level and a carved bed;
  rivers follow the valley. The ground material blends five photo layers
  (grass, meadow, soil, rock, gravel) by OpenStreetMap land cover and
  slope.
- **Track**: real rail profile, sleepers, ballast shoulder, catenary masts,
  wires and droppers, signals, platforms. Every other railway line near the
  route is drawn too: loops, sidings and yards in a duller tone, disused
  lines rusty and overgrown.
- **Buildings**: each building stands flat on a levelled pad under its own
  OpenStreetMap footprint, with windows, doors, roofs and chimneys. A
  building whose footprint contains the line becomes an over-track shed
  with its ends open toward the platforms, so the line stays in sight.
- **Streets and lineside**: roads with width from `width` or `lanes`,
  surface from `surface`, footpaths and cycleways, bridges, walls,
  retaining walls, fences, guard rails, hedges, street lamps, benches,
  shelters, bins, cycle stands, post boxes, fountains, gantries, a
  crossing deck where a road crosses the line, and shop buildings.
- **Vegetation**: trees, conifers, bushes, hedges and grass tufts as alpha
  cards with wind sway. Trees come from mapped trees, tree rows, woods,
  scrub and orchards.
- **Water**: lake, pond and river surfaces with ripples, sheen, sun
  glitter and depth colour; rivers flow down the valley.
- **Sky**: physical sky colour, sun direction, fog and shadows for the set
  time and date.

## Texture credits

- PBR photo textures in `assets/openworld/textures/`: asphalt, ballast,
  bark, brick, concrete, dirt, forest floor, grass, gravel, meadow, metal,
  render, rock, roof tiles, rust, slate, soil, stone, wood —
  **VasTexture (CC0 1.0)**, samples from Zenodo record 12629301.
- Leaf and grass cards (`foliage_broad.png`, `foliage_conifer.png`,
  `grass_card.png`): cut from the same VasTexture CC0 photos.
- Map background: Natural Earth (public domain).
- Map and line data: © OpenStreetMap contributors, ODbL 1.0.
- Search: OpenStreetMap Nominatim.
- Elevation: Copernicus DEM GLO-30 © DLR e.V. 2010-2014, Airbus DS GmbH,
  ESA.

See `CREDITS.md` for the libraries, shaders and fonts.

## Build and run

Needs Rust (edition 2024 toolchain), a Vulkan driver, X11 or Wayland and
the usual system libraries listed in `CREDITS.md`.

```
cargo build --release
./target/release/linux-trainsim
```

Choose **Open World Mode** in the main menu. The cache lives in
`$XDG_DATA_HOME/linux-trainsim/openworld` (usually
`~/.local/share/linux-trainsim/openworld`): rail data, corridor data, DEM
tiles and the last route area. Nothing is written into the repository.

Automatic proof shots for development: set `OW_AUTO_DIR` to a folder and
start the game. It plans the route given by `OW_AUTO_FROM_LAT/LON` and
`OW_AUTO_TO_LAT/LON` (default: Stirling to Dunblane), saves four views
(chase, driver eye, tree line, water) and exits. `OW_AUTO_ONLY=03` keeps
one view.

## Limits

- The world is built within about 240 m of the line (terrain within about
  220 m); distant views are the bare DEM shape.
- Other railway lines are drawn as fixed tracks: switches and crossovers
  where they meet the driven line are not modelled as movable points.
- The ray tracing pass only reflects the screen scene in coarse tiles on
  the graphics card; the CPU software renderer used for the proof shots
  cannot run it, so the shots show the plain sky reflection.
- The proof shots were made with a software Vulkan renderer (llvmpipe).
  Frame times on a real graphics card were not measured.
