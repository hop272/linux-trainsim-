# linux-trainsim

A small, open-ended train simulator for Linux, written in Rust with Bevy
0.20.1 and Vulkan. Pick a route, a train and a drive mode, and drive freely.
There is no timetable to obey, no account, no network and no server.

This is **stage 5**. On top of stage 4 (switch topology, signals, AWS, `.s`
shapes, cab interior, North Pennine Main Line) it adds time of day and
weather with night lighting, live switch changes while driving, terrain
heights, DDS/ACE textures and multi-material shapes, two more trains and a
clearer cab and HUD.

## Features

- **Stage 5: time of day and weather.** Time of day (Settings, pause menu,
or `F7` / `F8` in game for 30 minutes) moves the sun from dawn through noon
and dusk to night: sun angle, colour, strength, shadows, ambient light, sky
tint and fog distance all follow. Weather (Settings, pause menu, or `Y`) is
Clear, Overcast with rain, or Fog: each has its own sky, light, fog
distance and rain streaks or a low mist sheet. At night the light becomes a
weak blue moon, lineside and station lamps light up, and headlights, signal
lamps and cab instruments glow. Low / Medium / High all work.
- **Live switch changes.** `G` now applies while driving. If the switch is
still ahead of the train, the path ahead is rebuilt at once and the train
keeps its place, speed and controls. If the train is on or past the switch,
the current path is kept and the HUD says it takes effect at the next
switch.
- **Terrain heights.** A `terrain.ron` in an OpenRails route folder (a grid
of heights in metres) builds a heightfield ground and puts the scenery on
it. Without one, the flat plane is used and the log says which was used.
Open Rails binary `.t` terrain files are not read.
- **DDS and ACE textures, many materials.** `.s` shapes now draw one mesh
and material per shape material, with the `textures` / `iImage` list taken
into account. Textures are found as `.dds` (DXT1, DXT3, DXT5 or 32-bit
uncompressed), `.ace` (uncompressed header, RawData, DXT1/DXT3/DXT5) or CC0
`.ppm`. Other formats fall back to a plain colour and log the reason.
- **Two more trains.** Avanti Class 390 Pendolino (nine-car electric unit,
5,600 kW, 201 km/h), with a roof pantograph, electric hum and no diesel
sound or exhaust smoke; and a BR green Class 08 shunter (261 kW, 156 kN,
32 km/h).
- **Clearer cab and HUD.** The cab speedometer is larger with tick marks
and a bigger lit needle, and lit throttle and brake bars sit beside it. A
top-centre HUD strip shows signal, limit, next station and AWS in large
text.
- **Stage 4: track topology and switches.** OpenRails `.tdb` files are read
  as a graph of track nodes and pins (`TrackNode`, `TrPins`, `Pin`,
  `TrVectorNode`, `TrJunctionNode`, `TrEndNode`) and the running path is
  planned through the graph, not in file order. Built-in routes plan the
  same way: a switch branch either replaces a piece of main line (a passing
  loop) or ends the line (a dead-end siding). The HUD shows the next switch
  with its distance and position. Key `G` sets that switch to Normal or
  Branch and saves it; the route is rebuilt with the new switch positions on
  the next restart (pause, `Backspace`).
- **Signals.** Each route has signal sites. A signal protects the block up
  to the next signal: Danger when the player's train is in that block or a
  train ahead stands in it, Caution when the next signal is not Green or a
  switch in the block is set to Branch, else Green. Round posts and heads
  are built in code, the lamp colour follows the aspect, and the HUD shows
  the next signal's aspect and distance. A short horn cue sounds when the
  next aspect changes. Signals never stop the train.
- **AWS signal warning.** Off by default. Settings: **AWS signal warning**
  (key `K`) or click it. On: passing a Caution or Danger signal sounds a
  horn and shows `AWS SUNFLOWER - press X to cancel` on the HUD (and the
  sunflower lamp in the cab panel). `X` cancels it.
- **Real OpenRails shapes.** `.s` text shapes are parsed: `points`,
  `normals`, `uv_points`, `image_names` / `images`, and `indexed_trilist`
  primitives (`vertex_idxs`, `tex_idxs`). The shape's own size and position
  are used. A shape image uses `textures/<name>.ppm` when the route folder
  has a `textures/CC0.txt` (or `CC0.txt`) marker; otherwise a plain colour
  is used. Shapes that cannot be parsed fall back to the old stand-in and
  the log gives the reason. A ground plane is drawn from the `.w` tile
  bounds under the kept scenery.
