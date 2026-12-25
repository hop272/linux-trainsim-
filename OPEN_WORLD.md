# Open World mode

Open World mode is a driving mode of `linux-trainsim` with no fixed route
files. You pick any start and end on the railway network, pick a train, and
the game builds the world around the line from real open data while you
drive. The line can be any connected standard gauge line in
OpenStreetMap, in any country the map data covers.

The world is streamed in 500 m chunks along the line. Each chunk holds the
terrain and track under and beside the train, the nearby railway lines,
buildings, roads, walls and fences, street lamps, platforms, signals,
catenary and water. A chunk stays in memory for a while after the train
passes it.

In Britain, the Network Rail Track Model provides the route first. OS
Open Zoomstack adds nearby stations, roads and contours. OS reads use the
GeoPackage spatial index and a local cache. The game reads only the start
area before driving; it reads later areas in the background ahead of the
train. OpenStreetMap requests run after the OS read for each area and fill
gaps. A missing or empty Overpass reply does not prevent the drive from
starting. The full NWR graph is released after route planning. NWR line
features are then read in nearby windows, and map features and chunks well
behind the train are dropped.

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
   session. The loading screen shows completed NWR records, OS layers, route
   ground samples and initial chunks. Its spinner keeps moving while work
   runs.

Data sources: Network Rail Track Model and OS Open Zoomstack in Britain;
OpenStreetMap (Overpass API) for other railway data and remaining gaps;
OpenStreetMap Nominatim for the search; Natural Earth for the map background;
Copernicus DEM GLO-30 for ground heights; Open-Meteo for live weather.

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
- **Weather**: live weather comes from Open-Meteo for the place and time
  you drive. `Y` cycles live, clear, cloudy, rain, fog, snow, then back to
  live. A manual state blends in over 8 seconds, as does a new live report.
  The engine asks Open-Meteo at route start, every 12 minutes, and when the
  train moves more than 15 km from the last request. The request carries the
  player's latitude and longitude and asks for current conditions plus the
  hourly forecast: cloud cover, precipitation, rain, showers, snowfall,
  temperature, visibility, humidity, wind speed, wind direction and the WMO
  weather code. The request runs on one worker thread (`ow-weather`), so the
  frame and the UI never wait for it. The last good report is kept in memory
  and in `<cache>/weather/last.json`; a failed or offline fetch keeps the
  weather on screen. The engine turns the weather code into one of eight
  types (clear, cloud, drizzle, rain, showers, snow, thunder, fog).
  - **Wetness and snow**: rain wets and darkens ballast, soil, platforms,
    concrete, roads and roofs, and makes rail heads and metal shine. The
    wetness builds over about 30 seconds in heavy rain, then dries over a
    few minutes after rain stops (faster in warm wind). Snow settles while
    it falls in cold air and melts when the temperature rises. Ground snow
    is drawn by the terrain shader and catches on ballast, platforms, roads
    and roofs; the material handles are shared by every chunk, so all
    chunks change together.
  - **Wind**: wind speed and direction from the report set the sway of
    trees, bushes and grass, and a gust envelope moves them in calm spells
    and gusts. The same wind and gusts push rain streaks, falling snow and
    the short diesel smoke trail behind the train.
  - **Thunder**: a storm code makes lightning strikes: the sky, clouds and
    ground flash, a jagged bolt is drawn in the sky, and a generated thunder
    clap plays after the delay that fits the strike distance (about 3
    seconds per kilometre). Strikes come every few seconds while the storm
    lasts.
  - **Sky and light**: night skies show stars on clear nights; the moon disc
    with its phase, moon light and shadows follow the real moon position for
    the report time and place. Sunrise and sunset add a warm horizon and a
    rose upper sky. Cloud cover, rain and fog dim and tint the light.
  - **Rain and snow strength**: the reported mm/h and cm/h rates set the
    drop and flake sizes, fall speeds and how many are shown. Heavy rain
    adds splash ripples on the ground near the camera.
  - **Cost**: all network work is on the worker thread. Material uniforms
    are quantised and only uploaded when they change, so steady weather
    leaves the material assets alone.
  The traction weather enum and the HUD follow the displayed weather.
  Open-Meteo data credit: **Weather data by Open-Meteo.com (CC BY 4.0)**.
  Test hooks: `OW_WEATHER=clear|cloudy|drizzle|rain|showers|thunder|fog|snow`
  injects a fixed state and skips the network; `OW_WEATHER_OFFLINE=1` skips
  the network and keeps the last cached report; `OW_WEATHER_REFRESH=<secs>`
  sets the refresh period (clamped to 600 to 900 s); `OW_WEATHER_THUNDER_SECS`
  sets the longest gap between storm strikes (0.8 to 20 s);
  `OW_WEATHER_FLASH=1` holds a full lightning flash and bolt for storm proof
  shots; `OW_WEATHER_BOLT_AZ=<deg>` aims that bolt. `OW_TIME` forces the local date and time.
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
  cards. Trees come from mapped trees, tree rows, woods, scrub and
  orchards. All cards go through one foliage material with no mirror
  sheen; the fragment stage mixes a strong share of the leaf colour with
  the lit result, so leaves keep their colour in shade and at a grazing
  angle. Wind sway is off for now (see the limits below).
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
- Weather: **Open-Meteo.com** (https://open-meteo.com/), CC BY 4.0. Data
  credit: "Weather data by Open-Meteo.com".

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
ahead). Add `OW_WEATHER=clear|cloudy|rain|fog|snow|thunder` (with
`OW_WEATHER_FLASH=1` for a held bolt) and `OW_TIME` to make weather proof
shots repeatable at any corridor. `OW_WINDOW=1920x1080` sets the window size,
and `OW_PERF_FRAMES=14` runs that many playing frames, logs the average frame
time (`Open World perf: frame avg ... ms`) and exits; both are for frame-cost
measurements. `OW_MAP_SHOT=<dir>` with optional `OW_MAP_ZOOM=13` opens the map,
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
  The pond sheet shows in the level 04_water view as a flat blue sheet with
  ripple sheen and a sun glint, and from overhead inside the carved bowl.
  Mapped walls, fences, guard rails, gantries and plants that fall inside a
  still water outline (or within 2 m of its shore) are dropped: the fence
  and guard rail break on the dry parts and carry on across the water, wall
  blocks in water are left out. The wall line that used to stand in the
  pond is gone; the remaining walls stand on the grass outside it.
