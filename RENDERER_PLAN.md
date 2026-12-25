# Renderer plan

Status: plan only. No code changes. This document was written on branch
`renderer-plan`, cut from `main` at `b3365ae`.

Goal (Struan): a better renderer for linux-trainsim. The game is Rust, Bevy
0.20.1 and Vulkan on Linux. It must load real OpenRails / MSTS routes and
trains (`.s` shapes, `.ace` textures, `.w` world files, `.t` terrain) and must
look close to real life, to keep up with Train Sim World. It must hold 60 fps
at 1080p High and 45 fps at 1440p on a Radeon RX 7600 8 GB.

All line numbers below refer to `main` at `b3365ae`.

---

## 1. What the renderer does now

### 1.1 Bevy version and features

`Cargo.toml` pins Bevy `=0.20.1` with `default-features = false`. The enabled
features are `std`, `async_executor`, `multi_threaded`, `bevy_asset`,
`bevy_log`, `bevy_state`, `bevy_winit`, `x11`, `wayland`, `3d_bevy_render`,
`2d_bevy_render`, `ui_bevy_render`, `bevy_audio`, `wav`, `bevy_ui_widgets`,
`bevy_picking`, `default_font`.

In Bevy 0.20.1, `3d_bevy_render` pulls in `3d_api` (`bevy_light`,
`bevy_pbr`, `bevy_mikktspace`, `ktx2`, `smaa_luts`, `tonemapping_luts`,
`zstd_rust`, `png`, `hdr`), plus `bevy_core_pipeline`, `bevy_anti_alias`,
`bevy_gltf`, `bevy_post_process` and `gltf_animation`.

So the engine already contains, but the game does not use:
SMAA, FXAA, bloom, depth of field, motion blur, atmospheric scattering,
volumetric fog, colour grading and the glTF loader. It does use TAA,
ktx2/zstd and the tonemapping LUTs provided by `3d_api`.

Not enabled: `bevy_solari` (hardware ray tracing), `dlss`,
`bluenoise_texture` (needed for generated environment maps), `dfg_lut`,
`area_light_luts`.

### 1.2 Render path

1. The game starts with a 1280x720 window (`src/main.rs`). No present mode,
   vsync or frame cap is set, so Bevy's default (auto vsync) applies.
2. In `world::setup_world` (`src/world.rs:300`) the game builds the world
   and spawns the main 3D camera (`src/world.rs:502-533`). The camera uses
   `OpenRailsProjection`: a perspective camera (FOV 52 deg, near 0.1 m, far
   12 km) whose clip-space X is mirrored (`src/world.rs:40-84`). This gives
   the OpenRails view without changing world data.
3. Because X is mirrored, triangle winding is reversed. Every
   `StandardMaterial` and `TerrainMaterial` is forced to `cull_mode: None` by
   `openrails_frame::enforce_two_sided_materials` (`src/openrails_frame.rs`).
   Everything is drawn double-sided.
4. `upscale::setup_upscale` (`src/upscale.rs:240`) puts the 3D view on an
   off-screen `Rgba8UnormSrgb` image, adds a second 2D camera (order 1) and
   a full-screen quad. The quad runs the FSR 1 shader (`src/shaders/fsr.wesl`,
   EASU + RCAS) and the HUD draws on the 2D camera at native resolution.
5. The `MainCamera` render target is sized to `window / fsr_render_scale`:
   Low 2.0x (50 %), Medium 1.7x (59 %), High 1.5x (67 %) per axis
   (`src/settings.rs:62-75`). At 1080p High the 3D pass renders at 1280x720;
   at 1440p High it renders at 1707x960. A negative mip bias is added to
   compensate (`src/upscale.rs:133-140`).
6. The scene is drawn in one forward pass with Bevy's `StandardMaterial`
   PBR shader. Terrain uses one extended material,
   `ExtendedMaterial<StandardMaterial, TerrainOverlay>`
   (`src/terrain_overlay.rs`, `assets/shaders/terrain_overlay.wesl`), which
   only replaces the fragment shader.
7. World geometry is streamed in tiles around the train and rebuilt when
   the window moves (`world::stream_world_window`, `world::stream_world_scenery`,
   `world::stream_openrails_world`). System order is in `src/main.rs:529-563`.

### 1.3 Lighting model

- One `DirectionalLight` for the sun or moon (`src/world.rs:369-390`).
  Day illuminance is 34,000 lx; night is a weak blue moon at 1,400 lx
  (`src/environment.rs:169-190`). Colour, direction and strength follow the
  time of day and weather in `environment::look_with_route`
  (`src/environment.rs:101-317`).
- One `GlobalAmbientLight` (flat sky fill): brightness around 4,600 in day,
  colour from the route `.env` or a default blue-white
  (`src/environment.rs:192-205`, `src/main.rs:408-412`). This is a constant
  fill, not image-based lighting. Metals and shiny paint have nothing
  detailed to reflect except SSR where enabled.
- Two `SpotLight` headlights (`graphics::setup_effects`,
  `src/graphics.rs:371-445`). They are off at midday and bright at night.
  Shadow maps on the headlights are High quality only.
- Lineside and station lamps are emissive materials only (`NightLamp`,
  `src/environment.rs:612-620`). They do not light the ground.
- Materials are Bevy `StandardMaterial` (metallic-roughness PBR, GGX
  specular). There are no environment maps, no light probes, no point lights
  in the world, no light shafts, no volumetric fog, and no baked lighting.
- Plants in OpenRails shapes are faked: the diffuse texture is reused as
  both base colour and emissive texture, and the emissive gain is changed by
  day/night (`src/world_openrails_p2.rs:433-491`,
  `src/environment.rs:578-592`). This is an OpenRails-like flat ambient
  trick, not real lighting.

### 1.4 Materials and textures

- Procedural base-colour + normal maps are generated at startup in
  `graphics::make_textures` (`src/graphics.rs:222-302`) for ballast, rail,
  sleeper, grass, gravel, concrete and water. Size is 64 / 128 / 256 px for
  Low / Medium / High. Only these built-in surfaces get a normal map and
  real roughness values.
- All textures are RGBA8. Mip chains are built on the CPU
  (`src/texture_util.rs`); anisotropy is 1 / 4 / 8. No GPU compression (BC7
  etc.) is used. ACE/DDS files decode to RGBA8 in memory.