- **Cab interior.** Cab view has a desk, instrument binnacle, window frame
  and side panels, a throttle handle and a brake handle that move with the
  controls, a speedometer with a moving needle, and a signal / AWS lamp
  panel. All parts are light boxes, cylinders and small spheres.
- **North Pennine Main Line.** A second self-made built-in route (CC0):
  20.0 km, two stations plus Fell End, a passing loop (Ribble Bridge Loop)
  and a siding junction (Highside Junction), a 125 mph (201 km/h) line with
  two 40 mph (64 km/h) restrictions, 11 signals and one standing train
  ahead for the signal logic.
- **Drive modes.** *Explore Route* (free drive on any route: pick the start
  point in 8 steps along the line and the direction, forward or reverse; no
  timetable, no schedule) and a *Timetable* stub that stores an entry list
  but never forces a schedule yet.
- **Speed limits.** Per-route data: a line limit (`speed_limit_kmh`), limit
  zones (`speed_limits`) and named places (`stations`). Round lineside speed
  signs stand at the start of each zone. The HUD shows the current limit,
  the next limit and its distance, and warns on overspeed: speed turns amber
  over the limit, red more than 5 km/h over, with an `OVERSPEED` line.
  Settings has a **Speed limit assist** switch (key `L`). On: after 3 s
  more than 5 km/h over, a light brake (notch 2 at most) slows the train
  back to the limit and releases once within 1 km/h. It never stops the
  train. Off: overspeed only warns.
- **Save and resume.** Pause menu: **Save session** (or `F6` in pause).
  Main menu: **RESUME** (or `F9`) with a one-line summary of the last save,
  or the reason it cannot be used. A save stores route, train, position,
  speed, throttle, brake, reverser, camera view and angles, drive mode and
  in-game driving time. Format version 1; old, missing-version, damaged or
  out-of-range saves are refused with a message and the game keeps running.
- **Cameras.** Six views on `1`..`6`: cab, chase, side, overhead,
  trackside, free. Right mouse looks/orbits, wheel zooms. `C` toggles
  cab/chase, `B` snaps behind the train, `T` changes trackside spot.
  Free camera is built for looking around the route: `I` / `K` fly along
  the track line at 40 m/s looking along it, `J` / `L` strafe, `Q` / `E`
  move down/up, hold `Shift` for 4x speed, the wheel moves 9 m per step.
  `N` jumps to the next station, `M` to the next speed limit sign.
- **Menu.** Main menu: route, train, drive mode, Explore start and
  direction, Start, Resume, Settings, Quit. Settings: quality (Low /
  Medium / High), sound volume, mouse sensitivity, speed limit assist,
  OpenRails folder with a text-entry field, controls list. Pause menu
  (Esc): resume, save session, restart, main menu, quit. Settings and the
  save live in `~/.config/linux-trainsim/` (`settings.ron`, `save.ron`),
  or `$XDG_CONFIG_HOME` / `$LINUX_TRAINSIM_CONFIG_DIR`.
- **Audio.** Diesel idle and load loops that follow throttle and speed,
  wind that rises with speed, brake squeal at low speed under braking,
  horn on `Space`, and wheel clacks over rail joints every 18 m. Horn and
  clacks are positional 3D sounds at the locomotive. All sounds are
  generated in code as WAV data; no binary audio files.
- **Real trains** (`assets/trains.ron`): GBRf Class 66 66752 with eight
  HOA hoppers; InterCity 125 HST (43159 + 43160, four Mk3 coaches);
  Northern Class 158 158 752 + 158 851. Real mass, power, tractive effort,
  brake force and maximum speed drive the physics; each vehicle is a
  detailed multi-part mesh built in code.
- **Graphics.** PBR textures (base colour and normal maps) for ballast,
  rail, sleepers, grass and gravel, generated in code; sky dome with
  clouds and sun glow; sun with cascaded shadows; fog and haze; station,
  water tower, barn, poles and wires; layered conifers, broadleaf trees
  and bushes; speed limit signs; exhaust smoke; two spot headlights.
  Low / Medium / High scale all of this for the RX 7600 desktop and the
  Ryzen 7 8440HS laptop.
