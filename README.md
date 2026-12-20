# linux-trainsim

A small, open-ended train simulator for Linux, written in Rust with Bevy
0.20.1 and Vulkan. Pick a route and a train, and drive. There is no
timetable, no speed limit, no account, no network and no server.

This is **stage 2**: a big realism push over stage 1 with cameras, a menu,
sound, real British trains, PBR graphics and OpenRails/MSTS content loading.

## Features

- **Cameras.** Six views with the number keys, like Open Rails: `1` cab,
  `2` chase, `3` side, `4` overhead, `5` trackside, `6` free. Hold the
  right mouse button to look around in the cab or orbit the train in
  chase and free views. Mouse wheel zooms. `C` toggles cab/chase, `B`
  snaps the chase camera behind the train, `T` jumps to the next
  trackside spot. `Q`/`E` lower and raise the free camera.
- **Menu.** Main menu with route picker, train picker, Start, Settings
  and Quit. Settings has graphics quality (Low / Medium / High), sound
  volume, mouse sensitivity, the OpenRails folder status and the full
  controls list. Pause menu (Esc): resume, restart, main menu, quit.
  Mouse and keyboard both work. Settings are saved to
  `~/.config/linux-trainsim/settings.ron` (or `$XDG_CONFIG_HOME` /
  `$LINUX_TRAINSIM_CONFIG_DIR`).
- **Quality levels.** Low is for laptops with integrated graphics (for
  example the Ryzen 7 8440HS with 16 GB): smaller textures, fewer trees
  and bushes, no sun shadows, shorter fog, no smoke, fewer sleepers.
  Medium adds shadows, more trees, light smoke and longer fog. High adds
  4-cascade shadows, 128 px normal-mapped textures, thick smoke,
  headlight shadows and the most trees and bushes.
- **Audio.** Diesel engine idle and load loops that follow throttle and
  speed, wind that rises with speed, brake squeal at low speed under
  braking, horn on `Space`, and wheel clacks over rail joints every 18 m.
  Horn and clacks are positional 3D sounds at the locomotive. Master
  volume comes from Settings. All sounds are generated in code as WAV
  at session start, so there are no binary audio files.
- **Real trains.** Real British classes with real numbers and real
  specs in `assets/trains.ron`:
  - **GBRf Class 66**, no. 66752, with eight HOA coal hoppers: 2,460 kW,
    409 kN starting tractive effort, 729.6 t total, 120 km/h.
  - **InterCity 125 HST**, power cars 43159 + 43160 with four Mk3
    coaches: 4,500 kW, 358 kN, 301.5 t, 201 km/h.
  - **Northern Class 158**, 158 752 + 158 851 two-car DMU: 426 kW,
    60 kN, 76.6 t, 145 km/h.

  Each vehicle is a multi-part mesh built in code: underframe, bogies
  with wheels and brake blocks, body, roof, cab glazing, doors, side
  windows with pillars, grilles, roof fans, exhaust, buffers, couplers
  and headlights/marker lights. Physics uses each train's own mass,
  power, tractive effort, brake force and maximum speed.
- **Graphics.** PBR materials with base-colour and normal maps for
  ballast, rail (web and bright running head), sleepers, grass and
  gravel. Gradient sky dome with clouds and a sun glow that follows the
  camera, directional sun with cascaded shadows, distance fog and haze.
  Station with platform, building, canopy, benches and name boards;
  water tower, barn, telegraph poles with wires; layered conifers,
  clustered broadleaf trees and lineside bushes; exhaust smoke puffs
  and two spot headlights on the train.
- **OpenRails / MSTS compatibility.** Load routes and trains from a
  local folder at run time; no converter step is needed. The loader
  reads the MSTS text block format (UTF-16LE/BE as shipped by MSTS and
  OpenRails, or UTF-8):
  - `<route>.trk`: route name, description and `TrackDB` file name.
  - `*.tsection.dat`: track sections (length, curvature, grade).
  - `<route>.tdb`: track node order.
  - world `.w` files: counts `TrackObj`, `RoadObj` and `Static` scenery
    objects.
  - `.sd` shape definitions and `.s` shape names.
  - `.eng` and `.wag`: mass, power, tractive effort, maximum speed and
    brake force, with unit conversion (`t`, `kg`, `kW`, `MW`, `hp`,
    `kN`, `N`, `mph`, `km/h`, `m/s`). Loaded engines become drivable
    trains with their wagons.

  Routes from the folder add to the route picker and trains add to the
  train picker. A self-made CC0 sample ships in
  `assets/openrails/SampleLine` (2.2 km, ten sections) and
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
git clone -b stage-2 https://github.com/hop272/linux-trainsim-.git
cd linux-trainsim-
cargo run --release
```

`alsa-lib` is new in stage 2 (Bevy audio). If the window does not open,
check your Vulkan driver (`vulkaninfo`).

### Ubuntu / Debian (including the laptop)

```sh
sudo apt install build-essential pkg-config libasound2-dev \
    libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev \
    libxrandr-dev libxinerama-dev libvulkan1 mesa-vulkan-drivers
