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
  slope, never a wall. The ground height is the mean of three rings around
  the point, each taking the second lowest of sixteen samples on a 100 m
  ring plus the centre, so ground under trees and buildings (where the
  DEM sits at canopy or roof height) stays closer to the true ground.
  Lakes get a flat water level and a carved bed; rivers follow the valley.
  Land under a still-water outline is carved from the water's bounding
  circle: inside 0.9 of the radius the bed sits 0.8 m below the water
  level, then a 6.5 m lip sits 0.12 m below it, then a 40 m apron blends
  back to the normal ground, so a pond is never buried by grass. Each
  terrain chunk picks its building pads and water beds by world overlap
  with its own terrain rectangle, so a neighbouring chunk that also draws
  ground over a pond carves it the same way. Roads, street furniture,
  walls, fences, guard rails, gantries and vegetation use the same carved
  surface, so nothing stands on the raw DEM height above a carved shore,
  and a bridge deck gets abutment blocks down to the ground at both ends. A terrain chunk builds
  its height field from DEM sub-tiles held as a flat slot list with no
  header copy, so the 360 m width and the dense height ring stay cheap:
  52 to 73 ms per chunk in a debug build on the test machine (147 to
  158 ms per chunk at 420 m before this change). The ground material
  blends five photo layers (grass, meadow, soil, rock, gravel) by
  OpenStreetMap land cover and slope.
- **Track**: real rail profile, sleepers, ballast shoulder, catenary masts,
  wires and droppers, signals, platforms, and switch rails where another
  line joins the driven line. Every other railway line near the route is
  drawn too: loops, sidings and yards in a duller tone, disused lines rusty
  and overgrown, each with textured ballast, sleepers and rails.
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
  scrub and orchards. The foliage material has no mirror sheen and leaf
  cards keep the same upward-leaning normal on both faces, and the
  fragment stage mixes a strong share of the leaf colour with the lit
  result, so leaves keep their colour in shade and at a grazing angle.
- **Water**: lake, pond and river surfaces with ripples, sheen, sun
  glitter and a teal depth colour; from above the surface adds a soft sky
  sheen, so steep views read as blue-green water; rivers flow down the
  valley. The water material is two-sided like glass; with a single-sided
  pipeline the sheet never drew at all.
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
(chase, driver eye, tree line, water) and exits. Extra views:
`OW_AUTO_CHASE_S=40,1600` (chase at those metre marks),
`OW_AUTO_LINESIDE_S=339,7500` with `OW_AUTO_LINESIDE_SIDE=1` (or `-1`),
`OW_AUTO_LINESIDE_DIST=25` and `OW_AUTO_LINESIDE_HEIGHT=8` (lineside views),
`OW_AUTO_ONLY=01,05` (prefix list of views to keep), `OW_AUTO_SETTLE=3`
(frames to wait per view) and `OW_AUTO_AHEAD=1500` (metres of chunks
ahead). `OW_MAP_SHOT=<dir>` with optional `OW_MAP_ZOOM=13` opens the map,
saves `map.png` and exits. `OW_NO_MIPS=1` and `OW_ANISO=1` shorten
software Vulkan proof runs.

## Limits

- The world is built within about 240 m of the line and the terrain within
  about 360 m; beyond that only fog and sky remain.
- In dense woodland and dense city the DEM can sit at canopy or roof
  height. The ground filter lowers it toward the true ground, but a small
  pond in deep cover can still sit in a hollow.
- The first drive over an area needs network access (Overpass, Nominatim,
  DEM and map tiles) unless the cache already holds that area.
- Other railway lines are drawn as fixed tracks. Junctions and crossovers
  where they meet the driven line show switch rails in the world, but the
  points are not movable.
- The automatic water shot places the eye over the largest still water in
  the corridor. At Stirling to Dunblane that is a 22 x 34 m pond at s 7570.
  The pond water material was single-sided and its sheet never drew; made
  two-sided it now shows in the level 04_water view as a flat blue sheet
  with white ripple sheen and a sun glint, and from overhead as a sheet
  inside the carved bowl. The thin dark wall slab that held still in the
  air by the pond is a mapped wall (`BarrierKind::Wall`) built on the raw
  DEM height instead of the carved ground; walls, fences, guard rails,
  gantries and vegetation now use the carved surface. That wall still
  stands inside the pond footprint (a mapped wall line crosses the water
  outline); it no longer floats, but it should be dropped where it would
  stand in water.
- A second corridor (Rannoch to Corrour, West Highland line, 11.57 km) was
  built; terrain build time there was 46 to 72 ms per chunk. Its largest
  still water has a 398 m radius; still-water receivers now go up to
  700 m. The 04_water view there shows the lake sheet from an eye 12 m
  above the water across to a low far shore, with faint ripple glints;
  the far left shore shows a straight edge where the 40 m carve apron
  ends. The steep dark pit seen at the shore in the earlier overhead
  lineside view was the uncarved neighbour terrain over the carved bowl;
  it was not re-shot after the terrain pad/bed overlap fix, so only the
  level lake shot is confirmed.
- Conifer cards still read pale blue-white on their shaded half (the
  sunlit half is green; broadleaf trees are green on both sides). The
  pale pixels measure the same colour (about 162, 177, 193) over grass
  and against the sky, so it is a constant sky-light colour, not the leaf
  colour. With a test fragment that outputs one constant colour, part of
  each card still showed another colour, so a second path on the leaf
  cards is the likely cause; not found yet. The foliage fragment's
  back-face normal flip was tried and made no difference.
- The choose-route map: `OW_MAP_SHOT` now opens the map screen itself
  (the old code returned early unless `OW_AUTO_DIR` was set and never
  opened the map) and the basemap loads on a worker thread. The shot at
  zoom 12, about 140 s after start while the Overpass rail overlay is
  still loading, shows the orange main line through Dunblane, Bridge of
  Allan and Stirling, grey other lines and the town labels. Main-town
  labels are 21 px and other towns 14 px tall on the 1024 px canvas
  (station labels 21 px from zoom 13, else 14 px); at zoom 12 a few labels near
  Stirling touch, and three names at the right edge are cut by the panel. The map image
  is still painted on the UI thread (up to 20 repaints a second while
  dragging), so pan smoothness on a real machine was not measured.
- The Paris Nord shed interior and a shaded London view were not re-shot
  this round: the test machine ran out of time before the fetch and shot.
  Only Stirling to Dunblane and Rannoch to Corrour were run.
- The ray tracing pass only reflects the screen scene in coarse tiles on
  the graphics card; the CPU software renderer used for the proof shots
  cannot run it, so the shots show the plain sky reflection.
- The proof shots were made with a software Vulkan renderer (llvmpipe).
  Frame times on a real graphics card were not measured.