- OpenRails `.s` shapes (`src/shapes.rs`, `src/world_openrails_p2.rs`):
  distance level 0 only, `indexed_trilist` primitives only, one mesh and
  one material per shape material group. Each texture becomes one shared
  `StandardMaterial` keyed by route folder and texture name
  (`shape_material_for_texture`, `src/world_openrails_p2.rs:413`).
- OpenRails materials use the diffuse texture only. Roughness is fixed
  (0.76 normal, 0.82 plants), metallic is 0, there are no normal maps, no
  roughness maps, no ambient occlusion maps, no surface-class handling
  (brick, ballast, glass, steel all get the same shading). Materials with
  alpha get `AlphaMode::Mask(0.35)`; plants and roads do not cast shadows
  (`src/world_openrails_p2.rs:430-486`).
- Missing or unreadable textures draw a magenta/grey checker
  (`placeholder_shape_material`, `src/world_openrails_p2.rs:526`). Keep this.
- OpenRails terrain (`src/world_openrails_p2.rs:110-190`,
  `src/world_openrails_p3.rs:520-740`): the tile is split into two groups
  (flat ground, steep rock) and drawn with the `TerrainMaterial` overlay:
  route TERRTEX base texture multiplied by a tiled `microtex` overlay, with
  a live snow blend. There is no normal map on terrain, and the "rock"
  material is the same material with a tiny dark tint (the rock split is
  currently disabled with `let _ = avg` at `src/world_openrails_p3.rs:661`).
  Fallback terrain from `terrain.ron` uses a procedural base texture at
  512 px with no normal map.
- Water (`src/world_openrails_p3.rs:693-843`): flat meshes at tile water
  level, one per `.env` water layer. Layer 0 is opaque, upper layers are
  alpha-blended and unlit-looking (`perceptual_roughness: 1.0`,
  `reflectance: 0.0`). With no route water texture it is a plain blue glossy
  `StandardMaterial` with a procedural normal map whose offset is scrolled
  (`world::animate_water`, `src/world.rs:732-755`). There is no reflection,
  refraction, depth fade, foam or wake.
- Trains and built-in stock use `StandardMaterial` with flat colours
  (`src/train_mesh.rs`, `src/train.rs`, `src/train_shape.rs`); train shape
  textures get the same diffuse-only treatment as scenery.

### 1.5 Shadows

- Sun cascaded shadow maps: 1 cascade to 120 m (Low), 3 to 260 m (Medium),
  4 to 360 m (High); first cascade far bound 28 m; overlap 0.22
  (`src/world.rs:367-389`). Shadow map size is Bevy's default. Filtering is
  `Temporal` on Medium/High and `Gaussian` on Low (`src/world.rs:508-512`).
  Low has sun shadows off.
- Contact shadows, SSAO and SSR are added by quality
  (`src/world.rs:546-585`, levels in `src/settings.rs:77-85`):
  Low: contact shadows only (8 steps).
  Medium: contact shadows, SSAO (Low), SSR (8 steps).
  High: contact shadows (24 steps), SSAO (Medium), SSR (14 steps + bisection).
- Plants and roads never cast shadows (`no_shadow` in
  `src/world_openrails_p2.rs:430`), so forests do not shade the ground.
- No alpha-tested shadow handling for vegetation. Double-sided materials
  draw both faces into the shadow map, which costs fill rate.

### 1.6 Sky and fog

- Built-in sky: one unlit sphere (radius 2,300 m) with a procedural gradient
  texture with painted clouds and a sun glow baked into the image
  (`graphics::sky_image`, `src/graphics.rs:195-267`; `world.rs:484-495`).
  Size 512x256 on Low, 1024x512 otherwise. The sun glow in the texture is
  fixed at about 28 % from the left, so it does not match the real sun
  direction from `environment::look`.
- Route sky (`src/route_sky.rs:908-1090`): unlit textured spheres at 9,800
  to 10,000 m radius: day dome, night star layer (alpha blended), up to two
  scrolling cloud layers, sun and moon sprite spheres. Texture and colours
  come from the route `.env` and `ENVFILES`. It replaces the sun lighting
  colour and ambient, but the sky itself is not physically lit and the sun
  sprite has no bloom.
- No atmospheric scattering, no aerial perspective, no clouds that respond
  to sun direction, no movement of the sky with time other than cloud UV
  scroll and tint.
- Fog is Bevy `DistanceFog::Linear` on the main camera
  (`src/world.rs:521-529`, updated in `src/environment.rs:621-627`).
  Default High range is 180-1400 m (built-in) or from the route `.env` fog
  hint up to 3600 m. Sky domes have fog disabled, so there is no matched
  horizon haze on the sky itself. Weather scales fog range. Fog is not
  volumetric, so there are no light shafts and no fog around hills.
- Weather effects (`environment::setup_environment`,
  `src/environment.rs:332-450`): rain is 36 / 80 / 130 unlit streak cuboids,
  snow is 60 / 140 / 220 small spheres, fog weather adds one flat transparent
  mist cuboid near the camera. No splashes, no wet-surface maps, no puddles.

### 1.7 Post-processing, FSR and anti-aliasing

- FSR 1 spatial upscaling (EASU) plus RCAS sharpening, on by default
  (`sharpen_amount` 0.5, `src/settings.rs:88-106`). RCAS also runs at native
  resolution when FSR is off. Mip bias is applied for the reduced target.
- TAA is added to the 3D camera for Medium and High; Low has none
  (`src/world.rs:536-541`). History resets on camera cuts
  (`src/upscale.rs:331-360`). MSAA is off.
- No FXAA or SMAA on the final image. No bloom, no depth of field, no
  motion blur, no colour grading, no film grain, no lens effects, no
  explicit `Tonemapping` (so Bevy's default applies) and no exposure
  adaptation. Camera exposure uses a fixed EV100 per time and weather
  (`src/environment.rs:212-217, 320-326`).
- The tone is set only by sun/ambient/fog colours, a linear fog, and the
  default tonemapper. There is no grading step to give the image a filmic
  look or to match different times of day.

### 1.8 Vegetation

- Built-in routes (`world_build::spawn_plants`, `src/world_build.rs:477-640`)
  build trees from a cylinder trunk, three cone sizes and a UV sphere blob;
  bushes are UV spheres. Colours are flat `StandardMaterial` values.
  Counts come from the quality setting.
- OpenRails stand-ins (`src/world_openrails_p1.rs:99-110, 270-289`) use a
  cylinder + two cones + one sphere for a tree and one sphere for a bush.
  They are used only when the route `.s` shape fails to load.
- Real OpenRails trees use the route's own `.s` forest shapes (LOD 0 only,
  alpha-masked leaf cards, no shadows, emissive trick instead of lighting).
