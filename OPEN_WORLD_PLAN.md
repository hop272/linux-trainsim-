# Open World Mode — Implementation Plan

Status: planning only. No code was changed, committed, or pushed.
Baseline read: `hop272/linux-trainsim-` branch `stage-10`, commit `517926ee0891c035c7006709defb30d2c547aa44`.
The working copy is in `linux-trainsim-plan/`. It is a snapshot of that commit. The two active branches `stage-12` (track geometry) and `stage-13` (visuals) were not read or touched.

OpenRails reference source read at `github.com/openrails/openrails`, commit `72d111c` (December 2026). File and class names below are from that source.

Struan's flow for the mode: **main menu → Open World Mode button → map screen → choose start point, end point, and train → Start Driving → the world is built live on the user's computer while driving**. Nothing about the world is pre-made or shipped whole. The game fetches only the map, height, and scenery data needed for the chosen corridor and frees what is behind the train.

This plan does not add hand-made routes or trains. The Open World mode builds its track and scenery from OpenStreetMap and open elevation data at run time. It does not write `.trk`, `.tdb`, `.t`, `.w`, or `.s` files, and it does not put OSM content into `RouteCatalog` or the OpenRails loaders. No OSM, DEM, or downloaded model data is stored in the repository.

---

## 1. Recommendation in one page

| Question | Recommendation |
| --- | --- |
| Main menu and picker | One **Open World Mode** button opens a full-screen map screen. The player picks a start point and an end point on the real map, and picks a train on the same screen. Then they press **Start Driving**. |
| Map view | A small shipped Natural Earth basemap (public domain land, sea, borders) for pan and zoom. OSM rail lines, stations, and the chosen route are drawn over it from locally fetched OSM data. No OSM raster map tiles and no web view. |
| Place and station search | Nominatim (OSM) once per explicit search, cached. The player can also pan and click a point on the map. |
| Route preview | A local rail graph from an on-demand, rail-only OSM fetch. The map shows the line between start and end, about how many km it is, and a clear warning with **Start Driving** disabled when there is no continuous rail path. |
| OSM source | On-demand corridor and tile chunks from the Overpass API, cached on the user's machine. Only the rail data for the chosen route and the scenery chunks ahead of the train are fetched. A local `.osm.pbf` file or an optional Geofabrik regional extract can be used as an offline fallback, but they are not the default. |
| World build | After **Start Driving**, the game builds the route line, ground, and visible tiles on the user's own machine. Only the start tiles are built during loading. Other tiles are fetched and generated about 3.5 km ahead while driving, and freed about 1 km behind. Nothing is shipped pre-built. |
| DEM | Copernicus DEM GLO-30 public, 1°×1° Cloud Optimized GeoTIFF tiles from the AWS open bucket, cached offline. It is global. |
| DEM cleanup | Smooth the rail profile over 150–250 m, reject DSM spikes with a cross-corridor median, and fit grades with a configurable limit. Use the same data for the terrain beside the line. |
| Track | Build a rail graph from OSM ways and shared nodes. Choose one continuous path between the start and end. Smooth and bake that path into a `TrackPath` with a new constructor. Keep the existing physics, camera, HUD, and train code. |
| Junctions | The first version chooses the route through a junction on the map screen before driving. Other branches are background rails, not drivable. Live junction choice comes later, in stage 7. |
| Terrain | 2048 m tiles that follow the OpenRails tile size. 16×16 patches per tile. A small splat material blends grass, farmland, woodland floor, rock/heath, and urban ground. |
| Scenery | Procedural placement from OSM footprints and tags: extruded buildings, platform slabs, road ribbons, water meshes, and trees. Trees use real CC0 tree assets processed into LODs, not cones or spheres. |
| Streaming | A separate `OpenWorldStream` with the same tile lifetime pattern as the OpenRails streamer: fetch and generate ahead, free behind, cache materials and OSM chunks, and prepare tiles on worker threads. |
| Mode separation | A separate `SessionKind::OpenWorld`, a separate map screen, a separate loading state, and separate world setup and streaming systems. `RouteCatalog` and OpenRails loading stay as they are. |
| Trains | Use the five existing CC0 trains first. Add an optional path for licence-checked OpenRails rolling stock. The first external candidate is the CC0 OpenRails SD40-2. Keep third-party models in the user cache unless Struan approves bundling. |
| Test route | Glasgow Central to Paisley Gilmour Street, Scotland, chosen through the map screen. Real passenger railway, about 11–12 km by rail, with stations, junctions, urban scenery, and water crossings. The same flow is then checked on a real line outside Scotland to show that it works anywhere. |
| Crieff | Crieff has had no railway since 1964. OSM has dismantled/disused tracks there. The mode must not turn those into a drivable line by default. |
| Performance target | 60 fps at 1920×1080 on High on Struan's Radeon RX 7600 8 GB; 45 fps or more at 2560×1440 on High. Keep Open World under 2.0 M visible triangles and 6 GB VRAM on High. These are budgets to measure, not measured results. |
| Licence | OpenStreetMap data: ODbL 1.0, © OpenStreetMap contributors. Copernicus DEM: required DLR/Airbus/ESA notice. CC0 assets: optional credit, recorded anyway. No copyrighted tiles, maps, or models. |

---

## 2. What the stage-10 code does now

These are the real files and functions the plan builds on.

- `src/route.rs`
  - `RouteSource` has two cases: `Builtin(&'static str)` and `OpenRails(PathBuf)`.
  - `RouteCatalog::load_track_with` returns a `TrackPath` for one of those two cases.
  - `TrackPath` is the one driving line. It has `length`, `step_len`, `steps: Vec<TrackSample>`, `speed_limits`, `stations`, `switches`, `signals`, `world_anchor`, `world_path`, and `world_origin`.
  - `TrackPath::from_parts_profile` bakes constant-curvature, constant-grade segments into samples about 2 m apart using `advance`.
  - `TrackPath::apply_real_world` moves a baked track onto OpenRails real-world positions. It is only for the `.tdb` path.
  - There is no constructor for an arbitrary smooth polyline, and there is no gauge field. Open World needs both.
- `src/openrails_track.rs`
  - `load_route_track_with` reads `.trk`, `.tsection.dat`, and the `.tdb` graph. `topology::tdb_plan` chooses the running path through junctions.
- `src/main.rs`
  - `start_loading` and `poll_loading` use `PreloadedRoute { route_index, track, scenery, folder, terrain, world_index, sigcfg }`.
  - `prepare_session` resets `TrackPath`, `RouteFolder`, `RouteTerrain`, `RouteWorldIndex`, `RouteSigConfig`, and `SceneryItems`.
  - `OnEnter(AppState::Playing)` runs `prepare_session`, `world::setup_world`, `upscale::setup_upscale`, `train::spawn_train`, `hud::setup_hud`, `cab::setup_cab`, `environment::setup_environment`, `tag_session_entities`, and audio setup.
  - The `Update` chain runs `world::stream_world_window`, `world::stream_world_scenery`, and `world::stream_openrails_world` on every playing frame.
- `src/world.rs`
  - `setup_world` builds track, terrain, scenery, sky, sun, camera, fog, TAA, and ray-traced effects. It chooses the OpenRails streaming path when `RouteFolder` is set and the route has indexed world/terrain tiles.
  - `stream_openrails_world` works in 2048 m tiles. It loads tiles ahead, frees tiles behind, caps scenery, and keeps terrain materials with `retain_terrain_materials`.
  - `WorldStream`, `StreamedTile`, `ShapeCache`, `TerrainMaterialCache`, `WorldTextures`, and `TrackMaterials` are Bevy resources.
- `src/world_build.rs`
  - `spawn_route_window` calls `spawn_track`, and also the procedural station, water tower, barn, poles, signs, lamps, and plants.
  - With `real_terrain = true`, `spawn_route_window` returns after `spawn_track` and does not add the invented stand-ins. Open World must use a track-only path and must never call `spawn_station`, `spawn_plants`, or the OpenRails cone/sphere stand-ins.
  - `spawn_track` uses a fixed standard gauge: rails at ±0.7175 m and a 4.3 m ballast bed.
- `src/world_openrails.rs` and `src/openrails_world.rs`
  - `spawn_route_terrain`, `spawn_terrain_tile`, `spawn_openrails_scenery`, `spawn_scenery_tile`, `spawn_road_tile`, and `spawn_signal_tile` are coupled to OpenRails `.t`, `.w`, `.s`, and route texture files.
  - `TerrainTile`, `TerrainTiles`, `height_at_real`, `real_from_game`, and `game_from_real` are OpenRails-specific. Open World must not fake these files or feed OSM data through those readers.
- `src/menu.rs`, `src/menu_ui.rs`, `src/menu_actions.rs`
  - `MenuScreen` has `Main`, `Settings`, and `Browser`.
  - `build_main` draws the route list, train list, drive mode, start point, and action buttons.
  - `MenuAction` is the one action enum for the menu.
- `src/settings.rs`
  - `AppState` has `Menu`, `Loading`, `Playing`, and `Restarting`.
  - `Settings` is saved as RON and uses `#[serde(default)]`, so new fields do not break old settings files.
  - `Quality` is `Low`, `Medium`, or `High` and already controls FSR, shadows, fog, and ray-traced effects.
- `src/trains.rs`, `src/train_shape.rs`
  - `TrainCatalog` has five code-built CC0 trains.
  - OpenRails trains are added as `TrainInfo` with `VehicleSpec::shape` and `shape_folder`. `spawn_train` and `build_vehicle_shape` draw `.s` shapes and fall back to a box.
- `src/save.rs`
  - `SAVE_VERSION` is 1. `SaveData` stores route name/index, train, position, controls, camera, and time.
- `src/content.rs`
  - `content::info` and `content::problem` fill the pause **Content report** and the log.
- `src/drive.rs`
  - `DriveMode` is `Explore` or `Timetable`. Do not add Open World to `DriveMode`. It is not a driving mode; it is a world type.

There are no existing plan or documentation files beyond `README.md`, `CREDITS.md`, and `AGENTS.md`.

---

## 3. How Open World sits beside OpenRails routes

The key rule is: **OpenRails code paths stay the same when `SessionKind::Routes` is active.**

### 3.1 New mode switch

Add a small resource, not a saved field:

```rust
#[derive(Resource, Default, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    #[default]
    Routes,
    OpenWorld,
}
```

- Set `SessionKind::OpenWorld` only from the map screen when **Start Driving** is pressed and the selection is valid.
- Reset it to `Routes` in `menu::enter_menu`.
- `DriveMode`, `RouteCatalog`, `RouteSource`, and `openrails::load_folder` do not change.
- Map state lives in a separate `OpenWorldMapState` resource: camera centre and zoom, the start and end points, the preview route, and the selected train. The chosen start, end, via, and train become an `OpenWorldSelection` when the player presses **Start Driving**.
- `OpenWorldCatalog` is only a small list of shortcut pins from `assets/openworld/areas.ron` (for example "Demo: Glasgow Central → Paisley Gilmour Street"). It holds names and coordinates, not OSM geometry. The player can still pick any other points on the map.

### 3.2 Main menu and map screen

This is Struan's flow, in order. It replaces the earlier simple area list.

**Main menu.** Add one button labelled **Open World Mode** to `src/menu_ui.rs::build_main`, beside **START DRIVING**, **RESUME**, Settings, and Quit. The route browser, route list, and OpenRails routes are not changed. Add `MenuScreen::OpenWorldMap` and a new `src/menu_openworld.rs` for the map screen, so `menu_ui.rs` stays small.

**Map screen.** A full-screen Bevy UI screen with the map on the left and a selection panel on the right:

- Top bar: title "Open World Mode". A **Back** button returns to the main menu. The ODbL and Copernicus credit lines are shown here.
- Map viewport: a pan and zoom map (drag to pan, mouse wheel or +/− buttons to zoom, scale bar, north arrow). The background is a small public-domain Natural Earth basemap: land, sea, lakes, and country borders. It is static map artwork, not world geometry and not OSM raster tiles.
- OSM overlay: at a usable zoom, draw railway lines, stations, and station names from OSM data fetched for the visible area. Cache this per view. Draw the chosen route as a thick highlight, with start A and end B pins. Draw search results as markers.
- Search field with a **Search** button. It searches place and station names through Nominatim (OSM) only when the player presses Search or Enter, not on every key press. Results appear as a list; choosing one pans the map there and shows a pin. Cached results appear offline. If search is offline, the player can still pan and click.
- **Set start** and **Set end** buttons. The active button puts the map into pick mode; the next click on the map sets that point. The click snaps to the nearest railway station or rail line and shows the snap distance. A player can also use the selected search result, swap start and end, or clear either point.
- Route preview: when both points are set, the game fetches rail-only OSM data for the box that contains the straight line between them plus a margin (for example 15 km; split into chunks for long routes), builds the same `RailGraph` used for driving, and finds the path. If no path is found, it expands the box once before warning, in case the real line takes a wide detour. It shows the highlighted route, the route length in km, the station count, and any warnings. The game computes this locally; no server computes routes.
- Warning box: clear text when there is no rail near a point, no continuous rail path between the points, only non-standard gauge, or a snapped point is far from the railway. Start Driving stays disabled until a valid standard-gauge path exists. Never draw a made-up connector or a straight line over land.
- Train selector: a compact list from `TrainCatalog`, using the existing train names and `Settings::selected_train`. It is on this same screen, before driving. If the saved train is not available (for example an OpenRails train folder is missing), select the first available built-in train and say so. Do not call `ensure_route_train`.
- **Start Driving** button: enabled only when a start point, end point, valid route, and train are all ready. Under it: "The world is built on this computer while you drive. Data is fetched only for this route and saved in the local cache."
- Shortcut row: optional demo pins from `OpenWorldCatalog`, for example "Glasgow Central → Paisley Gilmour Street". A shortcut only pans the map and sets the two pins; it does not skip the map flow.

**Map drawing.** Draw the map into a Bevy UI image texture (for example 1280×800 internal pixels) with a small CPU map painter in `src/openworld/map.rs`, and update it only after pan, zoom, data load, or selection changes. A 2D camera is an acceptable alternative if it fits the existing menu code better. Do not add a web view or a new UI library. Map pan and zoom use Web Mercator; clicks give `lat/lon`, which the route code then converts to local metres. The screen shows a small hint when rail data is loading and a clear error when the network or cache has no data.

**Choices kept out of the map screen.** Save/resume, cache management, offline route packs, live junction switching, and third-party train folders come later. The map screen has only the parts needed to pick start, end, train, and drive.

**Credits.** Show "Map data © OpenStreetMap contributors, ODbL 1.0" and the short Copernicus DEM notice on the map screen, in the pause Content report's Open World section, and in `CREDITS.md`.

### 3.3 Loading and session preparation

Do not force Open World data into `PreloadedRoute`. Its fields are OpenRails fields, and its loader thread is tied to `RouteCatalog`.

When **Start Driving** is pressed, the map screen passes an `OpenWorldRequest` that carries the `OpenWorldSelection` (start, end, names, via, train, route id) to a separate loading path:

- New `AppState::OpenWorldLoading`.
- New `PreloadedOpenWorld { route: OpenWorldRouteData }` resource.
- New `OpenWorldLoadingTask` with the same `mpsc` channel and progress pattern as `LoadingTask`, in `src/openworld/load.rs`.
- `OnEnter(AppState::OpenWorldLoading)` calls `openworld::load::begin(request)`.
- `Update` while in `OpenWorldLoading` calls `openworld::load::poll`.
- On success, store `PreloadedOpenWorld` and set `AppState::Playing`.
- On failure, log the reason, write `content::problem("Open World", ...)`, and return to `MenuScreen::OpenWorldMap` with the selection and a visible error line. Do not enter a broken empty session.

Loading does only the work needed before driving:

1. Fetch or read the rail corridor data for the chosen path and build the final `TrackPath` (alignment, stations, speed limits, spans).
2. Fetch or read the Copernicus DEM source tiles that intersect the route, and compute the rail heights.
3. Build and spawn the tiles around the start point (start area only), then enter the cab.