- Still water shore: a small pond (radius up to 30 m) is carved by its
  bounding circle, so a coarse grid cannot slip between its outline points.
  A long lake is carved by its own outline: bed inside the outline, a flat
  lip 6.5 m wide just below the water, then the bank rises to the DEM over
  a 40 m apron. The Rannoch to Corrour lake (398 m radius) overhead view
  at s 3358 now shows the lake sheet following the real shore with grass
  banks; the steep dark pit and the circular bowl with its straight rim
  are gone.
- Vegetation: all leaf cards (broadleaf, conifer, bush, grass tufts) go
  through one foliage material with one fragment shader. The pale
  blue-white half of each tree came from the wind vertex shader: with its
  displacement running, part of every tree was drawn a second time at the
  undisplaced position in pale sky colour (magenta test fragment, hidden
  kinds, a plain StandardMaterial and a default vertex shader were tried
  one by one; the pale part disappeared with the default vertex shader and
  with the displacement switched off). The foliage material now uses the
  standard PBR vertex shader, so every card on both sides reads leaf
  colour; wind sway of the cards is off until the second draw is found.
- The choose-route map: `OW_MAP_SHOT` opens the map screen itself, the
  basemap loads on a worker thread, and the map image is painted on a
  worker thread (`ow-mappaint`): the UI thread hands over a scene shot
  (view, basemap, rail data, preview, pins) and takes the newest finished
  buffer; one paint is in flight at a time and the 20 fps drag limit is
  only a fallback. Town labels keep 7 px and 5 px gaps, and a label slides
  inward or moves to the other side so it stays inside the canvas. The
  zoom 13 shot (the zoom the map opens on for Stirling to Dunblane) shows
  the rail overlay and town labels, none touching and none cut. Pan
  smoothness was not measured (software renderer, no pan input in a shot).