- There are no tree LODs, no billboard impostors, no grass or undergrowth,
  no wind in a vertex shader (wind only tilts whole plant roots,
  `world::update_wind_sway`, `src/world.rs:151-175`), and no shadows from
  plants.
- The X-ray check is simple: trees are literal cones and balls in every
  built-in route, and the OpenRails fallback is the same.

### 1.9 Honest list of weak points

1. **Trees and vegetation look like toys.** Cones and spheres, flat colour,
   no shadows, no LODs.
2. **Ground looks flat.** OpenRails terrain has one diffuse texture and no
   normal map; built-in ground has a 256 px procedural texture. No detail
   blending, no slope splatting, no triplanar mapping, visible tiling.
3. **Lighting is flat and has no bounce.** One sun, one constant ambient,
   no sky reflections, no image-based lighting. Metals do not reflect the
   sky. Lamps are only glowing dots at night.
4. **Sky is a painted image.** It does not match the sun, has no
   atmosphere, no sun glow, no bloom, and does not blend into fog at the
   horizon.
5. **Shadows are short and soft.** 360 m at High is short for a train
   sim; plants do not cast; no tuning of bias and resolution; near shadows
   on the train and ballast are weak.
6. **Route materials are diffuse-only.** Every legacy texture is treated as
   matte plastic with fixed roughness. Brick, ballast, steel, glass, wet
   rail and wood all shade the same.
7. **Water is a textured plane.** No reflections, refraction, fresnel,
   depth fade or flow.
8. **Everything is double-sided** (mirrored projection workaround), which
   doubles raster work on terrain and trees and makes shadow maps cost more.
9. **No colour pipeline.** No bloom, no grading, no adaptive exposure, no
   lens feel. The image does not read as "photoreal".
10. **Weather is simple.** Rain, snow and mist are unlit basic meshes at a
    fixed distance from the camera, with no wet sky reflection, puddles or
    spray.
11. **Scaling limits.** Scenery is capped at 220 / 900 / 1800 objects,
    shapes use LOD 0 only, no distance culling by shape, no instancing, and
    textures are uncompressed RGBA8 with CPU mip chains. Real routes will
    run out of VRAM or CPU time before they look dense.
12. **Nothing measures frame time.** There is no on-screen or logged frame
    time, so the 60 fps / 45 fps target is not checked today.

---

## 2. Target look and the rendering techniques to reach it

Target look: a photo-like British or American main line in daylight. A
graded, slightly hazy sky with visible cloud layers and a bright sun with
glow. Long, crisp sunlight shadows from trees, poles, buildings and the
train. Ground that shows soil, grass, gravel and rock detail up close and
softens with distance. Trees with real branching and leaf silhouettes, wind
movement, and shadows on the ballast. Rails and wet surfaces that reflect
the sky. Stations and wagons with brick, steel, glass and painted metal
that read as real materials. At night, warm lamp pools on platforms, lit
windows, headlights with visible beams in mist.

Techniques, ranked by realism gained per unit of work and frame cost:

### 2.1 Real trees and vegetation (highest gain, medium work)

- Replace all cone and sphere trees with real tree assets: trunk and branch
  geometry plus leaf clusters on alpha-tested cards, or full low-poly
  meshes for near trees. A small library is enough: 2-3 conifers, 3-4
  broadleaf trees, 2-3 bushes, ferns, grass clumps and reeds. Species can be
  selected from the OpenRails shape name or `SceneryKind` (a class table
  keyed on names such as `fir`, `pine`, `oak`, `birch`, `bush`, `grass`).
- Three levels of detail per species: LOD 0 (about 1,500-4,000 triangles,
  within about 35 m), LOD 1 (fewer cards, up to about 120 m), LOD 2 (two
  crossed billboards or a camera-facing impostor, out to the scenery
  window). Fade LODs with distance and hide LOD 2 when the alpha covers
  little. LOD switching should use hysteresis to avoid popping.
- A `VegetationMaterial` (an `ExtendedMaterial<StandardMaterial, ...>` or a
  custom `Material`) with: alpha-mask cutout with mip-aware alpha
  (alpha-to-coverage is not available because MSAA is off, so use a sharp
  mask plus a small mip bias on the alpha channel), a two-sided normal map,
  a simple leaf translucency term (sun light through back faces), vertex
  wind sway based on world position and time, and roughness around 0.7.
- Trees at LOD 0 and 1 cast alpha-tested shadows near the camera (within
  about 120 m). Far trees and LOD 2 do not cast shadows. Remove the
  `no_shadow` rule for plants and roads; use cast distance instead.
- Put the dense forest back: use instancing or merge static trees per tile
  into few meshes, and let the scenery cap rise. Use a per-species scattered
  density for built-in routes and keep the route's own tree positions and
  `.s` shapes for OpenRails routes (mapping species to our LODs only when
  the route's shape is a simple forest card or fails to load).
- Grass and clutter near the camera (0-40 m) as alpha cards on the
  ballast shoulder and verges, with distance fade. This adds a lot of
  realism in the cab and chase views for modest cost.
- Remove the emissive "plant boost" hack (`src/environment.rs:578-592`)
  once plants are lit properly.

Cost: +1.5 to 2.5 ms at 1080p High (internal 1280x720) with sensible
counts; +300 to 600 MB VRAM for assets and instance data. Risk: alpha
overdraw and TAA ghosting on moving leaf cards. Mitigate with distance
fade, LODs, conservative TAA history and a higher cutout threshold.

### 2.2 Ground: procedural detail, splatting, triplanar (high gain, medium work)

- Upgrade `terrain_overlay.wesl` and the terrain material into a small
  layered ground shader:
  - keep the OpenRails TERRTEX base colour and `microtex` overlay as layer
    A, so route colours still match;
  - add 2-4 detail layers (grass, soil/dirt, gravel/ballast, rock) blended
    by slope, height and world-space noise, with world-space (triplanar)
    mapping for steep faces so textures do not stretch on hillsides;
  - add normal maps, roughness maps and a detail albedo modulation for
    each layer (generated in code or CC0 tileable textures);
  - add distance-based blending between near detail and far base texture
    to hide tiling, plus macro variation from world noise;
  - keep the snow blend, and make snow use a normal map and lower
    roughness.
- Give the built-in fallback ground (512 px procedural base) the same
  layered material, and raise the generated texture size to 512-1024 px on
  High.
- Ballast, sleepers, rails and platforms should use real-scale PBR maps
  (gravel normal + roughness; polished rail head with low roughness; wet
  response already exists in `graphics::update_track_weather`,
  `src/graphics.rs:447-500`). Enable the existing rock split
  (`src/world_openrails_p3.rs:661`) so steep faces use the rock material.
- Keep the shader cheap: limit triplanar sampling to the detail layer on
  steep faces, or use a height-based single triplanar blend; target at
  most about 8-10 texture samples per pixel.

Cost: +0.5 to 1.5 ms at 1080p High; VRAM modest (procedural detail maps at
256-512 px, or a small CC0 library). Risk: shader compile time and fill
rate on large terrain triangles; keep the sample count controlled.

### 2.3 Lighting, atmosphere, sky and exposure (high gain, medium work)

- Use Bevy's built-in atmospheric scattering (`Atmosphere` on the camera,
  available through `bevy_pbr`) for clear and partly cloudy skies, driven by
  the same sun altitude and direction as `environment::look`. This gives a
  physically plausible sky gradient, horizon colour and sun colour that
  change with the time of day.