All other tiles and scenery chunks are fetched and built while driving (section 4 and section 6.8). The loading screen says which short step is running, for example "Fetching rail data", "Fetching height tile 1 of 2", or "Building tiles near the start". A **Cancel** button returns to the map with the selection kept. If the route was driven before, cached data makes these steps short and can work offline.

In `main.rs::main`:

- Add `mod openworld;` and `mod world_openworld;`.
- Initialise `SessionKind`, `OpenWorldMapState`, `OpenWorldSelection`, `OpenWorldLoadingTask`, `PreloadedOpenWorldSlot`, and the Open World streaming resources.
- On `OnEnter(AppState::Playing)`, run existing `prepare_session` only when `SessionKind::Routes`. Run new `prepare_openworld_session` only when `SessionKind::OpenWorld`.
- Shared systems still run in both: `train::spawn_train`, `hud::setup_hud`, `cab::setup_cab`, `environment::setup_environment`, `audio::setup_audio`, `graphics::setup_effects`, `tag_session_entities`, `handle_driving_input`, `drive_train`, camera, audio, environment, HUD, and save clock.
- Add run conditions so the three existing world streams (`stream_world_window`, `stream_world_scenery`, `stream_openrails_world`) run only for `SessionKind::Routes`.
- Add one new system, `world_openworld::stream_openworld`, for `SessionKind::OpenWorld`.

`prepare_openworld_session` must:

- Put the generated `TrackPath` into `TrackPath`.
- Set `RouteFolder(None)`, `RouteTerrain(None)`, `SceneryItems::default()`, `RouteWorldIndex::default()`, and `RouteSigConfig(None)`. This makes any accidental OpenRails fallback impossible.
- Reset `WorldWindow`, `WorldStream`, and `SceneryWindow` to empty/not built.
- Build the selected `TrainState` exactly as `prepare_session` does for a new run, and apply `drive::apply_explore_start` using the saved start fraction and direction.
- Keep `selected_train` and `Quality` unchanged.

On `cleanup_session`, Open World entities are removed like other session entities if every open-world root carries `SessionEntity`. Add `OpenWorldRoot`/`OpenWorldTile` markers for targeted despawn and tests.

### 3.4 Shared look, separate world

The current `world::setup_world` builds the sun, sky, fog, camera, TAA, contact shadows, SSAO, and SSR in one long function. To keep Open World visually identical to the rest of the game, extract the camera/sun/sky/fog/TAA/RT block into a shared helper, for example `world::setup_atmosphere` or `world_openworld::setup_atmosphere`, called by both `setup_world` and `setup_open_world`.

This extraction must be a pure move first:

- Same constants, same systems, same order, same `Quality` mapping.
- Before and after screenshots of the built-in routes and `assets/openrails/SampleLine` must match.
- If the team wants zero changes to `world.rs`, the fallback is to copy the block into `world_openworld.rs`. This is worse for visual drift and should be avoided unless extraction causes a regression.

Open World setup must insert the resources that shared systems expect, even if some are empty:

- `WorldTextures` (from `graphics::make_textures(&mut images, quality)`).
- `NightLamp` (a simple material if no route lamp heads exist).
- `TrackMaterials` (the material handles used by the open-world track).
- `SignalMaterials` (from `signals::signal_materials`).
- `WorldWindow` and `SceneryWindow` with `built: false` so no route streamer can run.

The Open World track reuses the current track mesh builder. In stage-10 that is `world_build.rs::spawn_track`, which is reached through `spawn_route_window(..., real_terrain = true)`. After stage-12 lands, use the track mesh builder that stage-12 provides. Do not fork a second rail mesh builder. Open World's own streamer decides which `s` range to draw and calls that builder.

### 3.5 No fake OpenRails content

- Do not generate `.trk`, `.tdb`, `.t`, `.w`, `.s`, `.ace`, or `tsection.dat`.
- Do not pass OSM data to `openrails::load_world_tile`, `load_terrain_tiles`, `spawn_scenery_tile`, or `spawn_terrain_tile`.
- Do not put OSM routes in `RouteCatalog` or mark them `[OpenRails]`.
- Do not change `openrails::load_folder`, `route_info`, `scan_routes`, `load_route_track_with`, or `tdb_plan`.
- Do not change OpenRails scenery fallbacks, terrain shaders, or route sky.

---

## 4. Open world data source, format, and offline cache

### 4.1 Data layers: what is fetched, when, and where it is kept

Nothing about the world is pre-built or shipped whole. The repository ships code, small shortcut presets, the map basemap artwork, and processed reusable textures and tree assets. All route data and world geometry exist only on the user's machine, for the chosen route, and can be deleted.

| Layer | When it is fetched or built | Scope | Where it lives |
| --- | --- | --- | --- |
| Map basemap | Shipped with the game | Land, sea, borders for the whole world, at low detail. Not world geometry. | `assets/openworld/basemap.bin` |
| Search results | On an explicit search | A few place or station results. | `openworld/map/search/` |
| Rail map overlay and route preview | When the map is zoomed in, and when both start and end are set | Rail, stations, and place labels only, for the visible area or between the two points. | `openworld/map/rail/` |
| Track corridor data | After **Start Driving**, during loading | Rail, stations, platforms, gauge, speed, bridge/tunnel tags for the selected path corridor. | `openworld/routes/<route-id>/track/` |
| DEM source tiles | After **Start Driving**, during loading | Only the 1°×1° Copernicus tiles that touch the route, usually one to four. | `openworld/dem/` |
| Height tiles | During loading for the start area, then while driving | One 8 m height grid per 2048 m tile, computed from cached DEM. | `openworld/routes/<route-id>/heights/` |
| Scenery chunks | While driving, about 3.5 km ahead | One OSM bbox query per 2048 m tile plus a 200 m margin: buildings, land use, water, roads, woods, trees. | `openworld/routes/<route-id>/chunks/` |
| Visible meshes | While driving and at loading | Terrain, track, water, roads, buildings, trees, and structures for tiles near the train. | Memory only; freed behind the train. |
| Textures and tree models | Shipped processed assets, or a user cache for third-party trains | CC0 PBR textures and three tree LODs. | `assets/openworld/` |

"On demand" means per route and per 2048 m tile, not a whole region or the whole world. The full rail alignment (samples about 2 m apart) is known at **Start Driving**, because the physics, HUD, next station, and route length need it. The visible world (terrain meshes, track meshes, water, roads, buildings, trees, and scenery) is built per tile just before the train reaches it and freed behind it.

The corridor is narrow. Scenery and buildings use data within 700 m of the track, matching `SCENERY_LATERAL_M`. Land use, water, and terrain use data within 3 km, enough for the 2100 m terrain radius and the 3.2 km High fog.

### 4.2 OSM source, search, and network rules

**Primary OSM source: on-demand Overpass queries.** The game asks the Overpass API for only the features in a small area, at the time they are needed. It does not download a whole country or region unless the player asks for an offline fallback.

- Use `out geom` JSON so ways and relations carry their coordinates. No node lookup pass is needed. Parse with `serde_json` (MIT OR Apache-2.0) and the existing `serde` stack.
- Two query shapes:
  - Rail preview: `railway=rail|light_rail`, `railway=station|halt`, platforms, and selected place labels in the visible map box or a box between start and end. This is light enough for map use.
  - Scenery chunk: buildings, land use, natural, water, waterways, roads, woods, and trees in one 2048 m tile plus a 200 m margin. Rail and stations come from the corridor data; the chunk may include rail only for background lines.
- Send one request at a time, with a short queue. Use POST with a timeout (60 s), a clear User-Agent that names the game and version, and an Accept header for JSON. Do not send overlapping requests or retry storms.
- On HTTP 429, 504, or timeout, wait (exponential backoff, for example 5 s, 15 s, 45 s) and show "Waiting for map data" in the HUD. Keep driving on already built ground; fill the chunk when it arrives. Never block the render thread.
- Skip an OSM chunk query when its tile is entirely open sea on the basemap (no land and no rail). Coastal tiles still query normally.
- Cache every response with its bbox, query version, request time, and the `osm3s.timestamp_osm_base` data date. Reuse it for the same route and for the map. A user can refresh data in the cache screen (stage 7).
- Overpass is a shared community service with fair-use limits. The game must keep queries small, one at a time, and cached. The plan does not depend on running our own Overpass server. Heavy or offline users can use a local `.osm.pbf` file (below).
- No automatic Overpass, Nominatim, or internet call is made by `cargo test`.

**Map search: Nominatim (OSM).** Search place and station names only when the player presses **Search** or Enter.

- Request `https://nominatim.openstreetmap.org/search` with a small `limit` (8), JSON output, and the visible map box as a view hint. Show results with name, type, and region.
- Follow the Nominatim usage policy: one request per second at most, no per-keystroke autocomplete, a clear User-Agent with the game name and version, and no bulk use. Cache results for the map area so repeated searches do not call the service again.
- Show "Search by OpenStreetMap Nominatim. Data © OpenStreetMap contributors, ODbL 1.0" near the search box or in the credits. If search fails, show the error and let the player pan and click.

**Optional offline fallback: local or regional PBF.**

- The player can choose a local `.osm.pbf` file in stage 7 (for example a Geofabrik extract they downloaded themselves). It uses the same parser and feature types as the Overpass path, read with the Rust `osmpbf` crate (MIT OR Apache-2.0).
- An optional "Download region file" action can fetch a Geofabrik regional extract with the URL, size, licence, and progress shown before download. Scotland is about 316 MB; larger regions can be much bigger. Save the URL, time, `Last-Modified`, OSM data timestamp, MD5 if present, and ODbL notice in `meta.ron`.
- This option is for offline use or when Overpass is unavailable. It is not the default and does not replace the corridor-only flow.
- Before adding it, the map data for the corridor can be extracted from the PBF only for the chosen route and cached in the same chunk layout.

**Source date and licence in the data.** Every fetched piece records its source URL or service, fetch time, and OSM data timestamp when the service gives one. `meta.ron` for a route lists the ODbL notice and the dates of all pieces. If a route cache is copied to another machine, that notice goes with it.

**Overpass query limits.** One scenery chunk has a bbox of about 2.4 km × 2.4 km at most. A map rail preview is split into chunks if the visible span is above about 2° or the straight line between start and end is above about 60 km. If the player picks points very far apart, the preview fetches only rail chunks along the straight corridor and shows progress. It refuses no real route merely because it is long; it warns that the first fetch will take time.

### 4.3 Map view sources

- **Background:** Natural Earth 1:50m land, lakes, and country boundaries, from naturalearthdata.com. Natural Earth is public domain. Convert a small subset to a compact binary asset at build time with a script such as `tools/openworld/build_basemap.py`. Keep the source note in `CREDITS.md`. This is the only map material shipped with the game. It is not terrain, track, or scenery.
- **Rail and stations:** draw from the OSM preview data already fetched for the visible area (section 4.2). At low zoom, show only the basemap and a hint to zoom in. At higher zoom, show rail lines, stations, place labels, the highlighted route, and start/end pins.
- **Do not use** OpenStreetMap's standard raster tile servers or any other tile service in the game. Their tile policies do not fit an offline-capable desktop game. No copyrighted maps, satellite images, or street imagery are used.
- **Attribution:** "Map data © OpenStreetMap contributors, ODbL 1.0" and "Search by OpenStreetMap Nominatim" where search is offered. Natural Earth is credited as map background in `CREDITS.md`.

### 4.4 Cache location, layout, and lifetime

Never write downloaded data under the repository. Use the XDG data directory, with an environment override for tests:

```text
~/.local/share/linux-trainsim/openworld/
  map/
    search/<query-hash>.json           # Nominatim result, with data date
    rail/<bbox-hash>.json              # Overpass rail preview for a map box
  routes/
    <route-id>/                        # hash of start, end, via, and route version
      meta.ron                         # start/end, origin, source dates, ODbL notice, diagnostics
      track/<chunk>.json               # rail corridor chunks (Overpass or extracted from PBF)
      chunks/<tx>_<tz>.json            # one scenery chunk per 2048 m tile
      heights/<tx>_<tz>.r32            # height grid for one terrain tile
  dem/
    Copernicus_DSM_COG_10_N55_00_W005_00_DEM/
      Copernicus_DSM_COG_10_N55_00_W005_00_DEM.tif
      meta.ron
  offline/
    <region>.osm.pbf                   # only if the player downloads a region pack
    <region>.osm.ron                   # URL, dates, hash, ODbL notice
  trains/<pack>/                       # stage 8: licence-checked third-party trains only
```

- Use `Settings::config_dir` for settings and saves, but use `XDG_DATA_HOME` (fallback `~/.local/share`) for map data. Add `LINUX_TRAINSIM_OPENWORLD_DIR` so tests and manual demos can use a temporary folder.
- `<route-id>` is a stable hash of rounded start and end coordinates, the via choice, and `ROUTE_CACHE_VERSION`. Changing start, end, or via makes a different route and cache. Two routes that share a tile can reuse the same `dem/` source tiles, but keep per-route chunks so each route folder can be deleted on its own.
- Every fetched chunk keeps its raw Overpass/OSM JSON or PBF slice. Generated geometry is not stored on disk unless profiling shows a load problem; start with raw data plus in-memory tile builds.
- The cache is derived data under ODbL. `meta.ron` must include the ODbL notice and the source dates. Cache files must not be committed. If a route cache is exported or shared, the ODbL notice and source dates must go with it.
- A **Clear route cache** action removes only the chosen route folder. A **Clear map cache** action removes `map/`. DEM source tiles and offline region files are removed separately so one tile download is not lost by accident. Cache size is shown before delete.
- Cache writes are atomic: write a temp file in the same folder, then rename. A cancelled or failed fetch leaves no half file.

### 4.5 Fetch schedule, target times, and failures

**During map use:**

- Search: one Nominatim request on Search, cached.
- Rail overlay: fetch the visible box when zoom is close enough, then cache. Cache hits redraw at once.
- Route preview: fetch rail chunks along the straight box between start and end, then cache by view. For the 12 km Glasgow demo this is one small rail query, usually under 2 s on a responsive service. The preview length should be within about 1% of the final aligned length; the loading screen shows the final length from the computed track.

**During loading after Start Driving:**

- Rail corridor: one to a few rail-only Overpass chunks along the selected path; usually under 5 s if not cached. This builds the `TrackPath`.
- DEM: fetch missing 1° source tiles that touch the route. Download one at a time with progress. A warm cache takes no network time. On a cold cache, a 40 MB tile can take some seconds; show it plainly.
- Start tiles: compute and spawn the 2048 m tiles that contain the start point and the next tile ahead. These need DEM heights and the track path only; scenery comes in stage 3 and later.
- Target: warm cache from **Start Driving** to driving under 10 s on Struan's desktop. Cold cache depends on network speed. Log each step's time in the Content report.

**While driving:**

- The streamer plans tiles from 3.5 km ahead to 1 km behind. It asks the fetch queue for any missing scenery chunk for those tiles.
- Fetch queue: at most one Overpass request at a time, at most two scenery chunks prefetched beyond the nearest missing tile. Priority is the closest tile ahead of the train, then the next ones.
- A worker thread parses a chunk and builds its tile when the data is ready. If the chunk is not ready when the tile is first needed, the tile draws terrain, track, and water/land cover from the corridor data and already cached layers, with a small "Loading map data" note. The game never blocks the frame and never draws invented buildings or trees. When the chunk arrives, the tile is rebuilt.
- A tile leaving the behind window is despawned. Its raw OSM chunk and height grid stay on disk (for replay and reuse), while meshes, textures, and materials not used by loaded tiles are dropped from memory.
- A chunk that fails after retries is marked in the route metadata and shown in the Content report. It can be retried in stage 7; the game does not substitute fake content.

**Sizes.** For the 12 km demo, a driven urban corridor is expected to need roughly 20–30 scenery chunks and 5–10 terrain tiles at once, with the whole route cache likely tens to a few hundred MB including DEM source tiles. Measure the actual size and show it in the cache screen. Do not claim exact sizes before measuring.

### 4.6 Shortcut pins and Crieff

`assets/openworld/areas.ron` contains only shortcut pins for the map screen, for example:

```text
pins: [
  (
    id: "glasgow_central_paisley",
    name: "Glasgow Central – Paisley Gilmour Street",
    start: (55.8583132, -4.2584361),
    end: (55.8473867, -4.4242818),
    start_name: "Glasgow Central",
    end_name: "Paisley Gilmour Street",
    description: "Real passenger line. Generated from OpenStreetMap; no route file is stored.",
  ),
]
```

A shortcut only pans the map and puts the start and end pins on the two coordinates. It still goes through the same preview, train choice, and Start Driving flow. Crieff is not a drivable shortcut while there is no real railway there. A later "dismantled lines" feature would need a different name and a clear label; it must not look like a current railway generated from OSM `railway=rail`.

---

## 5. Turning OSM railway ways into drivable track

### 5.1 OSM tags

Include in the rail graph:

| OSM tags | Treatment |
| --- | --- |
| `railway=rail` | Main source for drivable track. |
| `railway=light_rail` | Allowed only if it connects to the chosen path and the gauge check passes. Include as background otherwise. |
| `service=main`, `branch`, absent, `spur`, `siding`, `yard` | Main/branch are preferred. Spur/siding/yard are lower priority and are not chosen for the headline path unless the start/end is on them. |
| `usage=main`, `branch` | Path preference weight. `main` wins if two paths are otherwise similar. |
| `railway=abandoned`, `disused`, `dismantled`, `razed`, `proposed`, `construction` | Never drivable. May be ignored completely in early stages. |
| `railway=tram`, `subway`, `monorail`, `miniature`, `narrow_gauge` | Not drivable in the standard-gauge version. Keep `narrow_gauge` only if `gauge` is present and within the supported rail vehicle range; otherwise show it in diagnostics. |
| `gauge=1435` (millimetres) | Track gauge. If missing, assume 1435 mm and record "gauge assumed" in the report. Multiple values: take the first and warn. |
| `tracks=2` (or more) on one way | The way is the centre between parallel tracks. Split it into virtual centre lines at ±(track spacing / 2). Use 3.4 m spacing for standard gauge unless surveyed data says more. Do not route a train down the middle of both tracks. |
| `maxspeed=60 mph` or `maxspeed=80` | Speed limit. OSM unit suffix `mph` converts to km/h; a bare number is km/h. Missing means a conservative 80 km/h and a report entry "speed assumed". |
| `bridge=yes`, `tunnel=yes`, `layer=*` | Track spans and terrain rules. See section 5.6. |
| `electrified=contact_line`, `rail`, `yes`, `no` | Stored for overhead line visuals in stage 6. Do not infer voltage for physics. |
| `name`, `ref`, `operator` | Display metadata only. Do not copy long names into geometry. |

Relations:

- Keep route relations only as metadata names if needed. Do not require a route relation. Many valid OSM rail lines have no relation.
- Assemble multipolygon relations for land use, water, woods, and buildings. Use `geo` (MIT OR Apache-2.0) and `earcutr` (ISC) for polygon handling.

### 5.2 Build the rail graph

New module `src/openworld/graph.rs` with `RailGraph`, `RailEdge`, `RailNode`, `RailTags`, and `RailRoute`.

Do not overload `topology::TrackGraph`; it is built around OpenRails `.tdb` pins and directions.

The same graph code serves the map preview (from rail-only Overpass data) and the final route (from the track corridor data). Input is a list of OSM ways with ordered coordinates and tags, from Overpass `out geom` or from a local PBF. The preview and the final route therefore agree on connectivity, snap rules, gauge, and path choice.

Steps:

1. Read each rail way's ordered node list.
2. Turn each way into edges. Split at every node shared by more than one rail way or with a degree other than two. Collapse degree-two nodes for routing; keep their geometry.
3. Nodes at a junction must share the same OSM node ID. If two end points are within a small snap radius (1.5 m, configurable, logged), snap them and count a "gap snapped". Never snap across different `layer` values by default, and never snap two parallel tracks that are more than 2.5 m apart.
4. Keep edge tags: `usage`, `service`, `maxspeed`, `gauge`, `tracks`, `bridge`, `tunnel`, `layer`, `electrified`, osm way id.
5. Keep parallel edges between the same nodes. Do not merge them into one; one is a different track.

If the graph has gaps or missing junctions, report them. Never invent a connection that OSM does not have. A gap that blocks the requested path is a clear error: "No connected rail path between X and Y; found N components."

### 5.3 Choose the drivable path

Use `petgraph` (MIT OR Apache-2.0) for the graph and a shortest-path search.

- Find the nearest graph nodes to the chosen start and end. In the map preview, snap within 2 km of a station/halt first, then within 500 m of a rail node, and always show the snap distance in metres. At **Start Driving**, the same points must snap within 250 m of a station/halt or 80 m of a rail node; if not, return to the map with "the start/end point is too far from the railway". A start or end point can also be set from a search result that is a station.
- Allow `rail` and, where connected, `light_rail`. Allow gauge within ±15 mm of 1435 mm for v1.
- Edge cost = length × service weight × speed weight + turn penalty. Service weight: `main`/absent = 1; `branch` = 1.1; `spur`/`siding` = 3; `yard` = 6. Speed weight is 1 for maxspeed ≥ 60 km/h, up to 1.5 below that.
- Prefer the straight-through path at a junction over a sharp branch. If two reasonable paths exist (for example a loop versus the main line), list both in the map panel and let the player pick "via". Stage 1 shows the best route; stage 6 adds the alternative list. This is the junction choice before driving.
- The resulting path is one ordered list of edge pieces from start to end. Reverse edges as needed.
- Map preview warnings use the same result: "No railway near the start point", "No railway near the end point", "No continuous rail path between these points in the current OSM data", "Only a non-standard-gauge line was found", or "The points are far from the railway; click closer to a station". The route is never drawn as a straight line over land when the graph has no path.
- Preview length is the summed graph edge length after the same light smoothing, in km. It is shown as "about N km" on the map; the loading screen shows the final aligned length.

Important limit: the current train physics uses one `TrackPath` and one `s_front`. The first Open World version therefore drives one path. Other tracks and branches in the graph are drawn as background rails only. Do not imply that a background rail is drivable.

### 5.4 Geometry smoothing and curvature

New module `src/openworld/alignment.rs`.

Input: selected graph path with WGS84 points and edge tags.

Processing:

1. Project to local metres in `f64`: origin at the corridor midpoint, x east, z north. Use a proper local tangent-plane scale (about 111,320 m per degree longitude × cos(lat0), and 110,540–111,700 m per degree latitude). Use `f64` until the final `f32` bake.
2. Resample every edge at about 5 m spacing by arc length. Do not resample across a junction or tunnel/bridge boundary in a way that cuts the corner.
3. Smooth only inside an edge, with the edge endpoints fixed. Use a centripetal Catmull–Rom or a small moving cubic fit. Limit the maximum movement from the raw OSM centreline:
   - 0.3 m inside station areas and through junctions,
   - 1.0 m on open line,
   - 0 m at bridge/tunnel portals and at path endpoints.
   Keep original points for points with sharp turns; smoothing must not flatten a real curve.
4. Compute heading for each output point: `atan2(dx, dz)`, the same convention as `TrackSample.heading` (+Z toward +X is positive).
5. Compute signed curvature over a window (for example 20–40 m) and assign to each 2 m `TrackSample`. Clamp only for reporting; do not silently change the alignment. A curve tighter than 60 m radius on standard gauge is flagged in the report.
6. If a loop or sharp V is present, reject it if the smoothed path crosses itself or doubles back more than 25 m within 30 m of arc length. Report the OSM way IDs.

### 5.5 New `TrackPath` constructor

Add a new constructor in `src/route.rs` and keep existing ones unchanged:

```rust
pub struct AlignmentOptions {
    pub default_limit_kmh: f32,
    pub gauge_m: f32,
    pub max_grade_percent: f32,
    pub stations: Vec<Station>,
    pub speed_limits: Vec<SpeedLimit>,
}

impl TrackPath {
    pub fn from_alignment(
        name: String,
        description: String,
        // local x/z in metres, top-of-rail y in metres, plus feature flags
        samples: &[AlignmentSample],
        options: AlignmentOptions,
    ) -> Result<Self, String>;
}
```

`AlignmentSample` (or an internal type) has local `[x, y, z]`, optional `bridge`/`tunnel` edge ID, and source way ID.

The constructor must:

- Produce `steps` at about 2 m spacing, with `step_len = length / sample_count`, matching `from_parts_profile`.
- Fill `position` with `x`, rail-top `y`, and `z`; `heading`; `grade_percent`; and `curvature`.
- Fill `length`, `speed_limits`, `stations`, and `segment_ends`/`segment_names`. Segment names can be "OSM alignment" or bridge/tunnel/landmark names for debugging.
- Set `switches`, `signals`, `trains_ahead`, `world_anchor`, and `world_path` to empty/default. Set `world_origin = [0.0, 0.0]`. Open World keeps its own geo-reference in `OpenWorldRouteData`, not in OpenRails fields.
- Validate finite values, positive length, grade within the configured bound, and at least one speed limit starting at 0 m.
- Have tests that `sample(0)`, `sample(length)`, `sample` either side of every `step_len`, and `nearest_s` work with a real train.

Add a `gauge_m` field to `TrackPath` with default 1.435:

- `from_ron_with`, `from_parts_profile`, and `apply_real_world` set it to 1.435 unless explicitly set. This preserves all OpenRails and built-in behaviour.
- `world_build.rs::spawn_track` reads `track.gauge_m` for rail offsets (`gauge / 2`) and scales the ballast width (about `gauge + 2.9 m`, clamped). Do not change the standard-gauge output.
- Open World v1 only accepts standard gauge for driving. Narrow-gauge tracks may be drawn as background if they are in view, but no train is placed on them.

### 5.6 Gradients and vertical profile from DEM

OSM has little useful height data. Use Copernicus DEM GLO-30 as the default source (section 6.1).

New module `src/openworld/vertical.rs`.

1. For each path sample, look up DEM height at the real `lat/lon` of the rail centre. Sample a short cross-section (±15 m perpendicular) and take the median, so a building, tree, or bridge on the 30 m cell does not create a spike.
2. Smooth the raw profile over 150–250 m, with endpoints fixed. Do not average over a tunnel portal or bridge abutment in a way that moves the deck relative to the ground.
3. Fit a grade profile with a limit:
   - default 4.0% for standard-gauge main/branch lines in v1,
   - configurable `max_grade_percent`,
   - if the smoothed DEM still needs more than the limit, clamp the rail profile to the limit and report "clipped N m over M km". Do not hide it.
4. For bridges, hold the deck at the abutment profile over the span. For tunnels, fit a straight or constant-grade line between the two portal heights. This is a reasonable game approximation, not a survey.
5. Compute `grade_percent` per 2 m sample from the final vertical profile; fill `TrackSample.grade_percent`. The existing `drive_train` already uses `track.sample(...).grade_percent`, so no physics change is needed.

The report shows raw DEM min/max, final rail min/max, maximum grade, clipped length, and the DEM source date. This tells Struan when the route is an approximation.

### 5.7 Stations, platforms, speed limits, and signals

- `railway=station` and `railway=halt` nodes or areas: map name and position to the nearest track `s`. Populate `TrackPath.stations` with `Station { name, at_m }`. Do not create stations that OSM does not have.
- `railway=platform`, `public_transport=platform`, `railway=platform_edge`: polygons or lines near a station. Project each vertex onto the nearest track sample, take the arc range and lateral side, and build a platform slab at about 0.55 m above rail top. Respect mapped length and width; cap extreme outliers (for example > 500 m) and report them.
- Station buildings come only from OSM `building=*` footprints (section 6.5). If no building footprint exists, do not add a made-up station house.
- Speed limits: use `maxspeed` along edges where present, converting mph to km/h. At tag changes, add a `SpeedLimit` at the matching `s`. Missing maxspeed: use 80 km/h with a report entry. The HUD then shows the same limit zones as other routes, with "assumed" in the content report.
- Signals: OSM `railway=signal` is sparse and has no common safe mapping to OpenRails signal aspects. Do not claim real signalling. Stage 6 may add optional visual signal posts from OSM signal nodes, and stage 7 may add clearly labelled game block signals every 1.5–2 km. They must be labelled "game block signals, not from OSM" in the report. The default Open World demo can run with no signals; the HUD still works.

### 5.8 Bridges and tunnels

Add track spans to `TrackPath` or `OpenWorldRouteData`:

```rust
pub struct TrackSpan {
    pub s0: f32,
    pub s1: f32,
    pub kind: SpanKind, // Bridge { height_m, deck_width_m } | Tunnel
    pub source_way: u64,
}
```

`TrackPath` only needs the spans for rendering/terrain rules. Physics stays on the rail-top profile.

- **Bridge (`bridge=yes` or `bridge=viaduct`):**
  - Deck mesh under the track, parapets on both sides, abutments at `s0` and `s1`, and simple piers for long spans (spacing about 20–35 m, from span length and `layer`/height estimate).
  - Terrain under the span is left at natural ground height, not cut to the rail. The corridor cut/fill blend stops at the abutments and resumes after `s1`.
  - If the bridge is over water, keep the water surface below the deck and do not draw ballast through the water.
  - Bridge look: simple stone or steel girder modules with CC0 masonry/steel PBR materials. This is home-built modular geometry, so keep it modest and readable rather than inventing ornate bridges.
- **Tunnel (`tunnel=yes` or `tunnel=building_passage` on rail):**
  - Portals at the ends, a lining tube inside the span, and natural terrain over the tunnel (no corridor cut).
  - The tube is dark inside; the train headlight and cab light from `environment` already exist. The sky/fog still applies outside, but the tunnel mesh blocks the open sky.
  - If OSM has `layer` differences at a portal, use the boundary of the tunnel way as the portal position. Do not guess extra tunnel length.
- **Layers:** honor `layer` to decide which crossing is above. Do not create a terrain hole for a bridge that is clearly drawn on a different level unless the vertical separation is known enough to show it.

These are stage 6 features. Stages 2–5 can treat bridge/tunnel segments as normal track on the terrain; the report must state how many spans were simplified in those stages.

---

## 6. Terrain and scenery from open data

### 6.1 DEM source: Copernicus DEM GLO-30

Use Copernicus DEM GLO-30 public as the global default.

- AWS open data: `https://copernicus-dem-30m.s3.amazonaws.com/<tile>/<tile>.tif`.
- Tile name pattern: `Copernicus_DSM_COG_10_N55_00_W005_00_DEM` for the 1°×1° tile whose south-west corner is 55°N, 5°W.
- Each tile is about 40 MB. A corridor may need one to four tiles, cached offline.
- Format: Cloud Optimized GeoTIFF, EPSG:4326, height in metres.
- Licence: free and open Copernicus DEM licence. Required notice is in section 8.2.

Use a pure-Rust GeoTIFF reader (for example the `geotiff` crate, or `tiff` plus the GeoTIFF geotags; both are MIT/Apache-2.0 family; confirm the exact crate licence and Rust version before adding). Do not add a GDAL system dependency for the game.

New module `src/openworld/dem.rs`:

- `DemSource` downloads the missing 1° tiles that touch the chosen route to the cache with progress. It never downloads tiles outside the route corridor. When a tile is already cached, no network call is made.
- `DemSampler` reads a 1° tile and returns bilinear height at `lat/lon`.
- When a terrain tile is first needed, resample DEM to 8 m posts for that 2048 m local tile and write `routes/<route-id>/heights/<tx>_<tz>.r32` with a RON sidecar (origin, tile index, posts, min/max). 8 m posts × 257×257 vertices is about 264 KB per tile before compression.
- Use 30 m source data; 8 m is an interpolation grid, not extra survey detail. Do not describe it as 8 m accuracy.

Optional future source: OS Terrain 50 (UK only, Open Government Licence v3.0, bare-earth DTM at 50 m posts). It would be better than a DSM for UK rail gradients, but it adds a second provider and UK-only attribution. Keep it behind a provider trait for a later stage; do not make it required.

### 6.2 Elevation query and rail corridor cut/fill

Follow the OpenRails terrain idea: the ground is a 2048 m tile grid with 16×16 patches, and track sits on top of the terrain. The existing code uses `GROUND_DROP = 0.9` in `world_openrails.rs`. Use the same 0.9 m rail-to-ground drop near the line.