```

Install Rust with `rustup` if needed, then:

```sh
git clone -b stage-2 https://github.com/hop272/linux-trainsim-.git
cd linux-trainsim-
cargo run --release
```

On the laptop start with Low or Medium quality (Settings, or `G` in
Settings to cycle). For development `cargo run` also works; stage 2's
debug profile is optimised but slower to compile.

### Tests

```sh
cargo test
```

The 22 tests cover route parsing and geometry, train physics, reverser,
camera angles and labels, menu cycling, settings round trip, generated
audio WAV data, procedural noise, train specs and the OpenRails loader
and sample content.

## Controls

| Key | Action |
| --- | --- |
| `W` / `Up` | Throttle up (8 notches) |
| `S` / `Down` | Throttle down |
| `A` / `Left` | Release brake (5 notches) |
| `D` / `Right` | Apply brake |
| `R` | Reverser: Forward, Neutral, Reverse |
| `Space` | Horn |
| `Esc` | Pause / resume in game; back / quit in menu |
| `1`..`6` | Camera: cab, chase, side, overhead, trackside, free |
| `C` | Toggle cab / chase |
| `B` | Snap chase camera behind train |
| `T` | Next trackside spot |
| Right mouse | Look in cab / orbit in chase and free |
| Mouse wheel | Zoom (chase, free) |
| `Q` / `E` | Free camera down / up |
| Menu: `Left`/`Right` | Pick route |
| Menu: `Up`/`Down` | Pick train |
| Menu: `Enter` | Start |
| Menu: `F2` / `Tab` | Settings |
| Settings: `G`, `-`/`=`, `,`/`.` | Quality, volume, mouse sensitivity |
| Settings: `F5` | Rescan the OpenRails folder |

In the pause menu: `Esc` or `Enter` resumes, `Backspace` restarts, or
click Resume / Restart / Main menu / Quit.

## Using OpenRails / MSTS content

1. Open `~/.config/linux-trainsim/settings.ron` and set
   `openrails_folder: "/path/to/your/folder"`. The folder can be a single
   route folder (one containing a `.trk` file) or a routes folder whose
   immediate sub-folders each contain a `.trk` file. Trains (`.eng` and
   `.wag`) are found anywhere under the folder, up to six levels deep.
2. Start the game. The routes and trains are added to the pickers, and
   the log shows counts. You can also press `F5` in the Settings screen
   after changing the setting.
3. New routes start at their first section. World files are summarised
   in the log (track, road and scenery object counts); arbitrary MSTS
   scenery shapes and roads are not drawn yet.

The sample is in the repository at `assets/openrails/SampleLine` and is
added automatically when you run from the repo folder. Point
`openrails_folder` at `assets/openrails` to load both the sample route
and the sample train.

## Known limits

- `.tsection.dat` files must provide track sections as
  `TrackSection ( index length_m curvature grade_percent )`, the layout
  used by the sample. Other third-party layouts may not convert yet; the
  game logs a clear error and keeps the built-in routes.
- MSTS `.s` shapes, roads and terrain from `.w` files are counted and
  reported but not rendered. Train .eng/.wag files map to the built-in
  detailed British vehicle meshes.
- Steam and electric engines load with their specs but use the diesel
  sound set and a diesel-style model.
- Audio needs a working ALSA/PipeWire device; without one the game runs
  silently.
- Everything was verified headless with Xvfb and software Vulkan
  (llvmpipe). Real GPU frame rate, sound output and how the lighting
  looks on the RX 7600 and the laptop need checking on real hardware.

## Credits

See [CREDITS.md](CREDITS.md). All game content is self-made or generated
in code and is CC0; no copyrighted MSTS/OpenRails content is included.