- Add a procedural cloud layer shader (2D noise on a dome shell, sun-lit
  with a simple scattering term, scrolling wind) for routes and weather
  without a route `.env` sky. On real OpenRails routes, keep the route
  `.env` sky dome (day, night, clouds, sun, moon textures) as the base
  colour, but make it drive the sun, tint and fog, and add a sun glow and
  horizon haze on top so it sits in the scene. Do not discard the route
  sky: OpenRails content depends on it for its look.
- Image-based lighting: build a small environment cubemap from the sky
  (generated from the sky colour/atmosphere, or prefiltered from the route
  sky textures) and use it as the camera environment map. This gives
  metals, glass, wet rails and car paint something real to reflect. This
  needs the `bluenoise_texture` feature if Bevy's generated environment
  map is used (`Cargo.toml`).
- Replace the flat `GlobalAmbientLight` with sky-coloured ambient that
  follows the sky brightness (or rely on environment light plus a small
  fill) and add a soft bounce fill from the ground (hemisphere ambient).
  Keep the route `.env` ambient colour as a tint where present, so
  OpenRails routes still follow their palette (`src/environment.rs:192-205`).
- Sun: keep the directional light, but expose colour temperature, sun
  intensity, and a small disc/glow sprite with bloom. Add real point lights
  for the nearest N lamps and station lights at night (pool of 8-16, no
  shadows except maybe one) instead of emissive-only heads.
- Exposure and grade: add explicit `Tonemapping` (AgX or TonyMcMapface),
  `Bloom` for sun, lamps, headlights and signals, and `ColorGrading` per
  weather/time (small contrast and saturation lift, warm highlights in the
  day, cool shadows) plus subtle deband dither. Add a simple eye-adaptation
  step or a small EV shift table per time/weather so tunnels and night
  remain readable.
- Fog: keep distance fog as the base for weather, and add Bevy
  `VolumetricFog` for mist/fog weather only (Low/Medium can keep the
  existing mist sheet). Match `ClearColor` and sky horizon haze to the fog
  colour (`src/environment.rs:500-520, 605-627`) so the sky and land meet
  cleanly.
- Weather: give rain a wet-sky reflection via the environment map, darker
  ambient, puddle masks on flat ground, and rain streaks built with a
  small camera-facing shader or sprite rather than unlit cuboids.

Cost: +0.5 to 1.0 ms for atmosphere, cloud layer and bloom at 1080p High;
the environment cubemap should be updated only when the sun or time
changes (and at most once every few frames while it moves), not every
frame. VRAM for one 256-512 px cubemap is small. Risk: build time and
Bevy feature changes; route `.env` sky compatibility must be tested with a
real OpenRails route.

### 2.4 Shadows (high gain, low-medium work)

- Raise shadow quality: High: 4 cascades, first cascade far bound around
  12-15 m, maximum distance 600-800 m, 4096 atlas (or 2048 on Medium, off
  on Low); Medium: 3 cascades to 400 m at 2048. Resolve shadow map size
  with Bevy's directional shadow map resource in `setup_world`.
- Add a near cascade that is tight around the train so sleepers, wheels,
  rails and platform edges get crisp shadows. Tune depth bias and normal
  bias to remove acne and peter-panning; keep `Temporal` filtering with
  TAA on Medium/High (it already exists) and Gaussian on Low.
- Let trees, poles, buildings, signals and the train cast shadows; use
  alpha-masked shadow casting for leaf cards near the camera. Keep roads
  and distant scenery out of the shadow pass.
- Keep and tune contact shadows (they already run at all levels) and
  SSAO. Add a cheap screen-space contact term for the train on ballast.
  Consider lowering SSAO radius for fine detail on platforms.
- Do not use hardware ray tracing: `bevy_solari` is not enabled and the
  RX 7600 is not a ray-tracing target at 60 fps. Screen-space contact
  shadows plus cascades are the right cost for this GPU.

Cost: +0.5 to 1.5 ms at 1080p High depending on shadow distance and
casters; shadow map memory is about 64 MB for a 4096 depth atlas. Risk:
more casters and double-sided leaf cards in the shadow pass cost fill;
limit casters by distance and use LOD 0/1 only.

### 2.5 OpenRails material upgrade (high gain for routes, medium work)

- Add a material classifier (`materials.rs`): map a texture name, shape
  name and shape material slot to a surface class (ballast, rail, sleeper,
  brick, stone, concrete, wood, painted metal, bare metal, glass, asphalt,
  road, roof, foliage, water, generic). Overrides in a small data table
  allow per-route fixes.
- For each class, set physically sensible roughness, metallic, specular,
  normal strength and wet response. Derive a normal map and a roughness
  map from the diffuse texture's luminance (Sobel on luminance for the
  normal; dark/light heuristics for roughness), downscaled to at most 512
  px to control memory and build cost, and cache per route folder and
  texture. Better: accept an optional sidecar material definition (for
  example a small RON file in the route or game data folder) that names a
  normal/roughness map for a texture. Auto-derive is the default; overrides
  are the upgrade path.
- Use a custom route material shader (`assets/shaders/route_pbr.wesl`,
  built as an extension of `StandardMaterial` like `terrain_overlay`) that
  adds: detail normal blending, per-class roughness and wetness,
  alpha-mask handling for cutouts, emissive windows/lamps at night, and a
  glass mode (low roughness, high reflectance, dark interior).