For each terrain vertex:

1. Base height `h = DEM(lat, lon)` from the cached height tile.
2. Find distance `d` to the selected route centreline and rail height `y_rail(s)` at the nearest point.
3. If the point is inside a bridge or tunnel span, do not apply the corridor blend.
4. Otherwise:
   - Within 8 m of the centreline: `h = y_rail - 0.9`.
   - From 8 m to `blend_end` (about 35 m in shallow ground, 60 m in deep cut/fill): smoothstep from the rail shelf to natural DEM ground.
   - At the far end: natural DEM ground.
5. Where the natural ground is above the rail, the blend creates a cutting. Where it is below, it creates an embankment. Clamp extreme changes and report where the corridor cut/fill exceeds 15 m so Struan can inspect that tile.

Water polygons: lower terrain inside the polygon to the chosen water level minus 0.4 m near the bank, so the water plane does not float.

This same height function is used by terrain mesh, buildings, roads, trees, and water. Nothing is placed at Y=0 by accident.

### 6.3 Terrain tiles and splat material

New modules: `src/openworld/terrain.rs`, `src/openworld/landcover.rs`, `src/world_openworld.rs` (`spawn_openworld_terrain_tile`).

Tile structure:

- Tile size: 2048 m, origin aligned to the local area frame.
- 16×16 patches of 128 m, matching the existing OpenRails patch idea.
- Height grid: 257×257 posts at 8 m. Vertex grid drawn at a quality-dependent step: 4 posts per cell on Low (32 m cells), 2 on Medium and High (16 m cells). Each tile is then about 8k triangles on Low and 32k on Medium/High.
- Normals from central differences on the final ground grid (after cut/fill), not from raw DEM.
- UVs/layer weights: a 257×257 layer-weight grid stored in the tile data. Rasterize OSM land-use polygons into the weights at each vertex, in priority order:
  1. water (handled as water surface, ground under it is bank/bed),
  2. urban/industrial/residential (base ground under buildings/roads),
  3. woodland/forest floor,
  4. farmland/meadow,
  5. heath/rock/scrub,
  6. default grass.
  Add slope: slopes over about 38° push weight to rock/heath, as the existing OpenRails terrain does with its rock threshold.
- Material: a small custom Bevy `Material` for splat blending of 4 layers (grass, farmland, woodland, rock/heath) with urban tint, plus one more texture set if cost allows. Each layer has albedo, normal, and roughness. Use 1K textures by default; 2K on High for near ground; 512 on Low. Add a world-space UV tiling (for example 4–8 m), and mix two scales to hide repetition.
- Use PBR textures from Poly Haven (CC0), processed to game sizes. Record every source URL and author in `assets/openworld/LICENSES.md` and `CREDITS.md`. Poly Haven CC0 needs no credit, but record it anyway.
- Shader path: follow the project's existing shader setup (`src/upscale.rs` and `src/shaders/fsr.wesl`). Use WGSL/WESL as Bevy 0.20.1 requires. Start stage 3 with a tiny terrain material proof before building all layers.
- Fallback if the custom material is blocked: StandardMaterial with a tiled CC0 grass texture and vertex colours for land classes. It still looks better than flat green and can be replaced later. Do not block the whole stage on a custom shader.

Performance notes:

- 32k triangles per tile × about 18 loaded tiles is about 580k triangles. Use a 3600 m load radius (the value in `stream_openrails_world`), load ahead, and free behind. Cap loaded terrain tiles by Quality (about 12 Low, 18 Medium, 24 High).
- Terrain tile borders must share the same post heights. Generate from the shared area height grid or sample the same deterministic function at shared edges. Add a seam test.
- Do not draw a second flat ground plane under the tiles. The procedural `spawn_terrain` must not run in Open World.

### 6.4 Water

New module `src/openworld/water.rs`.

OSM inputs:

- Areas: `natural=water`, `water=lake|pond|reservoir`, `landuse=reservoir`, `natural=bay` (only inside the area), multipolygon relations.
- Lines: `waterway=river`, `canal`, `stream`, `drain`, `riverbank`; `width` tag; `intermittent`.

Water level:

- For lake/reservoir polygons: sample DEM around the shore and inside the polygon; use a low percentile (for example 25th) of shore elevations, clamped below the lowest shore sample by a small amount. Do not let water sit above the bank.
- For rivers/canals: use a ribbon at DEM height minus a small depth along the centreline; a canal should be nearly level. Use a moving low percentile over 100–200 m so it follows the valley.
- If DEM is missing, skip water and report it; do not invent a level.

Rendering:

- Side and bottom are not needed from far away; a one-sided top surface with `cull_mode: None` is acceptable, matching the existing OpenRails water material.
- Reuse the existing water look from `spawn_terrain_tile`: low roughness, low metallic, normal map, `RouteWater` marker so `world::animate_water` moves it. One water material per area, not per polygon.
- Do not flood the whole tile. Build meshes per water polygon/ribbon clipped to the tile.
- Mipmapped normal map. Low quality can use a simpler flat colour without animation.

Tests: polygon inside/outside, level below shore, river ribbon follows terrain, no water above a bridge deck, no water on slopes above its source.

### 6.5 Buildings and built-up areas

New module `src/openworld/buildings.rs`.

OSM inputs:

- Closed ways and multipolygon relations with `building=*` (exclude `building=no`).
- `building:part` only if multipolygon/building relation support is present; otherwise ignore and report.
- Height: `height` (metres; parse `m`, `ft`, bare number); `building:levels` × 3.0 m plus 0.5 m base; `min_height`; `roof:height`, `roof:levels`; fallback 6 m for houses/small buildings, 9 m for others. Report how many buildings used the fallback.
- Shape: `roof:shape=gabled|hipped|flat|pyramidal|skillion`; fallback flat or simple gable by `building` type. Do not invent complex roofs when tags are missing; a flat or simple gable roof is enough and honest.

Geometry:

- Project footprint vertices to local metres.
- Simplify very dense footprints slightly (for example 0.25 m) to remove duplicate points, but keep the outline recognisable.
- Triangulate the footprint with `earcutr`. Extrude walls from the ground up to the eaves height.
- Base height: use the minimum ground height under the footprint minus 0.3 m so the building does not float on a slope. Buildings near the rail corridor must not overlap the track clearance (4 m from centreline, plus platform width); skip and count any that do.
- Gabled/hipped roofs: build a ridge from the footprint's longest axis or a simple hip polygon. Roof overhang 0.3 m. Flat roofs get a parapet.
- Merge all building meshes per tile and material into one or a few meshes per tile. Use 3–5 wall materials (brick, sandstone, render, concrete, metal) and 3 roof materials (slate, tile, flat). Use CC0 PBR textures. Add simple window bands via a tiling facade texture or emissive night windows only if it stays cheap; blank boxes look wrong in a town, so plan for a procedural window-grid texture on walls in stage 4.
- LOD:
  - Near (within about 250 m of the camera or 150 m of the track): full walls + roof.
  - Far: same mesh without small roof details, or a box with the roof material.
  - Do not draw every building in a dense city at full detail. Cap active building draws per Quality (about 800 Low, 2000 Medium, 4000 High) and keep the nearest to the track/camera first. Merge per tile.
- Night: building windows can use the existing `emissive` path only when `environment` turns night on. Do not add extra real-time lights per window.

Urban land use (`landuse=residential|commercial|industrial|retail`, `place=*`) sets the urban terrain weight and adds road/garden context. It does not create invented buildings.

Tests: extrusion volumes positive, roof above walls, no building in the track corridor, footprint area preserved within tolerance, merged mesh count bounded, deterministic order.

### 6.6 Roads, paths, and level crossings

New module `src/openworld/roads.rs`.

OSM inputs:

- `highway=motorway|trunk|primary|secondary|tertiary|unclassified|residential|service|living_street`, plus `track`.
- Foot/cycle: `footway`, `path`, `cycleway`, `bridleway`, `pedestrian`, `steps` as narrow paths.
- `width` or `lanes`; fallback widths per class (for example motorway 11 m, primary 7.4 m, residential 5.5 m, service 4 m, path 1.5 m). Mark fallback widths in the report.
- `bridge`, `tunnel`, `layer`, `surface` (asphalt, gravel, etc.).

Geometry:

- Build a ribbon along the way. Offset left/right by half width, drape on the terrain height + 0.04 m, and use a PBR asphalt or gravel material.
- Add a thin road base under the ribbon (for example 0.25 m) so it does not float at tile edges. At tile borders, clip roads to the tile.
- Skip roads inside road tunnels; for road bridges, build a simple deck at the way's height above the terrain. Do not make a full road-bridge model in stage 3; a deck and parapet are enough.
- Lane markings: only if `lanes` is known and the road is wide enough; generate simple centre/edge stripes in the road material or as thin quads. Do not pretend to know exact lane geometry from OSM.
- Level crossings: where a road way crosses a rail way at the same layer, render the road ribbon over the track with a flat crossing panel. Do not add a bridge/tunnel unless OSM says so. If OSM lacks a crossing node, leave a gap and report it.

Roads are visual only. No cars, traffic, or route-finding in this plan.

Tests: ribbon width from tags, draped height, bridge/tunnel skip, crossing does not cut the rails, deterministic merge per tile.

### 6.7 Woods, tree rows, and individual trees

New module `src/openworld/vegetation.rs`.

OSM inputs:

- Woods: `natural=wood`, `landuse=forest`, `landcover=trees`. Treat them as tree-covered areas, following the OSM Forest page; do not depend on the difference between `landuse=forest` and `natural=wood`.
- Species hints: `leaf_type=broadleaved|needleleaved|mixed`, `leaf_cycle=deciduous|evergreen`, `genus`, `species`.
- Individual trees: `natural=tree`; rows: `natural=tree_row`.
- Do not plant trees in `natural=scrub` at full density; use sparse bushes/shrubs only if a real bush asset exists. Otherwise leave scrub as terrain cover.
- `height` and `circumference` for individual trees, when present.

Placement:

- Deterministic scatter per tile seeded from tile coordinates and OSM area ID. Same seed on every run.
- In each wood polygon, generate candidate points on a jittered grid or Poisson-disc pattern. Default spacing 5–7 m for dense woodland; thin by species/density and Quality.
- Species mix: default broadleaved; use needled/evergreen if `leaf_type=needleleaved` or the genus/species is a conifer; mixed = about 60/40 broadleaved/needleaved.
- Clear zones (follow OpenRails `ForestPrimitive` practice with `ForestClearDistance` and `RemoveForestTreesFromRoads`):
  - no tree within 8 m of the selected rail centreline (wider at platforms),
  - no tree in water,
  - no tree inside building footprints plus 2 m,
  - no tree on road ribbons plus 1.5 m,
  - no tree on slopes above 45° or on rock/urban layers,
  - no tree within 3 m of a mapped individual tree.
- Individual `natural=tree` nodes always take priority and use their own species/height if tagged. `tree_row` places evenly along the way at 4–10 m spacing, clipped to the tile.
- Ground Y from the final terrain height; sink the trunk root 0.1 m into the ground.
- Add a small random yaw and scale variation (0.8–1.25). Record the deterministic seed in the tile cache.

Tree assets (this is how to avoid green cones):

- Source: Poly Haven CC0 models, for example `Pine Tree 01`, `Fir Tree 01`, and `Tree Small 02` (all CC0, author credit optional). Their full models are millions of triangles and 1 GB+; **do not ship the raw files**.
- Process them with Blender (open source) in a documented script, for example `tools/openworld/build_trees.py`:
  - Decimate/rebuild each tree to about 8k triangles for the near LOD, about 1.5k for the mid LOD.
  - Bake leaf cards with alpha-clipped textures (1K or 2K) and a bark texture.
  - Render a 2D impostor billboard (front/side or crossed quad) for the far LOD.
  - Export three species × three LODs as GLB under `assets/openworld/trees/`. Keep the total repo asset size reasonable (target under about 30 MB compressed textures).
- Enable Bevy's glTF loader for Bevy 0.20.1 (confirm the exact feature name in the crate metadata so the Bevy version stays pinned at `=0.20.1`). Load the processed GLBs as meshes/materials; share handles across tiles.
- Rendering and LOD:
  - Within about 120 m (High) / 80 m (Medium) / 40 m (Low): LOD0/LOD1 3D trees. Cap the 3D tree count per frame (about 300 High, 140 Medium, 60 Low). Use shared mesh/material entities or instancing; if Bevy batching is not enough, merge small batches per material and LOD.
  - Farther out to the fog limit: merged billboard quads per tile, alpha-clipped, two crossed quads or camera-facing billboard shader. One draw call per tile/material.
  - Quality density: Low 30%, Medium 60%, High 100% of candidate trees; do not spawn zero trees on Low unless the budget requires it.
  - Trees beyond 700 m lateral are not loaded, matching OpenRails scenery lateral.
- Wind sway: `world::update_wind_sway` only works on individual `Transform`s. Use it only for near 3D trees if their count is small. For merged billboards, skip sway; for merged 3D batches, add a vertex shader sway only if needed. A still forest is better than a frame-rate problem.

Tests: deterministic scatter, clear-zone checks, species mix from tags, tree count bounded, no tree on the selected rail, no cone/sphere placeholder is spawned, tile reload produces identical placement.

Risks: tree source size, alpha overdraw, and GPU vertex load. Measure early on the RX 7600. If 3D trees are too heavy, reduce the 3D radius and raise the billboard share, not the cone fallback.

### 6.8 Scenery streaming and existing loader reuse

Add `src/openworld/stream.rs` and `src/world_openworld.rs`.

Do not reuse `stream_openrails_world` directly for OSM data. It is bound to `RouteFolder`, `RouteWorldIndex`, `TerrainTiles`, `.w` files, and `.s` caches. Instead, reuse the same pattern and the safe helpers:

- 2048 m tile keys `(i32, i32)` in a local frame.
- Desired tiles computed from track samples in a forward-biased window:
  - `OPENWORLD_BACK_M = 1000`,
  - `OPENWORLD_AHEAD_M = 3500`,
  - load radius 3600 m from track/camera,
  - unload when outside radius + 400 m hysteresis.
- `OpenWorldStream { tiles: HashMap<(i32, i32), OpenWorldTile>, in_flight: Vec<...>, pending_fetch: VecDeque<(i32, i32)>, built: bool, last_log_s: f32 }`.
- `OpenWorldTile` stores entity IDs grouped as `terrain`, `water`, `roads`, `buildings`, `vegetation`, `track_structures`, plus its data state (terrain only, partial scenery, or complete) and the OSM data date.
- Material/mesh caches (like `TerrainMaterialCache`/`ShapeCache`) keyed by class/species/material so tiles share handles.
- Mark/sweep cleanup: after load/unload, drop handles no loaded tile uses. Raw OSM chunks, height grids, and DEM source tiles stay on disk.

On-demand fetch and tile preparation must not run heavy work on the main thread:

- Main thread computes the desired tile list, frees tiles that left the radius, and queues missing scenery chunks for the fetch worker. Fetch order is nearest tile ahead first, then the next ones. Only chunks for tiles in the ahead window are fetched, never the whole route at once.
- One network worker owns the Overpass queue (one request at a time, retry with backoff) and writes each successful raw response to the route's `chunks/` folder. A memory channel hands the parsed feature list to the tile builder.
- Main thread sends at most 2 tile build jobs per frame to worker threads (Bevy task pool or `std::thread` + channel). A tile job waits until its chunk is present; if the chunk is not present yet, the tile is built as terrain plus cached layers and marked partial, then rebuilt when the chunk arrives.
- Worker thread builds geometry buffers from the tile's OSM chunk, terrain heights, and scatter results, and returns plain data (positions, normals, UVs, indices, transforms, entity descriptors).
- Main thread spawns Bevy entities/meshes within a small budget (for example 2 ms per frame) and inserts the tile. Never block the frame for a network reply or a tile build.
- When the train turns around near a tile edge, keep the tile because of hysteresis. When a tile is unloaded, drop its mesh/material handles if no other loaded tile uses them; keep the raw chunk and height cache on disk for replay.
- On session exit, despawn all `OpenWorldTile` entities and clear caches.