- Start screen load: the rail data is fetched in tiles of 0.25 degrees
  (about 28 x 17 km), one tile around the centre of the map view and the
  tile(s) that hold the chosen route. The same place always maps to the
  same tile, so each tile is one small JSON file in the user cache folder
  (`~/.cache/linux-trainsim/openworld/map/rail`); the basemap and the DEM
  cache stay where they were. The map and the route preview ask for the
  same tile, so a route inside the view needs no second fetch, and the
  preview/route job runs on a high lane ahead of map tiles. The route
  preview is planned as soon as its tiles are in the merged rail data, and
  START DRIVING depends only on that plan. Overpass requests have a 10 s
  limit and a short connect limit; the mirrors are tried one after the
  other (overpass-api.de first, where the other mirrors often time out or
  answer with an error page), an empty `elements` reply counts as a failed
  mirror, and only the first two mirrors get a second try after a 1 s
  pause, so a dead mirror costs one timeout and not minutes.
  Measured with the release binary on this VM (software Vulkan, map screen
  opened by `OW_MAP_SHOT` + `OW_MAP_PICK`; times from the `OW_TIMING=1`
  log): cold cache, Stirling to Dunblane: map open 0.00 s, basemap ready
  0.00 s, rail tile asked at 0.23 s, Overpass reply after 0.76 s, rails on
  the map 1.02 s, route preview ready and START DRIVING on 1.02 s. Warm
  cache, same route: rail cache hit 0.41 s, route ready 0.60 s. Second
  corridor, cold cache, Zürich HB to Winterthur (27.6 km rail, two tiles,
  a town-dense tile of 4.9 MB): first tile 1.15 s, second mirror answered
  the second tile in 2.61 s after mirror 1 gave HTTP 502, route ready
  5.12 s. Before this change one launch fetched a bbox of the whole
  visible view (up to about 500 km wide at zoom 8.5) for the map and a
  second, different bbox for the route preview, in one queue, with a 70 s
  limit and up to eight tries, and a bbox that changed with the view
  missed the cache: minutes of grey START DRIVING.
- Route snap: a click snaps to the nearest point ON the track, not to a
  vertex. Each segment of the nearby edges is projected on a local flat
  grid, the projection is clamped to the segment, and that point is
  inserted as a real vertex by splitting the edge. Up to eight nearby
  edges are tried for each click (nearest first) and the pair with the
  smallest snap distance wins; path cost only breaks ties (one kilometre
  of track counts as one metre of snap). The route starts and ends
  exactly at the two snapped points. The station node gives the map
  search its name but never moves the click; snap distance is the true
  distance from the click to the snapped point. Start Driving needs both
  ends within 250 m of a standard gauge track; a farther click gives the
  real distance and the limit in the message. Measured on the real map
  data (release binary, `OW_MAP_PICK`): a click at (56.3920, -3.4345) at
  Perth gave snap 240 m with the old vertex snap and 66 m with the new
  one, which is the true distance to the track; a click on the Perth
  station platform to the Stirling platform gives snap 22 m / 3 m,
  53.07 km, 5 stations (Perth, Gleneagles, Dunblane, Bridge of Allan,
  Stirling) and START DRIVING on. A route that runs through tiles beside
  the straight line between the clicks (as Perth to Stirling does at the
  tile corner near 56.25, -3.75) is found by a fallback: after the tiles
  along the line are in, the other tiles of the box around the route are
  fetched until a path exists. Load times with the new snap code: warm
  cache Stirling to Dunblane 0.65 s (rail cache hit 0.44 s), warm Perth
  to Stirling (five tiles) 0.74 s; cold one-tile load 1.02 s when the
  first mirror answered, and 10.6 s on a later run when the first mirror
  said "at capacity" (HTTP 502) and the second mirror took 9.8 s.