- Tracks and roads from `.w` files (`TrackObj`, `RoadObj`) are currently
  counted only (README "Known limits"). Draw them as real meshes with the
  same material system; real routes need their own rails and road shapes.
- Trains: apply the same classifier to train shape textures
  (`src/train_shape.rs`), with care because the cab and wheels are being
  changed in parallel. Keep the visual contract (livery colours) and add
  normal/roughness/wet response.
- Water: replace the flat layer material with a water shader: Fresnel sky
  reflection from the environment map, SSR for nearby objects, depth-based
  colour and shoreline fade, normal ripples scrolling with wind, route
  water texture as base, flow along the route direction for rivers, and a
  simple sun glint with bloom. Keep the layered water heights and flags
  from the `.env`. Stop gap: poor-man's reflection using the environment
  cube is already a large gain over the current flat blue.

Cost: +0.5 to 1.5 ms at 1080p High for the route shader; the main cost is
asset work and VRAM. Cap derived maps at 512 px, cache them, evict per
route, and stay under about 1.5 GB of route PBR textures. Risk: false
classification (for example chrome as brick); keep an override table and
log the class chosen for each texture in the content report.

### 2.6 Anti-aliasing and upscaling (medium gain, low work)

- Keep FSR 1 (EASU + RCAS) at the current scales and keep TAA on the internal
  3D camera. TAA before FSR works well because TAA needs motion vectors and
  jitter at render resolution, and FSR 1 is a spatial pass on the resolved
  image. TAA already resets on camera cuts (`src/upscale.rs:331-360`).
- Add SMAA on the final 2D image (after FSR) as an optional Low/Medium
  fallback, or FXAA for low-end machines. SMAA LUTs are already enabled by
  `3d_api` (`smaa_luts`). Do not run MSAA with the current double-sided
  pipeline unless the culling issue is solved first; it would multiply
  raster cost.
- Tune TAA for the new content: raise the history clamp when the camera
  moves slowly, add velocity-based rejection on thin alpha cards (wires,
  rails, leaf edges), and keep the existing cut detector. If TAA ghosting
  on foliage cannot be fixed, hide it with RCAS sharpening and a slightly
  higher cutout in the alpha mask.
- Add a sharpness default tuned on screenshots (0.3-0.5) and expose TAA on/off
  in the settings menu for debugging.
- Later option: a temporal upscaler (FSR 2 style) would beat FSR 1 plus TAA.
  Bevy 0.20 has no built-in FSR 2, so this is a swap of `upscale.rs` and
  the shader; keep it as a stretch goal after the image looks right.

Cost: SMAA/FXAA adds 0.2-0.5 ms at 1080p; tuning TAA is free. Risk: low.

### 2.7 What not to do

- Do not attempt a full deferred or clustered renderer rewrite to get
  realistic daylight. The game has one sun, a handful of dynamic lights and
  mostly forward-friendly shading. A custom deferred/clustered pipeline is
  a large rewrite with low visual return for this scene.
- Do not add hardware ray tracing.
- Do not copy OpenRails (GPL) shaders or code. Use the OpenRails source
  only as a format and behaviour reference, as `AGENTS.md` says.

---

## 3. Upgrade in place or replace?

### Option A: upgrade in place (recommended)

Keep Bevy's forward PBR pipeline, `StandardMaterial`, the mirrored
projection, FSR 1 + TAA and tile streaming. Add:
- `ExtendedMaterial` shaders for vegetation, route surfaces and water;
- the existing extended terrain material, rewritten;
- Bevy's built-in atmosphere, bloom, colour grading and environment maps;
- a material classifier and derived PBR maps;
- a vegetation LOD and scatter module.

Files touched follow the existing split (`graphics.rs`, `terrain_overlay.rs`,
`world_openrails_p*.rs`, `environment.rs`, `route_sky.rs`, `upscale.rs`).
Risk is contained because each job is one shader or one system and can be
reverted per stage. Frame cost grows piecemeal and is measured per stage.
Estimated effort: 6 staged jobs, each a separate branch, as in section 4.

### Option B: partial replacement (one custom pass or material system)

Write a custom render pipeline or a new material system (custom bind groups,
custom prepass, own lighting shader) while keeping Bevy for windowing,
assets and UI. This gives control over culling, clustered lights and
specialised terrain shading. Cost: high; one to two weeks of engine work
before the first visible result, and it must reimplement or bypass Bevy's
shadow, TAA, fog and SSAO integrations. It forks the render code that Bevy
updates. Recommend only if the built-in `StandardMaterial` shader proves
too limited for route materials after job 5, and even then only as an
`ExtendedMaterial` extension for the terrain/route shader, not a full
pipeline.

### Option C: deferred or clustered renderer (not recommended)

Replacing forward PBR with deferred G-buffer shading or clustered lighting
would help hundreds of dynamic lights and complex materials, neither of
which this game needs at its current content scale. It breaks or
complicates compatibility with the mirrored projection, TAA, FSR 1, SSAO,
SSR and contact shadows, and costs weeks before visible gain. Do not do it.

**Recommendation: Option A.** Upgrade in place in the order in section 4.
Keep the custom-pipeline escape hatch only for the terrain/route surface
shader, implemented as a Bevy material extension.

---

## 4. Staged plan (each job ends in a visible screenshot check)

Each job is its own branch cut from `main` and must not touch `main`. The
cab view (`src/cabview.rs`, `src/cab.rs`) and wheel work
(`src/train_parts.rs`, `src/train_build_a.rs`, `src/train_build_b.rs`,
`src/train_shape.rs`, `src/train_mesh.rs`) are being changed in parallel:
jobs below touch only the listed files, and train-material work (job 5)
must be coordinated with the wheels branch.

### Job 0: Baseline and frame-time check (1 short job)

- What: add a frame-time readout (P50/P95/P99 GPU frame time and fps, toggle
  with a key, logged to the content report) and take fixed baseline
  screenshots from fixed camera positions and times (station cab at noon,
  chase at sunset, free aerial over forest, lineside at night, fog/rain).
- Files: `src/main.rs`, `src/settings.rs`, `src/hud.rs` (or a small
  `src/perf.rs`), `src/content.rs`.
- Check in screenshot/log: baseline frame times at 1080p High and 1440p
  High, plus the five baseline shots. This is the reference to compare every
  later job against. (The Vulkan/GPU numbers must come from Struan's RX
  7600; the headless VM can only check that the code builds.)

### Job 1: Real trees and vegetation