What is reused from the existing code:

- Track mesh from `spawn_track` (via a small public helper in `world.rs`/`world_build.rs` after stage-12).
- `sky_color`, fog distances, sun/ambient/exposure, TAA, FSR, shadow, SSAO/SSR setup through the shared atmosphere helper.
- `graphics::make_textures` water normal and material helpers.
- `world::animate_water` for water.
- `world::update_wind_sway` for near trees only.
- `train::spawn_train`, `train_shape` for trains, HUD, cab, camera, audio, signals, drive physics.
- `content::info` and `content::problem` for the Open World report section.

What is not reused:

- OpenRails `.w`, `.t`, `.s`, `.ace`, `.tdb`, `tsection.dat` paths.
- `spawn_station`, `spawn_water_tower`, `spawn_barn`, `spawn_plants`, `spawn_lamps`, or any procedural stand-in.
- OpenRails road/signal tile spawners.

---

## 7. Trains and rolling stock

### 7.1 Default trains

Use the five existing CC0 trains in `assets/trains.ron` and `src/train.rs` for the first Open World sessions. They already work with `TrainState`, `spawn_train`, HUD, cab, and sound. No new train is needed to prove the mode. The train is chosen on the map screen before **Start Driving**; the selected train is the one spawned for the route.

Recommended first test train: GBRf Class 66 with hoppers or Northern Class 158, since the demo is in Scotland and both are diesel. The HUD and train selection are unchanged.

### 7.2 Optional open rolling stock

Add a licence-checked rolling stock path in stage 8:

- Reuse `openrails::load_folder` and the `.eng` / `.wag` / `.s` / `.ace` path only for third-party rolling stock folders. This loader is for trains, not routes. Do not add an OpenRails route folder or fabricate `.eng` files for OSM.
- Keep third-party models in `~/.local/share/linux-trainsim/openworld/trains/<pack>/` or let the player pick a folder through the existing folder browser. Do not bundle them without Struan's approval.
- For each pack, show a licence panel before loading: name, author, source URL, licence text, and whether modification/redistribution is allowed.
- Refuse a pack with no licence file or an unclear licence. Do not use ripped MSTS/OpenRails content or "freeware" with no redistribution permission in the repository.

First external candidate to test the path:

- `superheatedsteam/generic_SD40-2` on GitHub, CC0-1.0. It is an OpenRails `.eng`/`.s` locomotive with a 3D cab. Its README says it has dimensional inaccuracies, no sound, no animations, and incomplete physics. That is acceptable only as an import test: the game uses its own physics and sound. It is a US freight locomotive, so it is not the permanent Scottish train.
- Source: `https://github.com/superheatedsteam/generic_SD40-2`. Record the author credit and CC0-1.0 in `CREDITS.md` even though CC0 does not require it.

Other CC0 train sets such as Kenney Train Kit are low-poly and stylised. Do not use them as the main look if Struan wants photorealism. Use the in-game CC0 trains or processed, licence-clear OpenRails models instead.

### 7.3 Limits

- Trains are standard gauge in v1. A route with `gauge` different from 1435 mm cannot be driven in v1; show that warning in the map panel before **Start Driving**.
- Vehicle length and shape fitting stay as `TrainSpec` / `train_shape.rs` do now. Do not change OpenRails train shape fitting for Open World.
- No automatic model download. A download is a user action with a licence message.
- No new liveries or logos that need trademark permission. The game already uses approximate liveries without logos; keep that.

---

## 8. Licences and credits

### 8.1 OpenStreetMap

- Data: © OpenStreetMap contributors, licensed under the Open Database License (ODbL) 1.0. `https://www.openstreetmap.org/copyright`.
- The game must show: "Map data © OpenStreetMap contributors, ODbL 1.0" with a link or readable URL, on the Open World map screen, in the pause content report's Open World section, and in `CREDITS.md`.
- When place search is shown, credit the service: "Search by OpenStreetMap Nominatim. Data © OpenStreetMap contributors, ODbL 1.0". Follow Nominatim's usage policy (section 4.2).
- Overpass API responses and Nominatim results are OSM data under ODbL 1.0. Record the service and data date in `meta.ron` when the response provides one.
- State that the route cache is a derived database. `meta.ron` carries the ODbL notice and source date. If a cache or exported route is shared, it must go with the ODbL notice and the source date.
- If a Geofabrik extract is used as the optional offline fallback, Geofabrik is the extract provider: "OpenStreetMap data processed by Geofabrik GmbH; © OpenStreetMap contributors, ODbL 1.0." Record the region URL and snapshot date.
- Do not use OpenStreetMap's standard map tiles in the game. They have a separate tile usage policy and are not a bulk/offline source. The map screen draws the Natural Earth basemap and geometry from locally fetched OSM data, not raster map tiles.

### 8.2 Copernicus DEM GLO-30

The data is free and open under the Copernicus DEM GLO-30 licence. The game must show the required source notice:

> © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved

Because the game smooths, resamples, and adapts the DEM, it must also show the modified-data notice:

> produced using Copernicus WorldDEM-30 © DLR e.V. 2010-2014 and © Airbus Defence and Space GmbH 2014-2018 provided under COPERNICUS by the European Union and ESA; all rights reserved.

Do not suggest that ESA, the EU, DLR, or Airbus endorses the game. Put these lines in the Open World credits, `CREDITS.md`, and the content report. The DOI `https://doi.org/10.5270/ESA-c5d3d65` can be cited as a reference.

If OS Terrain 50 is added later: Open Government Licence v3.0, with the notice "Contains OS data © Crown copyright and database right [year]". Keep it optional.

### 8.3 Assets and code

- Existing CC0 game content stays as listed in `CREDITS.md`.
- Poly Haven textures and tree models: CC0 1.0. Optional credit: "Poly Haven (polyhaven.com), CC0". List each asset, author, and source URL in `assets/openworld/LICENSES.md`.
- Processed tree GLBs are derived from CC0 sources; keep the source URL and processing script.
- New Rust crates must be listed with version, licence, and use in `CREDITS.md` before merging the stage that adds them. Likely crates:
  - `serde_json` — MIT OR Apache-2.0 (Overpass JSON and Nominatim results; it may already be in the dependency tree).
  - `osmpbf` — MIT OR Apache-2.0 (local PBF and optional region pack fallback).
  - `geo` — MIT OR Apache-2.0 (projection/polygon helpers).
  - `earcutr` — ISC (triangulation).
  - `petgraph` — MIT OR Apache-2.0 (rail graph and path search).
  - `ureq` — MIT OR Apache-2.0 (HTTPS requests to Overpass, Nominatim, AWS; or `reqwest`, verify before adding).
  - `tiff` / `geotiff` — MIT/MIT OR Apache-2.0 family (DEM reading; verify exact crate and version).
  - Bevy's glTF feature — same MIT OR Apache-2.0 as Bevy.
- Natural Earth basemap data (land, lakes, borders) is public domain. Credit "Natural Earth (naturalearthdata.com)" in `CREDITS.md` and the map credits. Record the dataset version and download date used to make `assets/openworld/basemap.bin`.
- Do not copy OpenRails code into the game. The OpenRails source is GPL-3.0; the game only reads it as a format/architecture reference, as `CREDITS.md` already says. Do not link OpenRails libraries.
- Do not commit OSM/DEM caches, downloaded tree source files, or test data from OSM. Test fixtures are synthetic and self-made (CC0). Third-party models go in the cache unless Struan approves their size and licence in the repository.

---

## 9. Performance budget for the Radeon RX 7600 8 GB

These are pass/fail targets for stage 9, to be measured on Struan's desktop. They are not claims of measured performance. Headless llvmpipe checks prove correctness only and must not be used for frame-rate numbers. Network time and tile build time are measured separately.

### 9.1 Frame and memory targets

| Setting | Target |
| --- | --- |
| High, 1920×1080 | 60 fps average, 1% low ≥ 45 fps |
| High, 2560×1440 | ≥ 45 fps average, 1% low ≥ 35 fps |
| Medium, 1920×1080 | 60 fps average, 1% low ≥ 45 fps |
| Low, 1920×1080 | 60 fps average on integrated-class GPUs/laptop; RX 7600 should hold 60 |
| Main-thread frame time | ≤ 8 ms for Open World streaming/spawn work; total frame time still under the frame budget |
| VRAM, High | ≤ 6.0 GB total game usage |
| Open World texture memory | ≤ 1.0 GB at High |
| Open World tile preparation | ≤ 50 ms per 2048 m tile on a worker thread; at most 2 jobs in flight; spawn cost ≤ 2 ms on the main thread |
| Visible triangles, High | ≤ 2.0 M; Medium ≤ 1.0 M; Low ≤ 0.5 M |
| Draw calls, High | ≤ 1500 for the whole frame; Open World added draws ≤ 700 |
| Loaded terrain tiles | ≤ 24 High, 18 Medium, 12 Low |
| Runtime hitch at 160 km/h | No Open World tile spawn causing a frame over 50 ms after warm cache |
| Start Driving to cab, warm cache | ≤ 10 s on Struan's desktop |
| Map preview with cached preview data | ≤ 2 s from a valid start/end |
| Network queue | One Overpass request at a time; never on the main/render thread; at most 2 scenery chunks prefetched beyond the nearest missing tile |

At 160 km/h the train covers 44.4 m/s. A 2048 m tile lasts about 46 s. Fetching and building 3.5 km ahead gives about 79 s of warning. Even at 200 km/h it gives about 63 s. A worker thread has ample time to prepare a tile; the risk is a burst when many tiles become desired at once, or a slow Overpass reply. Stagger jobs, keep the in-flight build cap at 2, and keep one fetch in flight. A slow or failed fetch never stops the train; the tile stays at the detail already cached.

### 9.2 Quality table

| Item | Low | Medium | High |
| --- | --- | --- | --- |
| Terrain draw step | 32 m cells | 16 m cells | 16 m cells |
| Terrain textures | 512 | 1K | 2K near, 1K far |
| 3D tree radius | 40 m | 80 m | 120 m |
| 3D tree cap per frame | 60 | 140 | 300 |
| Wood scatter density | 30% | 60% | 100% |
| Building cap per frame (merged) | 800 | 2000 | 4000 |
| Building detail beyond | 150 m: box | 300 m: simple | 450 m: simple |
| Loaded tiles cap | 12 | 18 | 24 |
| Water normal map | off/flat | 1K | 2K |
| Shadows/SSAO/SSR | existing Low | existing Medium | existing High |

Use existing `Quality` mapping for shadows, fog, TAA, FSR, SSAO, and SSR. Do not create a separate graphics-quality setting.

### 9.3 How to keep the budget

- Merge buildings and far trees per tile and material. Do not spawn one Bevy entity per window, tree billboard, or road quad if it can be merged.
- Use worker threads for tile geometry and network work; never call Overpass or Nominatim, read PBF/GeoTIFF, or triangulate thousands of polygons on the render/main path.
- Prefetch only the ahead window (about 3.5 km). Do not fetch the whole route's scenery at Start Driving.
- Clamp land-use raster work and polygon counts per tile; if a tile is too heavy, simplify and report it rather than dropping the whole tile.
- Cache terrain normals/weights and tree placement per tile on disk only if profiling shows repeat builds are too slow; start with in-memory tile cache.
- Measure with MangoHud or a frame-time log on the RX 7600. Log min/avg/1% frame time, VRAM, loaded tiles, entity counts, and tile build times in `content::info("Open World", ...)`.
- If High misses the target, lower tree density/3D radius and building detail first. Do not remove the realistic trees to replace them with cones; a merged billboard forest is the intended fallback.

---

## 10. Build order: branches and stages

Each stage gets a new branch from `main` after the previous stage is merged. Start the branches from the `main` that already contains the stage-12 track fix, and re-check stage-12 function names before editing. (Stage 1 is map-only, so it can also land before the track fix if that helps.) Do not touch the `stage-12` or `stage-13` branches themselves. Each stage ends with `cargo fmt --all --check`, `cargo check --all-targets`, the relevant tests, and a manual visible check. Screenshots are proof but are not committed.

The first two stages deliver Struan's flow: **Open World Mode button → map → pick start, end, and train → Start Driving → on-demand build while driving**. The later stages make the world look richer and add offline and junction features.

| Stage | Branch | Visible result |
| --- | --- | --- |
| 1 | `stage-ow-1-map-picker` | Main menu **Open World Mode** button opens a map. Search or click start and end on the real map, choose a train, see the real OSM railway route between them, its length, and warnings if no continuous rail path exists. |
| 2 | `stage-ow-2-on-demand-drive` | Press **Start Driving**: the game fetches only the chosen corridor and builds the track and coarse ground on the user's machine. Drive the real line while tiles are generated ahead and freed behind. First full demo matches the picture. |
| 3 | `stage-ow-3-terrain-landcover` | Real hills, fields, woodland floor, rivers/canals, and OSM roads fetched per scenery chunk around the line |
| 4 | `stage-ow-4-buildings-stations` | Real OSM building footprints and station platforms/buildings in Glasgow and Paisley |
| 5 | `stage-ow-5-woods-trees` | Real LOD tree assets, woods, tree rows, and individual trees; no green cones |
| 6 | `stage-ow-6-bridges-tunnels-junctions` | Bridge decks, tunnels, stations/limits, and choice of route through junctions on the map screen |
| 7 | `stage-ow-7-live-switch-offline` | Live junction choice before the divergence, save/resume, offline route replay, cache controls, and optional local/region PBF fallback |
| 8 | `stage-ow-8-rolling-stock-credits` | More train choices on the map screen, licence gate, full credits and content report |
| 9 | `stage-ow-9-perf-proof` | Budgets measured and tuned, final screenshot checklist, OpenRails regression proof |

### Stage 1 — `stage-ow-1-map-picker`: main menu button and map selection

**Goal.** Give Struan the first half of the flow: press **Open World Mode** in the main menu, get a real map, pick a start point, end point, and train, and see the real OSM railway route between them, with about how many km it is and clear warnings. No world is built in this stage. **Start Driving** stays disabled with a small "world builder comes in the next stage" note on this development branch; stage 2 makes it drive.

**Data/source.**

- Natural Earth 1:50m land, lakes, and country borders (public domain), converted to `assets/openworld/basemap.bin`. This is map background only.
- OSM rail, stations, and place labels fetched on demand from Overpass for the visible map area or the start/end box. Cache raw responses under `openworld/map/rail/`.
- Nominatim (OSM) place and station search on an explicit Search or Enter. Cache under `openworld/map/search/`.
- `assets/openworld/areas.ron` shortcut pins, including Glasgow Central (55.8583132, −4.2584361) to Paisley Gilmour Street (55.8473867, −4.4242818). A shortcut only moves the map pins.

**Implementation.**

- Add `src/openworld/mod.rs`, `map.rs` (projection, pan/zoom, CPU map painter), `map_data.rs` (feature types shared by Overpass and PBF), `fetch.rs` (HTTP client, cache, backoff), `search.rs` (Nominatim), `graph.rs` (rail graph and path search), and `preview.rs` (turns start/end into a preview route and warnings). Add `src/menu_openworld.rs` for the map screen.
- Add the **Open World Mode** button in `menu_ui.rs::build_main`, `MenuScreen::OpenWorldMap`, and new `MenuAction` values for opening the map, Back, pan/zoom, Set start, Set end, Swap, Clear, Search, Search result chosen, train chosen, shortcut chosen, and Start Driving. Keep the existing route browser unchanged.
- Map screen layout and behaviour: follow section 3.2. The left side is the map viewport; the right panel has start and end, search, route preview, warnings, train list, and **Start Driving**.
- Clicking the map sets the active point. Snap it to the nearest station or rail line from the rail preview data for the visible box, and show the snap distance. A start or end point can also come from a search result. If rail data for the visible area is not loaded yet, fetch it on zoom/idle and show "Loading railway map".
- Route preview runs `graph.rs` on the fetched rail data for the box between the two points. Draw the route as the thick highlight over the railways. Show "about N km" and station count. Show the warning box and disable Start when there is no valid path. Use no fake connector.
- Train list reads `TrainCatalog` and `Settings::selected_train`; choosing a row writes `Settings::selected_train`. In this stage, only the built-in trains are listed.
- Map drawing details: Web Mercator projection; pan clamped to valid world bounds; zoom limits from whole-world view to street level (for example zoom 2 to 18). Redraw the map texture only when something changes. Cache map rail data by rounded bbox and zoom band.
- Network code: one request at a time with a small queue; explicit User-Agent; timeout; no request on the main render path; HTTP 429/504/timeout use backoff; errors show in the panel and the player can retry or click again. All HTTP goes through a small trait so tests can inject a fake transport.
- Add `OpenWorldMapState` and the `OpenWorldSelection` value type (`start`, `end`, `start_name`, `end_name`, `via`, `train_index`, `route_id`) that stage 2 will pass to the loader.
- Add OSM, Nominatim, and Natural Earth credits to the map screen and `CREDITS.md`. Add the ODbL and Copernicus short credits to the footer.