- Dead lines never load. One shared filter in `map_data`
  (`rail_feature_is_live` for raw OSM tags, `RailTags::is_live` for a way)
  sits in front of every entry point of OSM rail data: the map rail tiles
  (`fetch::parse_overpass_rail`), the corridor fetch for the world builder
  (`corridor::parse_overpass_corridor`), the map painter, the world
  project (`world::project_features`), junction/turnout detection
  (`junction::detect` and `route_build::build_alignment`) and route
  planning (`graph::plan_route`, through `is_drivable`). A way is dropped
  when `railway` is `abandoned`, `disused`, `dismantled`, `razed`,
  `removed`, `lifted`, `proposed` or `construction`, when it carries
  `abandoned:railway=*`, `disused:railway=*`, `razed:railway=*`,
  `construction:railway=*`, `proposed:railway=*`, `dismantled:railway=*`
  or `removed:railway=*`, or when `abandoned=yes` / `disused=yes` and the
  like is set. Kept: `rail`, `light_rail`, `narrow_gauge`, `preserved`,
  `tram`, `subway`, sidings, loops, yards and depots with a live
  `railway` tag, and tunnels and bridges in use. A node with a dead tag
  (`railway=disused`, `disused:railway=station`, ...) is not a live track
  or station. Features hanging off a dropped way are dropped too: a
  signal, switch, buffer stop, catenary mast or platform within reach of a
  dead line (12 m for rail nodes, 15 m for platforms) and not within the
  same reach of a live track, and a station label within 250 m of a dead
  line with no live track within 250 m. An open station with a live track
  in reach is unchanged. Real counts, from the cached Overpass rail tile
  replies for Stirling, Perth and Luzern (7 tiles, counted with the old
  rule "keep every fetched rail way" and the new rule): 3056 rail ways
  before, 2227 after, 829 dropped (abandoned 127, razed 64, dismantled 4,
  disused 49, plus the key forms abandoned:railway 331, razed:railway 159,
  disused:railway 93, abandoned:railway with razed:railway 2); in the
  Luzern tile 1366 ways became 1262, in the Perth tile 2122 became 1209
  across its four tiles. Station counts stayed the same except one Luzern
  label ("Kriens (Sonnenbergbahn)", the valley halt of a funicular with
  no live track within 1.9 km), which is dropped. The live track is the
  same: Perth to Stirling still plans 53.07 km, 5 stations, snap 22 m /
  3 m, START DRIVING on; Luzern to Emmenbrücke plans 4.91 km, 4 stations,
  snap 11 m / 12 m. Load times with the filter: warm cache Perth to
  Stirling (5 tiles) 0.88 s; Luzern tile cold (1.17 MB, mirror 1) rails
  on the map at 1.53 s, route ready 1.63 s; cold Perth to Stirling 21 s
  on a run where mirror 1 said "at capacity" and mirror 2 timed out.