- What: a small tree/bush/grass library with 3 LODs, a vegetation material
  (alpha mask, normal map, wind in vertex shader, leaf translucency),
  shadow casting for near LODs, scatter for built-in routes, mapping of
  OpenRails tree/bush objects to species, removal of cone and sphere trees,
  removal of the plant emissive hack, grass cards near the camera.
  Trees must not be cones or balls anywhere.
- Files: new `src/vegetation.rs`; new `assets/vegetation/*`,
  `assets/shaders/vegetation.wesl`; edits in `src/world_build.rs`,
  `src/world_openrails_p1.rs`, `src/world_openrails_p2.rs`,
  `src/world_openrails_p4.rs` (clearance), `src/world.rs`,
  `src/environment.rs`, `src/graphics.rs`, `src/settings.rs`.
  No change to cab or train wheel files.
- Check in screenshot: tree line silhouette has trunks, branches and leaf
  cards, not cones or spheres; leaf edges are clean at 50 m and at 300 m; no
  dark alpha blobs; trees cast shadows on grass and ballast; no ghosting
  when the camera moves; frame time within budget.

### Job 2: Ground materials

- What: layered terrain shader with normal/roughness detail maps, slope and
  noise splatting, triplanar on steep faces, macro variation, distance
  blend, enabled rock split, snow normal map, upgraded ballast/rail/sleeper
  materials. Route TERRTEX colour remains the base.
- Files: `assets/shaders/terrain_overlay.wesl`, `src/terrain_overlay.rs`,
  `src/world_openrails_p2.rs`, `src/world_openrails_p3.rs`,
  `src/world_build.rs`, `src/graphics.rs`, `src/texture_util.rs`,
  `src/world.rs`, new detail textures under `assets/textures/` (if used).
- Check in screenshot: close ground shows bumps and relief; no repeating
  tile at 10 m, 50 m or 200 m; hill faces show rock, grass and soil blend
  without stretched textures; route ground still matches OpenRails colours;
  ballast looks like stones; frame time within budget.

### Job 3: Lighting, sky and exposure

- What: Bevy atmosphere for sky and sun colour, procedural cloud layer for
  routes without `.env` sky, route `.env` sky kept and blended with horizon
  haze and sun glow, environment cubemap for image-based lighting, sky-based
  ambient, sun disc and bloom, colour grading and explicit tonemapping,
  adaptive exposure table, real point lights for the nearest night lamps,
  wet-weather sky reflection, volumetric fog for fog weather on High.