**Tests.**

- `map.rs`: Web Mercator and local-metre round trips within tolerance; screen-pixel to `lat/lon` round trip within 1 pixel; pan bounds and zoom clamp; click with no rail nearby gives the "no railway near point" warning.
- `search.rs` and `fetch.rs`: fixture Nominatim and Overpass JSON; cache hit/miss; one request per explicit Search; 429/504 backoff with a fake transport; User-Agent header set; no real network in `cargo test`.
- `graph.rs` and `preview.rs`: synthetic OSM rail fixture with a main line, loop, siding, gap, tram line, and narrow gauge. Confirm path found, loop "via" noted for stage 6, length in km, disconnected path warning, no-rail warning, and non-standard-gauge warning. No preview route is produced for a gap.
- Menu tests: **Open World Mode** opens the map; Back returns to the same main menu; train row selection updates the selected train; Start is disabled until start, end, valid path, and train are all set; old route-browser actions still work.
- Manual: open the map from the main menu. Search "Glasgow Central" and "Paisley Gilmour Street", set them as start and end, and see the real line and about 11–12 km. Try two points across water or in a place with no railway: the warning appears and Start stays disabled. Pan to a real line in another country and repeat with live Overpass data to show that any real line works. Turn off the network after caching and check that the cached map still opens.

**Risks.**

- Overpass and Nominatim are shared community services and can be slow, rate-limited, or down. Keep queries small, cache, back off, and show a clear error. Stage 7 adds the local PBF and region-file fallback; stage 1 must still have a clean offline error path.
- Building a good pan/zoom map inside Bevy UI takes care. Use a simple CPU-drawn texture and an overlay panel first; do not add a web view.
- Long start/end choices can make the preview rail query large. Split it into chunks and show progress; use the same chunk rules as later stages.
- Natural Earth at 1:50m is a low-detail background. Coastlines on the map are approximate; rail lines and stations come from OSM and are the authority for the route.

### Stage 2 — `stage-ow-2-on-demand-drive`: build the route on the user's machine and drive

**Goal.** Complete Struan's flow. After start, end, and train are chosen, **Start Driving** fetches only the needed corridor and height data, builds the route and start tiles on the user's own machine, and lets the player drive the real line. While driving, the game fetches and builds only the tiles ahead of the train and frees what is behind. The world exists only on this machine and for this route. This is the first full demo, using the Glasgow Central to Paisley Gilmour Street selection from the map.

**Data/source.**

- The `OpenWorldSelection` from the stage-1 map screen. No route is shipped and no work happens before **Start Driving**.
- Rail corridor data for the selected path, fetched on demand from Overpass into `routes/<route-id>/track/`. No country PBF is downloaded.
- Copernicus DEM source tiles that intersect the route, usually one to four 1° tiles, fetched on demand into `dem/`. No other DEM tiles are downloaded.
- The selected train from `TrainCatalog` (one of the built-in CC0 trains in this stage).
- `assets/openworld/areas.ron` is only used for shortcut pins. Crieff stays out.

**Implementation.**

- Add `src/openworld/area.rs` (`OpenWorldRouteData`, `OpenWorldRequest`, route metadata and cache keys), `alignment.rs`, `vertical.rs`, `dem.rs`, `chunks.rs` (fetch/build queue skeleton), `load.rs`, `stream.rs`, and `src/world_openworld.rs`.
- Add `TrackPath::from_alignment` in `route.rs`, with local metre points and a rail-top vertical profile. Add `gauge_m` with a 1.435 default.
- Add `SessionKind`, `AppState::OpenWorldLoading`, `PreloadedOpenWorld`, and the loading path from section 3.3. In `main.rs`, run the existing route loader and world streams only for `SessionKind::Routes`, and run `prepare_openworld_session` and `world_openworld::stream_openworld` only for `SessionKind::OpenWorld`. Reuse the existing train, HUD, cab, camera, audio, and driving systems.
- On **Start Driving**: the map screen creates `OpenWorldRequest` and switches to loading. Loading fetches or reads the rail corridor chunks, builds the final `TrackPath` with stations and speed limits, fetches or reads only the DEM tiles that touch the route, computes the rail vertical profile, builds the start tiles, and enters the cab. Cancel returns to the map with the selection kept. If a fetch fails, return to the map with the error; do not start an empty world.
- The full rail alignment (samples about 2 m apart) is computed at loading because physics, HUD, and next station need the whole line. Small station names and the route line are not "the world"; the visible terrain and track meshes are still made per tile and freed. No terrain mesh, scenery mesh, building, or tree exists before Start Driving or outside the loaded window.
- Terrain in stage 2: one coarse 2048 m ground tile per tile at DEM height, with the corridor cut/fill shelf and a StandardMaterial grass texture. Build tiles with worker threads. Leave detailed land cover, water, roads, buildings, and trees to stages 3–5.
- Streaming: use `OPENWORLD_BACK_M = 1000`, `OPENWORLD_AHEAD_M = 3500`, a 3600 m radius, and 400 m hysteresis. The main thread computes the desired tile list; worker threads build the next tiles; the main thread spawns entities within a small per-frame budget. Free tiles that leave the window, and drop unused mesh/material handles. Keep raw data on disk.
- The Open World chunk queue is in place and tested with the terrain path. Scenery chunks are fetched only from stage 3 onward, when there is scenery to fill them. The route's `track/` chunks and `heights/` tiles are already written under `openworld/routes/<route-id>/`, so the same cache folder holds the world pieces for replay.
- `world_openworld.rs::setup_open_world` calls the shared atmosphere helper, spawns the camera and sun/sky, inserts compatible `WorldTextures`, `NightLamp`, `TrackMaterials`, and `SignalMaterials`, and draws track with `spawn_track` (or the post-stage-12 track builder). Do not call `spawn_station`, `spawn_plants`, or any procedural stand-in from the built-in routes.
- Content report: add an Open World section with the route name, start/end coordinates, source dates, ODbL and Copernicus notices, fetched corridor chunks, DEM tiles, loaded and freed tile counts, build times, and cache folder. Log when a tile is freed behind the train.

**Tests.**

- Synthetic OSM fixture tests for projection, way splitting, graph edges, path selection, disconnected path error, abandoned/tram exclusion, `tracks=2` split, and gauge handling. Reuse the stage-1 graph tests.
- Synthetic DEM tests for a ramp and a spike; grade fit stays within the limit; corridor shelf is 0.9 m below rail top within 8 m and blends to natural ground by 60 m.
- Alignment tests: length within 0.2% of the raw path, heading continuity, no NaN, `sample(0)`/`sample(length)` valid, and a `TrainState` can run from start to end.
- Selection to drive test: `OpenWorldRequest` over a synthetic rail and DEM fixture returns a valid `OpenWorldRouteData`; a disconnected request returns an error and never sets `AppState::Playing`; a cancelled load returns to the map.
- Fetch cache tests: second load of the same route makes no HTTP request; a different start/end gives a different route-id; a warm cache works with the HTTP fake set to fail.
- Stream tests: desired tile list ahead/behind, tile spawn, tile despawn behind, and cache/file counts bounded over a synthetic full run. Simulate 50 km of travel and check loaded entity/tile counts stay flat after warm-up.
- Mode separation: `RouteCatalog`, built-in routes, and the sample OpenRails route still load and use the old path; `RouteFolder`/`TerrainTiles`/`RouteWorldIndex` remain empty in Open World.
- No network in `cargo test`. All real OSM/DEM data stays outside the repo.
- Manual: main menu → **Open World Mode** → map → search or click Glasgow Central and Paisley Gilmour Street → choose the train → **Start Driving**. Check the loading messages list only rail corridor and height/cache steps. Drive and take cab/chase/overhead screenshots. Check the Content report for loaded/freed tiles and the cache folder. Then pick one real line outside Scotland through the same map and drive it, to show that it works anywhere. Watch the network log and confirm only the chosen corridor, DEM tiles for that route, and later the tiles ahead are fetched.

**Risks.**

- Overpass can be slow or unavailable for the corridor fetch. Return to the map with a clear error and keep the selection. Show a retry button. Stage 7 adds the local PBF/region fallback.
- A cold DEM tile download can take time. Fetch only the needed 1° tiles, show size and progress, and let the player cancel. Never download all DEM tiles globally.
- OSM may not have a clean connected centreline through a busy station area. If the graph cannot connect the two points, do not force it; show the exact missing link on the map and let the player pick nearby stations on the same real line before inventing anything.
- Starting from stage-10 code while stage-12 changes the track builder can cause merge conflicts. Rebase the first branch that touches track on the merged track fix and keep track drawing in one helper.
- The first two stages add a lot of UI and network code. Keep the map view simple (one texture plus Bevy UI buttons), and keep all network and parsing off the main thread.

### Stage 3 — `stage-ow-3-terrain-landcover`: real ground, land cover, water, roads

**Goal.** Replace the coarse stage-2 ground with tiled DEM terrain, land-cover blending, water, and roads. Fetch the scenery chunk for each tile only as the train approaches it.

**Data/source.**

- Copernicus DEM height tiles for the corridor, computed per 2048 m tile as `.r32` grids in stage 2. Download only source tiles that touch the route.
- OSM `landuse`, `natural`, `landcover`, `waterway`, `natural=water`, and `highway` ways, in one scenery chunk per 2048 m tile from Overpass. Fetch ahead, cache in `routes/<route-id>/chunks/`.
- Poly Haven CC0 PBR textures for grass, farmland, forest floor, rock/heath, asphalt, gravel; processed to game sizes.

**Implementation.**

- Add `openworld/landcover.rs`, `openworld/terrain.rs` (tile builder), `openworld/water.rs`, `openworld/roads.rs`. Extend `openworld/chunks.rs` with the real OSM scenery query and cache.
- Add `world_openworld.rs::spawn_openworld_terrain_tile`; add splat material and shader at `src/shaders/openworld_terrain.wgsl` (or the WESL equivalent required by Bevy 0.20.1).
- Build 2048 m tiles with 16×16 patches and 8 m height posts; use the stage-2 corridor cut/fill.
- Rasterize land-use weights; add slope-to-rock blending; add water meshes using the `RouteWater` marker and a shared animated water material; add road ribbons and simple road bridges/level crossings.
- Extend the Open World streamer: when a tile enters the ahead window, queue its scenery chunk if missing. Build the tile from DEM and cached chunk data on a worker thread. Draw terrain first if the chunk is late, and rebuild it when the chunk arrives. Use quality caps and hysteresis from stage 2.
- Free what is behind as before: drop tile meshes and unused handles; keep raw chunks and height grids on disk. Do not prefetch the whole route at Start Driving.
- Add diagnostics in `content::info("Open World", ...)`: source dates, land-use polygon counts, water count, road km, skipped objects, fetched/loaded/rebuilt/freed tiles, fetch ms, and tile build ms.
- Add the ODbL, Copernicus, and Poly Haven credit lines to `CREDITS.md`, the map screen, and the Content report.

**Tests.**

- Tile seam test: shared edge heights match, normals finite, no gaps at tile boundaries.
- Cut/fill test in flat, hill, cutting, embankment, and clipped-grade cases.
- Water level below shore; water does not cover a bridge deck; river follows valley.
- Road width from tags and fallback, ribbon above terrain at 0.04 m, no road inside a road tunnel.
- Deterministic tile build: same inputs produce identical output counts/positions.
- On-demand chunk test with a fake transport: a tile's chunk is requested only when the tile enters the ahead window; a late reply builds terrain first and rebuilds the same tile when data arrives; a 50 km simulated run never requests more than the ahead window, and a warm cache makes no requests.
- `cargo test` with no network; all real DEM/OSM data stays outside the repo.
- Manual: start from the map with the Glasgow route. Take screenshots at a river, a hill, a road, and a town edge. Check no z-fighting, no flat grey plane, and no unchanged terrain when the train moves. Use a throttled proxy or stop the network for part of the run to see the "loading map data" state and the later fill-in.

**Risks.**

- 30 m DSM spikes cause bad banks and water levels. Keep the median/smoothing and report clipping.
- A custom terrain material can consume time. Time-box the shader proof; use the StandardMaterial vertex-colour fallback if needed, but keep the layer weights in the tile data so the shader can be added later.
- Road ribbons can z-fight or float on slopes. Use a polygon offset/depth bias and a small base skirt.
- Per-tile Overpass fetches may be slow at peak times. The ahead window covers about 79 s at 160 km/h; keep terrain drawing while a chunk waits, show the state clearly, and never invent missing scenery.

### Stage 4 — `stage-ow-4-buildings-stations`: buildings and stations from OSM

**Goal.** Fill the route with real building footprints and real station layouts, with no invented station houses.

**Data/source.**

- The same per-tile OSM scenery chunks from stage 3, now including `building=*` ways and multipolygon relations. They are fetched as the train approaches and cached per route.
- OSM `building=*`, `height`, `building:levels`, `roof:shape`, `roof:height`, multipolygon relations.
- OSM `railway=station|halt`, `railway=platform`, `public_transport=platform`, `name`.
- Poly Haven CC0 brick, stone, render, slate, and tile PBR textures; procedural window-grid facade texture generated in code or from a CC0 texture.

**Implementation.**

- Add `openworld/buildings.rs`, `openworld/stations.rs`; extend `world_openworld.rs` tile spawn.
- Add `buildings` and `stations` to the per-tile chunk parse and tile build. Use `earcutr` triangulation, extrusion, roof shapes, merged meshes per tile/material, and the building caps in the quality table. A tile rebuilt after a late chunk replaces its terrain-only version.
- Populate `TrackPath.stations` from OSM stations/halts. Project platforms to the selected track and build slabs at 0.55 m above rail top.
- Add station labels in the HUD through existing `next_station`/station list. In-world name boards are optional in this stage; if added, use the OSM `name` tag and no invented names.
- Do not call `world_build::spawn_station` for Open World.

**Tests.**

- Footprint area preserved; walls vertical; roof above walls; gabled/hipped roof has a valid ridge; holes in multipolygons are respected.
- No building inside the track clearance; buildings on slopes sit on their lowest ground corner.
- Platform projection: correct side, arc range, and capped length; a station without a building footprint creates no building.
- Merged mesh count and triangle count stay under caps on a synthetic city tile.
- Manual: Glasgow Central/Paisley screenshots; check station platform and city skyline. Report how many buildings used fallback height/roof.

**Risks.**

- Dense Glasgow tiles have many buildings. Merge aggressively and cap by distance; do not drop the station area first.
- OSM building heights are often missing. A fallback height is fine if reported; do not claim survey accuracy.
- Bad multipolygon data can produce broken roofs. Skip and count invalid polygons; never let one polygon abort a tile.

### Stage 5 — `stage-ow-5-woods-trees`: real trees and woods

**Goal.** Add woods, tree rows, and individual trees with realistic tree assets. No green cones, no sphere trees.

**Data/source.**

- OSM `natural=wood`, `landuse=forest`, `landcover=trees`, `leaf_type`, `leaf_cycle`, `species`, `genus`, `natural=tree`, `natural=tree_row`, from the same per-tile scenery chunks that are fetched ahead while driving and cached per route.
- Poly Haven CC0 tree models processed to three LODs by a documented Blender script and committed as small GLBs under `assets/openworld/trees/` (or kept in a user cache if Struan prefers a smaller repo).