- Bridges, tunnels, cuttings and embankments come from the tags on the rail
  ways, everywhere (no place names): a way is a bridge when `bridge=yes`,
  `viaduct` or `aqueduct`, or `man_made=bridge`, is set and `layer` is not
  below 0; a tunnel when `tunnel=yes`, `building_passage` or `covered`, or
  `covered=yes`, is set and `layer` is not above 0. `cutting=yes` and
  `embankment=yes` mark cuts and banks. Dead lines with these tags never
  load (shared dead-line filter). `height` or `bridge:height` (metres or
  feet) sets the deck clearance, clamped to 2.5-60 m. The route builder
  (`route_build::apply_structures`) finds the runs of tagged ways under the
  route and sets the rail level straight from end to end across each bridge
  and tunnel (so the line spans the valley or goes under the hill instead
  of following the ground), lifts a bridge to at least its tagged height
  above the lowest ground under the span, and ramps the approach at 2.5%
  into it. A tunnel runs from portal to portal where the hill covers the
  bore (rail + 6.9 m); the open ends of the way are a cutting. The terrain
  (`mesh::terrain_height`) keeps the raw DEM under a bridge and over a
  tunnel (no embankment cone under a bridge, no trench over a tunnel,
  buildings above a tunnel stay where they are) and gives a cutting or an
  embankment steeper side slopes. The chunk builder (`build_structures`)
  adds the geometry: a concrete deck under the rails with parapets, an
  abutment at each end and piers where the span is over 2 m above the
  ground; a dark arched bore (6.6 m high over the rail, walls +-2.9 m)
  with a stone portal ring, reveal and wing walls at each end; no masts
  inside a tunnel. The map paints a dark casing under a rail across a
  bridge and a darker dashed line for a tunnel (`map::dashed_polyline`).
  Real OSM data, Perth to Stirling (53.07 km corridor, 17.23 km Luzern to
  Kussnacht): 42 structures on Perth to Stirling (40 bridges, 2 tunnels:
  Moncrieffe Tunnel 740 m at 2.14-2.88 km and Kippenross Tunnel at
  46.14-46.22 km; the tallest viaduct 7.3 m at 22.44-22.60 km, the
  longest bridge 13.2 m at 46.34-46.42 km over water) and 20 structures on
  Luzern to Kussnacht (bridges up to 14.3 m high and 3 tunnels up to
  1.84 km). Fixture `ow_rail_structures.json` has a bridge, a viaduct, a
  tunnel, a cutting, an embankment, a covered way, an aqueduct, a
  man_made=bridge and a building passage, each in live and dead form, plus
  layer-rule and height-clamp cases. Geometry cost, measured: the
  structure builder adds 1520 triangles for the water bridge and 1400 for
  the viaduct chunk, 2480-3600 for tunnel chunks with portals (of 42k-91k
  triangles in the chunk) and takes 0 ms (under 1 ms) per chunk. Frame
  average in the software renderer (lavapipe, 1280x720, ray tracing off):
  670-850 ms, the same range as chunks without structures; that is the
  software renderer, not the geometry. The corridor cache read limit went
  from 64 MB to 256 MB: a 53 km corridor reply is about 80 MB as plain
  JSON, so the cache hit failed and the game fetched it again. Warm runs:
  Perth to Stirling with the corridor and tiles cached starts shots in
  36-51 s (including software-rendered frames); a cold corridor fetch
  took 13.8 s when mirror 1 answered.
- Luzern to Küssnacht am Rigi (Switzerland, 16.91 km planned with 8
  stations) was built from network data with no manual setup: track,
  ground, buildings on levelled pads, green trees on both sides, a lake
  sheet by the line and flat-roofed town buildings were seen. The first
  chase shot (s 40) sat inside a building beside the track at Luzern; the
  chase view at s 3000 and the lineside view at s 5000 were taken.
- The Paris Nord shed interior and a shaded London view were not shot:
  the Paris Nord to La Plaine corridor planned (4.71 km, 6 stations) but
  the Overpass feature fetch failed with HTTP 504 (gateway timeout), and
  no retry or London run fit in the remaining time.
- The ray tracing pass only reflects the screen scene in coarse tiles on
  the graphics card; the CPU software renderer used for the proof shots
  cannot run it, so the shots show the plain sky reflection.
- Live weather limits: Open-Meteo gives forecast model data on a grid
  (about 11 km), not a station observation. `visibility` is an hourly field,
  not a current field, and Open-Meteo has no `fog` field: fog is worked out
  from visibility and humidity. Rain and snow strength are derived from the
  mm/h and cm/h rates. The snow layer starts from snowfall in the past 24
  hours and the air temperature, then builds while snow falls and melts when
  it is warm; it is remembered only for the current drive, not across
  sessions. Thunder uses the weather code: strike distance, azimuth and
  timing are generated, not detected. The moon uses a low-precision lunar
  model (good to a few degrees); the model year is 2026. Open-Meteo free
  access is for non-commercial use and needs the credit line, which is on
  the map screen, in the content report and in `CREDITS.md`.
- Frame-cost numbers for the weather system were measured on the CPU
  software Vulkan renderer (llvmpipe), not on a graphics card. They show
  the relative cost of the weather changes, not expected frame rates on an
  RX 7600.

## Licence

`linux-trainsim` is released under the Anti-Capitalist Software License
v1.4. See [LICENSE](LICENSE).