- Files: `src/environment.rs`, `src/route_sky.rs`, `src/world.rs`,
  `src/main.rs`, `src/settings.rs`, `Cargo.toml` (add
  `bluenoise_texture` if Bevy's generated environment map is used), new
  `assets/shaders/sky.wesl` and `assets/shaders/clouds.wesl`.
- Check in screenshot: sky gradient and sun position match the clock at
  08:00, noon, sunset and night; the horizon blends into fog with no seam;
  sunset warms shadows and sky correctly; wet rails and metal roofs reflect
  the sky; night lamps light the platform; a real OpenRails route with an
  `.env` sky still looks like its own sky; frame time within budget.

### Job 4: Shadows

- What: larger shadow atlas on High, more cascades and longer distance,
  tighter first cascade around the train, tuned bias, alpha-tested tree
  shadows, distance-limited casters, contact shadow and SSAO tuning, shadow
  quality controls per preset.
- Files: `src/world.rs`, `src/environment.rs`, `src/settings.rs`.
- Check in screenshot: crisp shadow edges around the train and platform,
  no acne stripes on ballast or shadow gaps under wheels, tree shadows on
  the ground, long shadows at low sun with no cutoff line, no shadow
  shimmer while moving; frame time within budget.

### Job 5: Route and train materials, roads, water

- What: material classifier and auto-derived normal/roughness maps with
  optional sidecar overrides, route PBR material shader (wetness, glass,
  night emissive), drawing of `TrackObj` and `RoadObj` shapes, upgraded
  water shader (environment reflection, SSR, Fresnel, flow, depth fade,
  sun glint), and the same classifier on train shape textures (after
  coordinating with the wheels branch).
- Files: new `src/materials.rs`, new `assets/shaders/route_pbr.wesl` and
  `assets/shaders/water.wesl`; edits in `src/world_openrails_p2.rs`,
  `src/world_openrails_p3.rs`, `src/world_openrails_p4.rs`,
  `src/world_openrails_p5.rs`, `src/openrails_world.rs` (track/road
  items), `src/world.rs`, `src/graphics.rs`, `src/train_shape.rs`
  (coordinate), `src/content.rs`, `src/settings.rs`.
- Check in screenshot: brick station shows relief and correct wet sheen;
  rails, steel, glass and wood look like different materials; wagons react
  to sky light; windows and lamps glow at night; water reflects sky and
  banks and has moving ripples; missing-texture checker still shows for
  missing files; no class mislabelling visible; frame time and VRAM within
  budget.

### Job 6: Anti-aliasing, sharpening and performance polish

- What: final AA choice (TAA tuning, optional SMAA after FSR on Low/Medium),
  RCAS default tune, TAA rejection tweaks for foliage and wires, optional
  culling of back faces where safe (verify mirrored winding first), scenery
  cap raise and mesh merging/instancing for static shapes, LOD2 impostors
  for far trees, streaming hitch fixes, quality presets rebalanced and
  documented.
- Files: `src/upscale.rs`, `src/world.rs`, `src/settings.rs`,
  `src/world_openrails_p1.rs`, `src/world_openrails_p4.rs`,
  `src/shaders/fsr.wesl`, `src/menu_settings_ui.rs`, `README.md`.
- Check in screenshot: no crawling on rails, sleepers or wires in motion,
  no foliage ghosting, clean alpha edges, same frame time or better, and the
  three quality presets still give a usable Low mode. Update the README
  features and known limits.

Order rationale: jobs 1-3 give the largest visible jump (trees, ground,
light and sky). Shadows and route materials then lock the look together.
The baseline job makes every later claim measurable, and the final job
protects frame time. No job changes the simulation, physics, track
geometry, or OpenRails data parsing beyond reading new fields already
present.

---

## 5. Performance budget and what to measure

Targets (RX 7600 8 GB, Vulkan, present resolution = window size):

- 1080p High: 60 fps = 16.6 ms per frame.
- 1440p High: 45 fps = 22.2 ms per frame.
- Internal 3D resolution at High with FSR 1 on: 1280x720 at 1080p,
  1707x960 at 1440p.

Budget split per frame (P95, to leave room for UI, upscale, OS and
streaming spikes):

| Part | 1080p High | 1440p High |
| --- | --- | --- |
| Game logic, physics, streaming, UI on CPU | <= 4.0 ms | <= 4.0 ms |
| 3D scene GPU pass (forward PBR + shadows + SSAO/SSR/contact) | <= 11.0 ms | <= 16.0 ms |
| Post-process (bloom, grading, tonemap) + FSR + 2D UI GPU | <= 1.0 ms | <= 1.5 ms |
| Headroom for spikes and vsync | >= 0.6 ms | >= 0.7 ms |

VRAM budget on an 8 GB card, with the desktop using about 0.3-0.8 GB:
- Base game (buffers, render targets, shadow atlas, procedural textures,
  built-in stock): <= 1.0 GB.
- Vegetation assets and instance data: <= 0.6 GB.
- Route textures and derived PBR maps: <= 1.5 GB, evicted when a route or
  tile unloads.
- Total game: <= 3.5 GB. If a real large route exceeds this, lower derived
  map resolution to 256 px before lowering detail.

Per-stage GPU budget (added cost at 1080p High, P95):

| Stage | Added GPU budget | Main cost source |
| --- | --- | --- |
| Job 0 Baseline | measure only | current game |
| Job 1 Vegetation | +1.5 to 2.5 ms | alpha overdraw, instancing, tree shadow pass |
| Job 2 Ground | +0.5 to 1.5 ms | triplanar/detail samples, normal maps |
| Job 3 Sky/lighting | +0.5 to 1.0 ms | atmosphere, clouds, bloom, cubemap (updated rarely) |
| Job 4 Shadows | +0.5 to 1.5 ms | longer cascades, more casters, 4096 atlas |
| Job 5 Route materials | +0.5 to 1.5 ms | extra texture samples, water reflections, roads/tracks |
| Job 6 AA/polish | -0.5 to +0.5 ms | AA option, culling/instancing gains |

If a job goes over, reduce in this order: shadow distance, vegetation
density and far LOD distance, derived texture size, then FSR scale (High
from 1.5 to 1.4-1.5 only as a last step, never below the existing Medium
1.7 without telling the player).

What to measure, every job, on Struan's machine:

1. GPU frame time P50, P95 and P99 and fps at 1080p and 1440p High at five
   fixed spots: station cab at noon, chase view at sunset, free aerial over
   the densest forest, lineside at night with lamps, and fog/rain weather.
   Use the Job 0 overlay or an external HUD (MangoHud) and log the same
   values in the content report.
2. Long-drive test: drive 1 km and record any frame over 33 ms (streaming
   hitch) and the build time of the first window.
3. VRAM used, read from `/sys/class/drm/card*/device/mem_info_vram_used`
   or the overlay, after loading a large OpenRails route.
4. Draw calls and triangle count (optional bevy diagnostics / Tracy behind
   a dev-only feature; do not enable in release by default).
5. Visual checks per job, as listed in section 4, from the same five spots
   so before/after screenshots line up. Delete proof screenshots after use
   (`AGENTS.md`).

The VM used for this plan has no real GPU, so the numbers above are targets
to verify on the RX 7600. Do not claim a frame rate from headless llvmpipe
runs.

---

## 6. OpenRails: what we can do better and what we must keep

### What OpenRails does, and how we can beat it

OpenRails draws MSTS content with legacy real-time techniques: gamma-space
colours, mostly flat lighting with a large ambient term (its own docs and
the existing code comments here note the large ambient share,
`src/environment.rs:198-201`), diffuse-only textures, terrain as one
colour texture multiplied by a microtexture with a hard snow swap, sky as
textured domes with scrolling clouds, simple water planes, no normal maps
for legacy terrain, basic shadows and a simple fog. Much of its realism
comes from the content itself and from faithful route colours and shapes.

We can deliberately do better without changing any file formats:
- **Lighting**: physically based sun, sky ambient and image-based
  reflections; proper shadowed sun with long cascades; screen-space
  contact shadows and AO; night lighting from real lamp lights.
- **Materials**: derived normal and roughness maps for legacy diffuse
  textures, with class-aware defaults and optional route overrides. Brick,
  ballast, steel and glass will read as different surfaces while the
  OpenRails diffuse colour stays as the base.
- **Vegetation**: real tree assets, LODs, wind, leaf translucency and
  shadows instead of flat or emissive cards and cones. We can also fill
  gaps where a route has sparse forest, while keeping its placement.
- **Terrain**: layered detail, triplanar mapping on slopes, rock/grass/soil
  blending, normal maps, matched horizon haze, and snow that follows
  weather; route terrain textures and the TERRTEX/microtex behaviour stay.
- **Sky and weather**: atmospheric scattering, sun-driven clouds, bloom and
  sun glow, colour grading, wet reflections and puddles, volumetric mist.
  Route `.env` skies stay as the source of the route's own look.
- **Post and upscaling**: TAA, exposure control, bloom, colour grading and a
  sharp FSR 1 path at 1080p/1440p, which MSTS/OpenRails never had.
- **Content coverage**: draw `.w` track and road objects, read and use more
  shape detail when it is safe (still LOD 0 first), and stream farther
  without the small object caps, so real routes look complete.

### What we must keep compatible (do not break)

1. **Mirrored view frame.** `OpenRailsProjection` mirrors clip-space X
   (`src/world.rs:40-84`), and `enforce_two_sided_materials` keeps all
   materials two-sided with `double_sided: false` so normals stay correct
   (`src/openrails_frame.rs`). Every new shader and material extension must
   work with mirrored X and reversed winding. Do not turn on back-face
   culling globally. If culling is enabled for a new material, verify its
   winding against the mirror first.
2. **Shape UVs as authored.** Do not flip U or V in shape meshes
   (`src/world_openrails_p2.rs:328-331`); the mirror supplies the OpenRails
   view.
3. **Terrain rules.** `.t` tile coordinates (2048 m tiles, patch sample
   grid, patch UV matrix, patch shader grouping), the 0.45 m drop under
   rails, water flags and the four water corner heights, and the live snow
   swap (`TERRTEX/SNOW`) must stay. Route TERRTEX colours must remain the
   base of the terrain look.
4. **Route `.env` behaviour.** Colours, horizon, fog hint, sun and ambient
   colour, sky layers, satellites (sun, moon), clouds and water layers
   come from the route `.env` and `ENVFILES`. A route with its own sky must
   still show it. Lighting changes must read that palette, not ignore it.
5. **Content loading contract.** Keep `.ace`/`.dds`/`.png` decoding, shape
   search order, texture index, route folder layout, `tsection.dat` and
   `.tdb` handling, and the magenta/grey checker for missing textures. The
   content report must still list shapes, textures, terrain and scenery
   results and any failures.
6. **Scenery placement and clearance.** Keep the track footprint
   clearance (`TRACK_FOOTPRINT_CLEARANCE_M` 4.5 m in
   `src/world_openrails_p4.rs`) so trees and bushes do not cover the
   ballast, and keep the large-shape guard (500 m extent) and the
   scenery window. Do not reintroduce copyrighted content or download
   route assets.
7. **Licences.** No OpenRails GPL code, shaders or tables copied. Read
   OpenRails source only as a format and behaviour reference. Any new
   third-party assets must be licence-cleared and added to `CREDITS.md`
   and `THIRD_PARTY_NOTICES.md`. Keep the game's own code and content under
   the Anti-Capitalist Software License v1.4 (see `LICENSE`).
8. **Parallel work.** Do not edit `src/cabview.rs`, `src/cab.rs`,
   `src/train_parts.rs`, `src/train_build_a.rs`, `src/train_build_b.rs`
   or `src/train_mesh.rs` while the cab and wheel work is open. Coordinate
   job 5's train-shape material change with that branch.
9. **Saves and settings.** New quality or render settings must default and
   sanitise cleanly (`src/settings.rs`) so old `settings.ron` files load.
10. **Tests and checks.** Keep `cargo fmt --all --check`, `cargo check
    --all-targets`, `cargo build` and `cargo test` passing on each job.
    Tests must stay synthetic and self-made; do not commit screenshots or
    real MSTS/OpenRails content.

### Decisions Struan needs to make

1. **Tree and ground texture assets.** Do we make all tree and detail
   textures ourselves in code/art, or allow licence-cleared CC0 assets
   (for example CC0 model/texture libraries) recorded in `CREDITS.md`?
   The game uses the Anti-Capitalist Software License v1.4, which allows
   CC0 assets, but CC0 is not self-made. Recommendation: allow CC0 for
   tree/ground assets with a recorded licence, or budget art time for
   self-made versions. This decides how fast Job 1 can look good.
2. **Sky on routes with `.env` skies.** Keep the route sky textures always
   (closest to OpenRails), or use our physical sky everywhere and keep
   route skies as an option? Recommendation: keep route `.env` skies as
   the base on OpenRails routes, add haze, sun glow, bloom and matching
   lighting; use the physical sky on built-in routes and routes without
   `.env`. This keeps OpenRails routes looking like themselves.
3. **Derived materials vs hand overrides.** Auto-derive normal/roughness
   maps from diffuse textures by default, with optional override files for
   problem textures? Recommendation: yes, and add overrides only for
   textures that look wrong in screenshots. A hand library for every route
   is too much work.
4. **Ray tracing.** Confirm we skip hardware ray tracing (no `bevy_solari`)
   to keep 60 fps on the RX 7600. Recommendation: skip it.
5. **FSR scale on High.** Keep High at 1.5x internal scaling (current) or
   allow a native-resolution (FSR off) option that may drop below 60 fps
   on the RX 7600? Recommendation: keep FSR on by default, keep the FSR
   switch, and only lower the High scale if a job exceeds budget.
6. **Water scope.** Full water rewrite in Job 5, or a cheap
   environment-reflection water first and the full shader later?
   Recommendation: do the environment-reflection water in Job 5 and keep
   SSR/refraction refinement for Job 6 if frames allow.

---

## References used for this plan

- `Cargo.toml` (Bevy 0.20.1, enabled features)
- `AGENTS.md`, `README.md`, `CREDITS.md`, `THIRD_PARTY_NOTICES.md`
- `src/main.rs` (app plugins, system order, window)
- `src/graphics.rs` (procedural PBR textures, sky image, headlights, wet track)
- `src/camera.rs` (camera views, FOV, cab eye)
- `src/upscale.rs`, `src/shaders/fsr.wesl` (FSR 1, RCAS, TAA hooks)
- `src/settings.rs` (quality presets, FSR scale, sharpening)
- `src/environment.rs` (time of day, weather, sun, ambient, exposure, fog)
- `src/route_sky.rs` (route `.env` sky layers, clouds, sun, moon, water layers)
- `src/world.rs` (world setup, sun, shadows, camera, post effects, RT levels)
- `src/terrain_overlay.rs`, `assets/shaders/terrain_overlay.wesl` (ground shader)
- `src/world_build.rs`, `src/world_openrails_p1.rs` .. `p5.rs`,
  `src/world_openrails.rs` (terrain, scenery, materials, track, water)
- `src/openrails_world.rs`, `src/shapes.rs`, `src/texture_util.rs`,
  `src/openrails_frame.rs` (loading constraints, mirrored frame)
- Bevy 0.20.1 feature list and `bevy_pbr` / `bevy_core_pipeline` docs
  (`github.com/bevyengine/bevy` tag `v0.20.1`)

---

## 7. Brief update — December 2026 (`open-world` branch)

This plan is used alongside `OPEN_WORLD_PLAN.md` on branch `open-world`
(cut from `main` at `be8707d`). Status of the jobs in this plan:

- The renderer work targets **Open World Mode** first: it has its own code
  path and its own visual freedom, so the photoreal work (real trees with
  wind sway, PBR ground, physical sky, sun, shadows, water, buildings) lands
  there without changing the OpenRails look.
- OpenRails routes are isolated in `src/openrails/` and keep their own sky,
  textures, colours and look. Renderer changes reach OpenRails only as
  accuracy fixes, and Job 0 checks the OpenRails look before and after.
- Stage order on the branch: (a) OpenRails isolation and Open World skeleton,
  (b) map screen, (c) live OSM/DEM corridor and Stirling to Dunblane drivable,
  (d) Jobs 1 to 5 (vegetation and wind, ground, lighting and sky, shadows,
  route surfaces, water, buildings), (e) Job 6 and the second line outside
  Scotland.
- Assets: only licence-cleared CC0 textures and models (Poly Haven and other
  CC0 sources). textures.com is not allowed. Downloaded models and textures
  are processed into small game assets or fetched into the user cache; no
  third-party data is committed raw.
- Targets stay 60 fps at 1080p High and 45 fps at 1440p High on a Radeon
  RX 7600 8 GB, with frame time measured and logged.