**Implementation.**

- Add `openworld/vegetation.rs`, enable Bevy glTF (pinned to Bevy 0.20.1), add asset files and `assets/openworld/LICENSES.md`, and extend the tile builder.
- Implement deterministic scatter, species selection, clear zones (track, water, roads, buildings, platforms, steep/rock/urban), individual trees, tree rows, and LOD selection.
- Use merged billboards for far trees; near 3D trees share meshes/materials. Use existing wind sway only on near trees if the count is low.
- Add tree counts by species/LOD and clear-zone skips to the content report.

**Tests.**

- Scatter determinism across runs.
- No candidate tree inside a clear zone; tree row spacing; individual-tree tag priority.
- LOD count caps for Low/Medium/High; billboard mesh has two triangles per cross quad; no cone/sphere placeholder is spawned by the Open World module.
- Check that tree root Y is within a small tolerance of terrain height.
- Manual: screenshots at a wood edge, a lineside tree group, and a city park. Inspect silhouette, alpha edges, and shadow/overdraw cost. Compare with the previous stages to ensure open-country tiles without woods stay light.

**Risks.**

- The raw Poly Haven trees are far too heavy. Do not commit raw downloads; only processed LODs.
- Alpha-tested foliage can be expensive at 4K or with heavy TAA. Tune 3D radius, billboard share, and alpha test threshold on the RX 7600.
- CC0 does not require credit, but keep full asset provenance so the project can prove every file source.

### Stage 6 — `stage-ow-6-bridges-tunnels-junctions`: structures and route choice at junctions

**Goal.** Show bridges and tunnels correctly, and let the player choose a route through a junction on the map screen before driving.

**Data/source.**

- OSM `bridge`, `tunnel`, `layer`, `maxspeed`, `usage`, `service`, `electrified`; rail graph junctions and parallel edges. These tags are in the track corridor data from stage 2 and the rail preview from stage 1.
- CC0 masonry/steel textures; code-built bridge modules and tunnel tubes.

**Implementation.**

- Add `openworld/structures.rs`; add `TrackSpan`/`TrackSpanKind` to `TrackPath` or `OpenWorldRouteData`; add span data to the alignment geometry.
- Bridge: deck, parapets, abutments, piers when long; do not cut terrain under the deck; keep water below the deck.
- Tunnel: portal, lining tube, natural terrain over the tunnel, dark interior; reuse existing headlight/cab light and fog.
- Junctions: path search returns up to 2–3 sensible paths between the chosen points. The map screen's route panel shows "via" choices (loop, main, branch). Choosing one highlights that path and updates the length. The selected path is stored in `OpenWorldSelection` and built into the `TrackPath` at **Start Driving**. Stage 1 shows only the best path; this stage adds the choice.
- Render non-selected connected tracks within 700 m as background rails only. Mark them as non-drivable in the report.
- Speed limits come from OSM `maxspeed`; stations are already populated. Add optional overhead line poles/wires where `electrified=contact_line` is mapped. Keep signalling off or clearly labelled as game-only; do not fake real signal aspects.
- Do not implement live switching yet; design the data so stage 7 can pass an alternate full path to a rebuild.

**Tests.**

- Bridge span: terrain under span is natural, not rail-shelf; deck sits at rail top; abutment returns to corridor blend.
- Tunnel span: terrain over tunnel is natural; portal at both ends; no open-sky hole along the tube.
- Junction path choice: two alternatives start/end at the same points and differ only after the junction; route length, preview highlight, and stations are recalculated. Choosing a via changes the `OpenWorldSelection` and route-id, so the cache is kept separate per via.
- Speed limit conversion (`60 mph` → 96.6 km/h; bare `80` → 80 km/h; missing → 80 assumed).
- Manual: on the Glasgow demo (or another line with two sensible paths), choose a "via" route on the map, press Start Driving, and check the driven path matches the highlight. Take screenshots at a bridge, tunnel, and junction. Check no floating track and no terrain cutting through a bridge.

**Risks.**

- OSM bridge/tunnel tags can be incomplete. The game must show what was simplified rather than guessing structures.
- A bridge or tunnel mesh can look worse than plain track if over-detailed. Keep the shapes simple, with good materials and correct terrain.
- The rail graph may have ambiguous parallel edges. Let the user pick "via" when the difference is significant; otherwise choose the best and report the alternative.

### Stage 7 — `stage-ow-7-live-switch-offline`: live junction switch, save, offline replay, cache controls

**Goal.** Add the features that surround the now-working map-to-drive flow: change to the other branch at a junction before the divergence, save and resume, replay a driven route offline from its cache, and use a local or regional PBF file when the network is not available.

**Data/source.**

- Existing route cache and map cache from stages 1–6.
- Optional Geofabrik region index `index-v1-nogeom.json` and region PBFs for the offline fallback.
- No new map screen or picker; the map, start/end, train, and Start Driving flow from stages 1–2 stay the same.

**Implementation.**

- **Saved routes and cache panel** on the map screen (for example a collapsible "Saved routes and cache" section): list route folders with start/end names, data date, cache size, and how many scenery chunks are cached; **Use this route** sets the pins and opens the normal preview; **Clear this route** deletes only that route folder after a size prompt; **Clear map cache** clears the preview and search cache. A **Refresh data** button clears the selected route's OSM chunks so the next load fetches fresh data. Show disk usage and confirm before delete.
- **Offline replay:** if every needed chunk for a driven route is cached, the route loads and drives with the network blocked. If some chunks are missing, the map panel says how many, and the game fetches them when the train reaches them (or stays terrain-only with the clear note). A partial cache is never shown as complete.
- **Offline fallback:** add "Use local .osm.pbf..." to the map screen or Settings. Read it with `osmpbf`, extract only the rail data and scenery chunks for the chosen route, and write them into the normal route cache. Add an optional "Download region file..." action that looks up the region in `index-v1-nogeom.json`, shows region, URL, size, licence, and progress, downloads atomically, and extracts only the chosen corridor. Region download is never automatic. An "Anywhere" picker remains on the map.
- **Cache versioning:** bump `ROUTE_CACHE_VERSION` when chunk layout or feature parsing changes; old route folders show "rebuild needed" and are not loaded.
- **Save/resume:**
  - Bump `SaveData` to version 2 with optional/serde-default fields: `session_kind`, `openworld_start`, `openworld_end`, `openworld_via`, `openworld_route_id`, and source dates.
  - `decode` accepts version 1 as a route save and converts it to the default `Routes` session. Version 2 is required for Open World saves.
  - Resume sets the saved start, end, via, and train, then loads through the same Open World loader. It works only if the route cache and layout version still exist; otherwise show "route data changed, cannot resume" and keep the save file intact. The map selection is restored so the player can press Start Driving again.
- **Live junction switch (design):**
  - Precompute the alternate full `TrackPath`s for sensible "via" options at junctions on the selected route. Store them in `OpenWorldRouteData`.
  - If the train is before the divergence `s`, switch by rebuilding the track with the alternate alignment and preserving `TrainState` fields, like `prepare_session` does with `TrainReloadKeep`. If the train is at or past the divergence, refuse with a clear message ("too late to change this junction") rather than moving the train.
  - The switch keeps the same start and end and the same route cache folder where possible; scenery chunks are shared by tile, so a switch does not refetch the whole world. This is a route switch, not a full signalling model. Say so in the UI/help.

**Tests.**

- Saved route list reads the cache; clear route removes only that route; clear map cache removes only map preview/search data; delete needs confirmation; a partial cache reports missing chunks correctly.
- Geofabrik index lookup for a bbox in Scotland and a bbox outside all regions (injected JSON fixture); region download cache hit/miss, atomic rename, cancel, and size shown (fake transport; no live network in tests).
- Local PBF fixture extracts rail and scenery chunks into the route cache; a corrupt or unreadable PBF returns an error and leaves the old cache intact.
- Offline replay: with a warm cache and the HTTP fake set to fail, the route loads and drives; with one chunk missing and HTTP failing, the tile shows terrain-only and the missing chunk is reported, not invented.
- Save v1 still loads as a route save; Open World v2 save round trip restores start/end/via/train; changed cache version or missing route folder refuses resume safely.
- Live switch only before divergence; after divergence it refuses and does not change `s_front`. Switching shares cached chunks by tile.
- Manual: drive the Glasgow route through the map, save mid-run, quit, resume and finish. Block the network and replay the fully cached route. Clear a route cache and rebuild. Use a local PBF for a small area outside Scotland to prove the offline fallback. Try a live junction switch before and after the divergence.

**Risks.**

- Region files can be hundreds of MB or several GB. Show the size before download, allow a local file, and make it clear that this is optional fallback data, not the default corridor fetch.
- Scanning a full region PBF takes time. Extract only the chosen corridor/chunks on a worker thread with progress, and cache the result.
- Live switching touches `TrainState` and the track resource. Keep the same pattern as `prepare_session` does with `TrainReloadKeep`, and test both before/after divergence and saved position.
- Old saves and old caches must not crash the game after data format changes. Version both and refuse safely with a clear message.

### Stage 8 — `stage-ow-8-rolling-stock-credits`: open trains and final credits

**Goal.** Give the player a clear choice of licence-checked trains and finish the credit/licence surface.

**Data/source.**

- Existing five CC0 trains.
- Optional third-party OpenRails rolling stock in the cache, starting with the CC0 SD40-2 test.
- Full licence register in `assets/openworld/LICENSES.md` and `CREDITS.md`.

**Implementation.**

- Extend the train selector on the map screen in `menu_openworld.rs`; keep using `TrainCatalog` and `Settings::selected_train`. Loaded third-party trains appear in the same list, before **Start Driving**.
- Add "Load rolling stock folder..." which reuses `openrails::load_folder` only for trains from a chosen/cache folder. Show the licence text and source before adding. Do not load routes from that action.
- Add a licence gate for model packs: `LICENSE`/`README` must state a recognised licence; store a `.ron` sidecar with name, author, source, licence, and allowed use. Refuse unclear packs.
- Add full Open World credits to the pause report and the map screen: OSM/ODbL, Nominatim, Overpass, Geofabrik (when a region file is used), Copernicus notices, Natural Earth, Poly Haven, any CC-BY/GPL/CC0 model credits, and crate credits in `CREDITS.md`.
- Optional: a train picker preview showing the selected train's consist length and gauge compatibility (standard only).

**Tests.**

- Licence strings exist in `CREDITS.md` and the Open World credit constants.
- Rolling stock folder load adds trains but no routes; a folder with no licence metadata is refused.
- Built-in train selection still works with no OpenRails folder set.
- Manual: import the CC0 SD40-2 into the cache, drive the Glasgow demo with it, and check shape/texture loading and the content report. Check that no model file is in the repository and `CREDITS.md` records it.

**Risks.**

- Most OpenRails community models have unclear or restrictive licences. The safe default is "refuse" unless the licence is explicit.
- Model shapes can be heavy or have broken textures. Reuse the existing magenta checker fallback and report; do not hide it.
- Importing `.eng`/`.s` trains must not create a route or change OpenRails route loading.

### Stage 9 — `stage-ow-9-perf-proof`: measure, tune, and prove

**Goal.** Confirm the budgets on Struan's RX 7600 and prove no regression to OpenRails routes.

**Data/source.** No new source data. Use the cached Glasgow demo, a longer route (30–50 km if available in OSM), and the built-in/OpenRails sample routes for regression.

**Implementation.**

- Add a small diagnostic overlay or log summary (open with a debug key or always in the content report): frame ms, loaded tiles, 3D tree count, billboard count, building count, VRAM if available, tile build ms.
- Tune only the Open World density/LOD constants and material sizes. Do not change OpenRails constants or visuals except for a shared atmosphere bug fix proven by regression screenshots.
- Final README section: how to use the map to pick any real line, where cache lives, how to delete it, offline replay, credits, known limits of OSM/DEM, and the fact that Crieff has no current railway.

**Tests/proof.**

- Full `cargo fmt --all --check`, `cargo check --all-targets`, `cargo test`.
- OpenRails regression: load the built-in routes, `assets/openrails/SampleLine`, and at least one real OpenRails route on Struan's machine. Screenshot before/after stage 9. No visual or loading changes allowed.
- Open World benchmark on the RX 7600 at 1080p and 1440p, Low/Medium/High. Record average and 1% low frame time, VRAM, active tiles, and max tile build time.
- Long-drive streaming test: drive the full demo (and a 30 km+ route if available) at the line limit; stop at checkpoints; confirm no tile hole, no memory growth, no hitch over 50 ms after warm cache, and stable entity counts.
- Clean cache test: delete cache, regenerate from source, and compare track length, station count, and object counts with the previous build (deterministic within tolerances).

**Risks.**

- The RX 7600 may miss High at 1440p because of the existing SSR/TAA stack, not only Open World. Report the measured cost of Open World separately from the engine baseline; tune Open World first, do not silently lower OpenRails quality.

---

## 11. Test route, automated tests, and proof

### 11.1 Demo route: Glasgow Central to Paisley Gilmour Street

Why this route:

- It is a real passenger railway in OSM, not a dismantled line.
- About 11–12 km by rail. Long enough to exercise streaming and multiple tiles, short enough for a demo.
- Two major stations with known coordinates: Glasgow Central (55.8583132, −4.2584361) and Paisley Gilmour Street (55.8473867, −4.4242818).
- It has multiple tracks, junctions, urban buildings, roads, and water crossings. It tests track selection, station/platform projection, city scenery, and bridges better than a rural branch.

It is not a claim that every OSM way or platform on the corridor is mapped perfectly. The generator must report gaps, assumed gauge/speed, and simplified spans. If the graph fails to connect the two stations, fix the graph rules using OSM data, not by adding fake connectors.

### 11.2 Crieff note

Crieff lost its railway in 1964. Current public information says there is no railway station or active line in Crieff; the old Crieff–Comrie track bed is used in part for paths. OSM should have disused/dismantled railway tags there, not active `railway=rail`.

Therefore the Open World generator must ignore `railway=abandoned`, `disused`, and `dismantled` for driving. If Struan wants to drive the old Crieff route, that is a separate decision: either use a real heritage/preserved line from a proper source, or add an explicitly labelled "historic alignment" feature that does not pretend to be a current OSM railway. Do not make it silently from dismantled OSM ways.

### 11.3 Automated test plan

All `cargo test` tests use synthetic, self-made fixtures and a temp `LINUX_TRAINSIM_OPENWORLD_DIR`. No test downloads OSM, DEM, or models. Small fixture files for Overpass JSON, Nominatim JSON, OSM XML, and PBF are CC0 test data and are not real OSM data. All HTTP calls go through an injected transport in tests.

Test groups:

1. **Map view, search, fetch, and projection**
   - lat/lon → local metres round trip within 1 cm for a 50 km baseline; Web Mercator and screen-pixel round trips within 1 pixel; pan bounds and zoom limits.
   - map click snaps to the nearest station or rail line and reports the snap distance; a click with no rail nearby gives the "no railway near point" warning.
   - Nominatim fixture parse, explicit-search only (no request per key press), cache hit/miss, and clear error when offline with no cache.
   - Overpass fixture parse (`out geom` ways and relations); one request at a time; backoff on 429/504; User-Agent set; raw cache hit/miss; no request for a tile entirely over open sea.
   - bbox filtering keeps only touching ways and relations.
   - PBF reader handles nodes, ways, relations, tags, and missing nodes with a clear error; a corrupt PBF leaves the old cache intact.
   - cache version/source hash invalidation.
   - route preview: connected path with about length, disconnected warning, no-rail warning, non-standard-gauge warning, no straight-line fake route.
2. **Rail graph and path**
   - main line, passing loop, two parallel tracks, siding, yard, gap, unsplit crossing, shared node, `tracks=2`, `gauge=1000`, `abandoned`, `tram`, `bridge`, `tunnel`.
   - path chooses the main line; disconnected endpoints return an error; a siding is not chosen unless it is an endpoint; snap distance is reported; the preview and the final route use the same path choice and warnings.