- **OpenRails / MSTS compatibility.** Routes and trains load at run time
  from a folder set in Settings (no hand-editing of files needed):
  - `<route>.trk`: name, description, `TrackDB`, `MaxLineSpeed` (becomes
    the route line limit). UTF-16LE/BE or UTF-8.
  - `tsection.dat` files: reads the real MSTS/OpenRails layout
    `TrackSection ( index SectionSize ( gauge length ) )` and
    `TrackSection ( index SectionCurve ( radius angle_deg ) )`, plus the
    flat sample layout `TrackSection ( index length curvature grade )`.
    Reads `OpenRails/tsection.dat` overlay, `GLOBAL/tsection.dat` next to
    the routes folder and local `*tsection*.dat`, ignores `_Skip` blocks,
    and lets later files replace sections by index.
  - `.tdb`: `TrackNode` order and `TrVectorSection` references.
  - `.w` world files: `TrackObj`, `RoadObj` and `Static` objects. Static
    scenery is **drawn** as simple procedural shapes chosen from the
    shape name: conifers, bushes, small buildings and crates (first
    50/110/200 near the line for Low/Medium/High), using the tile offset
    from `w<X>+<Z>.w` names, `Position`, `QDirection` facing and
    `ScaleRange` size. The scenery cloud is shifted so its centre sits at
    the middle of the loaded track. Roads and track shapes stay counted
    in the log only.
  - `.sd` / `.s`: shape names are collected; `.s` geometry itself is not
    rendered (this game has no TextMate shape renderer).
  - `.eng` / `.wag`: mass, power, tractive effort, maximum speed and
    brake force with unit conversion; loaded engines become drivable
    trains with their wagons.

  A self-made CC0 sample ships in `assets/openrails/SampleLine` (2.2 km,
  ten sections, a placed building and a tree) and
  `assets/openrails/Trains/Sample` (a diesel and a hopper). No
  copyrighted MSTS or OpenRails content is included.

## Build and run on Linux

Tested on CachyOS (Arch-based) with a Radeon RX 7600. The game is
Linux-only and needs a working Vulkan driver.

### CachyOS / Arch

```sh
sudo pacman -S --needed base-devel clang pkgconf rustup \
    libxkbcommon wayland libx11 libxcursor libxi libxrandr libxinerama \
    alsa-lib vulkan-radeon
rustup default stable
git clone -b stage-4 https://github.com/hop272/linux-trainsim-.git
cd linux-trainsim-
cargo run --release
```

`alsa-lib` is needed for sound (Bevy audio). If the window does not open,
check your Vulkan driver (`vulkaninfo`).

### Ubuntu / Debian (including the laptop)

```sh
sudo apt install build-essential pkg-config libasound2-dev \
    libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev \
    libxrandr-dev libxinerama-dev libvulkan1 mesa-vulkan-drivers
```

Install Rust with `rustup` if needed, then clone `-b stage-4` and run
`cargo run --release`. On the laptop start with Low or Medium quality
(Settings, or `G` in Settings).

### Tests

```sh
cargo test
```

The 48 tests cover route parsing, geometry and speed limits, switch planning,
track node graphs, signal aspects, shape parsing, multi-material shapes, PPM,
DDS and ACE textures, terrain grids, time of day and weather, train physics,
reverser, camera angles and free camera jumps, menu cycling, settings,
drive modes and Explore starts, save round trip and refusal of old, damaged
and out-of-range saves, generated audio, procedural noise, train specs, and
the OpenRails loader: sample content, a constructed real-layout route
(UTF-16 `.trk`, `SectionSize`/`SectionCurve` sections, `_Skip`, `.tdb`
order, tile-named `.w` with positioned scenery) and section parsers.

## Controls

| Key | Action |
| --- | --- |
| `W` / `Up` | Throttle up (8 notches) |
| `S` / `Down` | Throttle down |
| `A` / `Left` | Release brake (5 notches) |
| `D` / `Right` | Apply brake |
| `R` | Reverser: Forward, Neutral, Reverse |
| `Space` | Horn |
| `G` | Set the next switch to Normal or Branch (applies at once if it is ahead) |
| `X` | Cancel the AWS sunflower warning |
| `F7` / `F8` | Time of day back / forward by 30 minutes |
| `Y` | Weather: clear, overcast with rain, fog |
| `Esc` | Pause / resume in game; back / quit in menu |
| `1`..`6` | Camera: cab, chase, side, overhead, trackside, free |
| `C` | Toggle cab / chase |
| `B` | Snap chase camera behind train |
| `T` | Next trackside spot |
| Right mouse | Look in cab / orbit in chase and free |
| Mouse wheel | Zoom; in free view moves along the look direction |
| Free view: `I` / `K` | Fly along the track line forward / backward (40 m/s) |
| Free view: `J` / `L` | Strafe left / right |
| Free view: `Q` / `E` | Move down / up |
| Free view: `Shift` | 4x faster movement |
| Free view: `N` / `M` | Jump to the next station / next speed limit sign |
| Main menu: `Left`/`Right` | Pick route |
| Main menu: `Up`/`Down` | Pick train |
| Main menu: `M` | Drive mode: Explore Route / Timetable |
| Main menu: `[` / `]` | Explore start point (8 steps along the line) |
| Main menu: `V` | Explore direction: Forward / Reverse |
| Main menu: `Enter` | Start driving |
| Main menu: `F9` | Resume the last saved session |
| Main menu: `F2` / `Tab` | Settings |
| Settings: `G`, `-`/`=`, `,`/`.` | Quality, volume, mouse sensitivity |
| Settings: `L` | Speed limit assist on / off |
| Settings: `K` | AWS signal warning on / off (off by default) |
| Settings: `F7` / `F8`, `Y` | Time of day, weather |
| Settings: `F5` | Rescan the OpenRails folder |
| Pause: `Esc` / `Enter` | Resume |
| Pause: `F6` | Save session |
| Pause: `Backspace` | Restart |

In the pause menu you can also click Resume, Save session, Restart, Main
menu or Quit.

## Using OpenRails / MSTS content

1. Open Settings. Click **Edit path** in the OpenRails folder row, type or
   paste the path to a route folder (one containing a `.trk` file) or a
   routes folder whose immediate sub-folders each contain a `.trk` file,
   then press `Enter` (or click **Apply**). `Esc` cancels the edit.
2. The routes and trains are added to the pickers and the log shows the
   counts. `F5` loads the folder again after changing files on disk.
3. New routes start at their first section. World files are read at
   session start: the log shows object counts, how many scenery objects were
   drawn from real `.s` shapes (points and triangles), how many fell back to
   stand-ins and why, and which CC0 textures were used. Build a session from
   the menu with the route selected. Switches on an OpenRails route are the
   `TrJunctionNode` switches in its `.tdb`; set one by name from `G` while
   driving when it is the next switch ahead.

The sample is in the repository at `assets/openrails/SampleLine` and is
added automatically when you run from the repo folder. Type
`assets/openrails` in the folder field to load both the sample route and
the sample train.

## Known limits

- `.s` shapes: text shapes with `points` and `indexed_trilist` primitives are
  drawn. Binary shapes and shapes with other primitive layouts fall back to
  the simple stand-in with a log line. Shape matrices and animations are not
  applied, and only one material per shape is used (its first image).
- Textures: only PPM (P6) files in a CC0-marked `textures` folder are used.
  `.ace` and `.dds` textures are not read.
- Roads and track shapes from `.w` files stay counted only. Terrain is a
  flat ground plane from the tile bounds, not a height field from the `.w`
  file.
- Scenery is kept only near the loaded track line (about 150 m to the side,
  420 m along) and capped at 50 / 110 / 200 objects for Low / Medium / High.
- A switch change with `G` applies at once only when the switch is more
  than 25 m ahead. On or past the switch, the old path stays until the next
  session.
- Terrain: Open Rails binary `.t` terrain files are not read. Heightfield
  terrain comes from `terrain.ron`; without it the ground is a flat plane.
- Textures: compressed SIMISA ACE wrappers, ACE structured channel data,
  ACE surface formats other than DXT1/3/5, and DDS formats other than
  DXT1/3/5 or simple 32-bit BGRA are not read. They log the reason and use a
  plain colour. PPM still needs the CC0 marker.
- The electric hum and rain are visual and audio only; there is no overhead
  wire model, and rain does not make the rail slippery.
- Signal logic is simple block logic. There is no interlocking, no route
  setting and no signal for the next signal behind the train. Signals never
  stop the train.
- The cab interior is static apart from the two handles, the speedometer
  needle and the lamp colours. It is only visible in Cab view.
- The OpenRails folder field is manual typing (no folder browser).
- Timetable mode is a stub and has no timetable file format yet. It never
  forces a schedule.
- `.eng` / `.wag` trains use the built-in vehicle meshes and diesel sound.
- Audio needs a working ALSA/PipeWire device; without one the game runs
  silently.
- Everything was verified headless with Xvfb and software Vulkan
  (llvmpipe). Real GPU frame rate, how the cab and lighting look, and sound
  output on the RX 7600 and the laptop need checking on real hardware.

## Credits

See [CREDITS.md](CREDITS.md). All content is self-made or generated
in code and is CC0; no copyrighted MSTS/OpenRails content is included.