3. **Alignment**
   - straight, circular arc (compare with `advance`), S-curve, noisy polyline, sharp corner; smoothing deviation stays within limits.
   - heading/curvature finite; no self-intersection; endpoints fixed.
   - `TrackPath::from_alignment` yields valid `length`, `step_len`, `sample`, `nearest_s`, `speed_limit_at`, `next_station`.
   - a train runs from start to end with the existing `step_physics` on a flat and on a 2% grade.
4. **Vertical profile and DEM**
   - synthetic ramp, hill, valley, and 100 m spike; median rejects the spike; grade stays within limit; clipping is reported.
   - bridge holds deck; tunnel constant grade; no NaN.
   - corridor cut/fill shelf and blend as described.
5. **Terrain tiles and on-demand chunks**
   - shared-edge vertex positions match exactly; normals from final mesh.
   - land-use priority: water > urban > wood > farm > heath > grass; slope pushes rock.
   - water level below shore; water mesh does not cross bridge deck.
   - scenery chunk is requested only when its tile enters the ahead window; a late chunk builds terrain first and rebuilds the tile when the data arrives; a 50 km simulated drive keeps loaded tiles and pending requests bounded; a warm cache makes no HTTP request.
6. **Roads**
   - widths, fallback widths, tunnel skip, bridge deck, level crossing, tile clipping.
7. **Buildings and stations**
   - polygon with hole, gable/hip/flat roof, fallback height count, no building on track, platform side/range, merge count.
8. **Vegetation**
   - deterministic placement; clear zones; species from `leaf_type`/species; individual tree priority; no placeholder cone/sphere call; LOD counts.
9. **Mode separation**
   - with `SessionKind::Routes`, the OpenRails path and `RouteCatalog` behave exactly as before (existing tests plus one smoke test that `prepare_session` picks the same route).
   - with `SessionKind::OpenWorld`, `RouteFolder`/`TerrainTiles`/`RouteWorldIndex` remain empty and OpenRails streamers return early.
   - `RouteCatalog` contains no Open World areas.
10. **Save, cache, and menu**
    - v1 save still loads as a route save; v2 Open World save round trip restores start, end, via, and train; wrong route/cache version refuses resume safely.
    - menu cycling stays in range; **Open World Mode** opens the map; Back returns to the same main menu; train selection updates `selected_train`; Start is disabled until start, end, valid route, and train are ready; no crash with an empty shortcut list.
    - route cache delete removes only that route; map cache delete removes only preview/search data; a saved route list reports missing chunks correctly; cache size is shown before delete.
    - credit constants exist and match `CREDITS.md` key lines (OSM/ODbL, Nominatim, Copernicus, Natural Earth).
11. **Manual/real-data checks (not in `cargo test`)**
    - On Struan's machine, use the live map screen and network access to build and drive the Glasgow selection, then a second real line outside Scotland. Record `/tmp` screenshots outside the repo. No pre-made cache is placed in the repo.

### 11.4 Screenshot and proof checklist for Struan

Use the real Glasgow demo on the RX 7600, High quality at 1920×1080 unless stated. Name screenshots in a temp folder outside the repository; do not commit them.

- [ ] Main menu shows the **Open World Mode** button. The routes list, OpenRails routes, and their look are unchanged.
- [ ] Pressing **Open World Mode** opens a full-screen map with pan and zoom, search, the start/end panel, the train list, and the ODbL, Nominatim, Natural Earth, and Copernicus credit lines.
- [ ] Search "Glasgow Central" and "Paisley Gilmour Street"; choose each as a start or end (or click the map). The pins snap to the railway, the route highlights the real OSM railway line, and the panel shows about 11–12 km and the station count.
- [ ] Pick two points with no railway or no continuous rail path (for example across water). A clear warning appears, no straight fake route is drawn, and **Start Driving** stays disabled.
- [ ] The train list is on the same map screen. Choose a train, press **Start Driving**, and see that same train in the cab.
- [ ] Loading after Start shows short steps only: rail corridor fetch/read, DEM tiles that touch the route, start tiles. A cold cache shows progress and does not freeze the window. A warm cache reaches the cab in under 10 s.
- [ ] Network log and cache folder show that only the chosen corridor, DEM tiles for that route, and the tiles ahead are fetched. No whole-country file and no world is downloaded before Start.
- [ ] Cab view leaving Glasgow Central: rails are at the correct gauge, the track sits on ballast and ground, and the HUD shows a speed limit (and the report says whether it is mapped or assumed).
- [ ] Chase or overhead view at a station: platform is on the correct side, at platform height, and the station building is an OSM footprint (or there is no building if OSM has none).
- [ ] City view: buildings are OSM footprints with roofs, not boxes dropped on the track; roads meet the ground; no building or tree stands in the track corridor.
- [ ] Woodland or lineside view: trees are real trunk-and-leaf LOD trees or billboards, not green cones or spheres. Near trees do not flicker or show square alpha boxes.
- [ ] Water view: river/canal/lake surface is below the bank, does not float above the ground, and shows the water ripple look.
- [ ] Bridge view: deck and abutments are visible; terrain is not cut to rail level under the bridge; water stays below the deck.
- [ ] Tunnel view (if present on the route or a second test area): portals are closed, terrain covers the tunnel, and the interior is dark with headlight illumination.
- [ ] Pause → Content report → Open World: start/end names, source service and date, cache path, fetched corridor chunks, DEM tiles, loaded and freed tile counts, fetch/build ms, skipped objects, assumed gauge/speed. No hidden failure.
- [ ] Drive the full line at line speed: tiles are generated ahead of the train and freed behind it. No missing tile, no hole at the horizon, no sudden pop larger than one tile boundary, and no memory growth after the first full loop. The report's loaded tile count stays bounded. On the RX 7600, the benchmark log shows the frame budget from section 9, or the exact shortfall.
- [ ] Pick a second real line outside Scotland through the same map (start, end, train, Start Driving) and drive it. This proves the mode works for any real OSM line, not only the demo.
- [ ] After a full drive, turn the network off and use the same route again from the map. The cached route loads and drives offline. If a chunk is missing, the panel says so and the tile stays terrain-only instead of inventing scenery.
- [ ] OpenRails regression: built-in route, sample OpenRails route, and one real OpenRails route load and look the same as before the Open World branch. Include the screenshot comparison in the stage report.
- [ ] Cache is outside the repo. `git status` shows no OSM, DEM, PBF, or model data. The route cache folder can be deleted from the game and rebuilt on demand.

---

## 12. Uncertain points and short decisions for Struan

1. **Crieff.** There has been no railway in Crieff since 1964, and OSM has only dismantled/disused track there. Recommendation: use Glasgow for the real demo and do not make drivable track from `railway=dismantled`/`disused`. Do you agree, or do you want a clearly labelled "historic alignment" mode as a separate feature later?
2. **On-demand network source.** Recommendation: fetch small rail and scenery chunks from the public Overpass API, and search from Nominatim, only as needed and cached on the machine. The first drive of a new corridor then needs internet, and the public services can be slow or rate-limited. A local `.osm.pbf` and an optional Geofabrik region file are the offline fallback (stage 7). The alternative is to download a whole region PBF first (Scotland about 316 MB, larger regions more), which gives fewer requests but downloads far more than the chosen corridor. Is the on-demand default acceptable?
3. **Junctions.** Recommendation: choose the route through a junction on the map screen before driving; live switching is stage 7 and only before the train reaches the divergence. Other lines are background rails. Is this enough for the first Open World release?
4. **DEM choice.** Recommendation: Copernicus GLO-30 for all areas, even though it is a surface model that needs smoothing. Download only the 1° tiles that touch the chosen route (usually one to four, about 40 MB each). Do you want OS Terrain 50 (UK-only, Open Government Licence, bare-earth) as an extra option for Scotland later?
5. **Rolling stock.** Recommendation: use the five CC0 built-in trains for the first release, chosen on the map screen. Add an optional cache-based loader for licence-checked OpenRails trains, starting with the CC0 SD40-2 as an import test; do not bundle it without your approval. Do you want any model bundled in `assets/` instead?
6. **Shipped map and scenery assets.** Recommendation: ship the small Natural Earth map basemap plus processed CC0 tree GLBs and 1K/2K CC0 PBR textures under `assets/openworld/` (target under about 100 MB total, trees under about 30 MB), with a documented Blender/Python build script and licence register. Is that repository size acceptable?

---

## 13. References read for this plan

### Repository code (stage-10, 517926ee)

- `AGENTS.md`, `README.md`, `CREDITS.md`, `Cargo.toml`.
- `src/main.rs`, `src/world.rs`, `src/world_build.rs`, `src/world_openrails.rs`, `src/world_util.rs`, `src/world_tests.rs`.
- `src/route.rs`, `src/openrails.rs`, `src/openrails_track.rs`, `src/openrails_world.rs`, `src/openrails_tests.rs`.
- `src/menu.rs`, `src/menu_ui.rs`, `src/menu_actions.rs`, `src/menu_tests.rs`, `src/settings.rs`.
- `src/trains.rs`, `src/train_shape.rs`, `src/drive.rs`, `src/save.rs`, `src/content.rs`, `src/topology.rs`.

### OpenRails source (commit 72d111c)

- `Source/Orts.Formats.Msts/TrackSectionsFile.cs` — `TrackSection`, `SectionSize`, `SectionCurve`, `RouteTrackSection`.
- `Source/Orts.Formats.Msts/TrackDatabaseFile.cs` — `TrackNode`, `TrVectorNode`, `TrJunctionNode`, `TrVectorSection`, `TrackDB`.
- `Source/RunActivity/Viewer3D/World.cs` — `World.Load`, tile change, `Mark`/`Sweep` asset lifetime.
- `Source/RunActivity/Viewer3D/Terrain.cs` — `TerrainViewer.Load`, `TerrainTile`, `TerrainPrimitive`, 16×16 patches, low-resolution distant tiles, elevation/normal lookups.
- `Source/RunActivity/Viewer3D/Scenery.cs` — `SceneryDrawer.Load`, `WorldFile`, `SharedStaticShapeInstance`, model instancing for repeated shapes.
- `Source/RunActivity/Viewer3D/Forest.cs` — `ForestViewer`, `ForestPrimitive`, tree placement with track/road clear distance and `RemoveForestTreesFromRoads`.
- `Source/RunActivity/Viewer3D/Terrain.cs` and `World.cs` were also used for the tile-window and terrain-patch approach.

### Data and licence references

- Natural Earth map data (public domain): `https://www.naturalearthdata.com/`, 1:50m land, lakes, and country boundaries.
- Nominatim search service and usage policy: `https://nominatim.openstreetmap.org/`, `https://operations.osmfoundation.org/policies/nominatim/`.
- Overpass API and usage policy: `https://overpass-api.de/`, `https://wiki.openstreetmap.org/wiki/Overpass_API`.
- OpenStreetMap copyright and ODbL: `https://www.openstreetmap.org/copyright`, `https://opendatacommons.org/licenses/odbl/`.
- Geofabrik (optional offline fallback) Scotland download: `https://download.geofabrik.de/europe/united-kingdom/scotland/` — PBF about 316 MB, daily updates, ODbL 1.0. Index: `https://download.geofabrik.de/index-v1-nogeom.json`.
- OpenStreetMap wiki: `Railway_stations`, `Key:railway`, `Key:gauge`, `Key:bridge`, `Key:tunnel`, `Forest`, `Key:landuse`, `Key:natural`, `OpenRailwayMap/Tagging`, `Speed_limits`.
- Copernicus DEM: `https://dataspace.copernicus.eu/explore-data/data-collections/copernicus-contributing-missions/collections-description/COP-DEM`; `https://registry.opendata.aws/copernicus-dem`; `https://copernicus-dem-30m.s3.amazonaws.com/readme.html`.
- OS Terrain 50 (optional): `https://docs.os.uk/os-downloads/height-and-imagery/os-terrain-50/os-terrain-50-overview`; Open Government Licence v3.0.
- Poly Haven licence (CC0): `https://polyhaven.com/license`; example tree assets `https://polyhaven.com/a/pine_tree_01`, `https://polyhaven.com/a/fir_tree_01`, `https://polyhaven.com/a/tree_small_02`.
- CC0 OpenRails SD40-2: `https://github.com/superheatedsteam/generic_SD40-2` (CC0-1.0; README notes incomplete model/physics/sound).
- Crieff railway history: `https://en.wikipedia.org/wiki/Crieff`; RailScot Crieff pages; local reports on the dismantled Crieff–Comrie alignment.
- Glasgow Central and Paisley Gilmour Street station coordinates: Nominatim lookup on 2026-12-21; route facts from public station/line references.
- Rust crate licence checks on crates.io / upstream Cargo.toml: `osmpbf` (MIT OR Apache-2.0), `geo` (MIT OR Apache-2.0), `earcutr` (ISC), `ureq` (MIT OR Apache-2.0), `petgraph` (MIT OR Apache-2.0), `tiff` (MIT), Bevy 0.20.1 (MIT OR Apache-2.0). `serde_json` is part of the existing serde/Bevy ecosystem; confirm its exact version and licence when adding it. Confirm exact versions and licences in the stage that adds each crate.

---

## 14. Brief update — December 2026 (single `open-world` branch)

This section updates the plan above to Struan's latest brief. Where this
section differs, this section wins.

### 14.1 Branch and stage order

All work lands on one branch, `open-world`, cut from GitHub `main` at
`be8707d` (22 December 2026). Nothing goes into `main`. Work is committed and
pushed in small logical commits so the branch always holds the latest working
state. Other branches (`pennine-hud`, `cab-look-fixed`, `bnhs-bridges`,
`wheels-turn`, ...) are never merged.

The stages are done in this order, and the Renderer Plan jobs run alongside
them:

| Stage | Work | Renderer Plan jobs alongside |
| --- | --- | --- |
| (a) | OpenRails isolation (`src/openrails/`) and Open World module skeleton | none (protect OpenRails look) |
| (b) | Map screen and **Open World Mode** button, live OSM/DEM data layer, rail graph, route preview | Job 0 baseline frame-time check |
| (c) | Live corridor fetch, DEM terrain, real OSM track, Stirling to Dunblane drivable with the Pendolino in cab view | none |
| (d) | Photoreal renderer: real trees and vegetation with wind sway, PBR ground, physical sky and sun, shadows, route surfaces, water, buildings | Jobs 1, 2, 3, 4, 5 |
| (e) | Polish, frame-time tuning at 1080p High and 1440p High, second line outside Scotland | Job 6 |

### 14.2 Changes from sections 1 to 13

- **Test corridor:** Stirling to Dunblane in Scotland, not Glasgow Central to
  Paisley. Two real stations (Stirling, Dunblane), real electrified standard
  gauge line (about 10 km by rail), platforms, station buildings and scenery.
  The second proof line is outside Scotland (for example a real line in
  northern England).
- **Crieff:** Crieff has no railway. The mode must never invent a drivable line
  there. Disused, dismantled and abandoned tracks are never drivable.
- **Trains:** the built-in Pendolino (Class 390), HST, Class 66 and Class 58
  are available. The Class 390 is allowed on electrified lines. A
  licence-checked OpenRails rolling stock path can come later if it fits.
- **Look:** Open World aims at photoreal (better than real life where
  possible): licence-cleared CC0 textures and models (textures.com is not
  allowed; use CC0 sources such as Poly Haven), PBR materials with normal and
  roughness maps, real trees with trunks, branches and leaf cards that sway in
  the wind, swaying grass, physical sun and sky by time and place, environment
  light, shadows, fog, bloom, colour grading, tone mapping and good
  anti-aliasing. Wind is a described feature: trees, grass, bushes and signs
  move in it. Frame-time measurement is part of the build.
- **Isolation:** OpenRails route and train code lives in `src/openrails/`.
  OpenRails routes keep their own sky, textures, colours and look; our work
  there is limited to accuracy fixes. Open World has its own code path and
  visual freedom.
- **Cache:** the local cache stays small. Only the corridor and tiles a few km
  ahead are fetched; tiles behind are freed. No OSM, DEM, model or texture
  data is committed to the repository.

### 14.3 Shortcut pins

`assets/openworld/areas.ron` holds the Stirling to Dunblane shortcut (start
Stirling station, end Dunblane station). A shortcut only moves the pins. The
route, train choice, preview and **Start Driving** gate stay the same.
