# linux-trainsim

A small, open-ended train simulator for Linux, written in Rust with Bevy
0.20.1 and Vulkan. Pick a route, a train and a drive mode, and drive freely.
There is no timetable to obey, no account, no network and no server.

This is **stage 6**. It does not add new trains, routes or scenery. It makes
OpenRails / MSTS content load, fixes the menus, and adds sound checks and a
content report:

- **Real OpenRails routes and trains.** Real `ROUTES` / `TRAINS` folder
  layouts load: `.trk` files at any depth, `.tdb`, `tsection.dat`,
  `.w` world files, binary SIMISA `.s` shapes (with matrices, materials and
  textures), `.sd` files, `.ace` textures (compressed `SIMISA@F`, DXT1/3/5,
  16-bit colour and structured channels), `.dds` and `.png` textures, and
  `.eng` / `.wag` trains that draw their own shape meshes and textures. A box
  with no texture is the last resort, and the log and content report say why.
- **Folder browser.** Settings has a **Browse...** button (key `B`). Browse
  the file system, open folders, and click **Use this folder**. The folder
  is remembered. The browser shows what was found and shows an error line
  when nothing was found.
- **Route and train lists.** The main menu shows all routes (built-in and
  OpenRails) by their real names in a clickable list, and all trains in a
  second list. Routes found in the picked folder appear there at once.
- **Menus that fit.** Main menu, Settings, folder browser, pause menu and
  the content report page are laid out for 1280x720 and larger screens
  (1920x1080, 2560x1440), with wrapped text and scrolling lists.
- **Sound.** Diesel engine idle and load, electric hum, wind ambience, brake
  squeal, horn on `Space`, AWS warning tone, signal cue and rail-joint clacks
  all play through Bevy audio (ALSA / PipeWire). `alsa-lib` is needed (see
  below). The content report has an `Audio` line.
- **Content report.** The pause menu has **Content report (F10)**. It shows
  what loaded, what failed and why: folder, routes, trains, shapes, textures,
  scenery, terrain and audio. The same lines are printed to the log.

## Features from earlier stages (still here)

- **Time of day and weather.** Settings, pause menu, or `F7` / `F8` for
  time; `Y` or the pause menu for Clear, Overcast with rain, or Fog.
- **Signals, AWS and switches.** Block signals with aspects, AWS signal
  warning (Settings or `K`; `X` cancels), and `G` to set the next switch.
- **Speed limits.** The HUD shows the current limit, the next limit and its
  distance. Overspeed only warns; the light brake assist can be turned off
  (`L`). It never stops you.
- **Save and resume.** Pause menu **Save session** (`F6`), main menu
  **RESUME** (`F9`). Format version 1; bad saves are refused with a reason.
- **Cameras.** `1`..`6`: cab, chase, side, overhead, trackside, free.
  Right mouse looks or orbits, wheel zooms. `C` toggles cab/chase, `B`
  snaps behind the train, `T` changes the trackside spot. In free view,
  `I` / `K` fly along the line, `J` / `L` strafe, `Q` / `E` move down/up,
  `Shift` is 4x, `N` jumps to the next station, `M` to the next limit sign.
- **Built-in routes and trains.** Three self-made built-in routes (Cedar
  Valley Line, Pennine Moors Line, North Pennine Main Line) and five
  self-made trains (GBRf Class 66 with HOA hoppers, InterCity 125 HST,
  Northern Class 158, Avanti Class 390 Pendolino, BR green Class 08).
- **Self-made OpenRails sample.** `assets/openrails/SampleLine` (2.2 km) and
  `assets/openrails/Trains/Sample` are added when the game runs from the
  repository. No copyrighted MSTS or OpenRails content is included.

## Build and run on Linux

Tested on CachyOS (Arch-based) with a Radeon RX 7600. The game is Linux-only
and needs a working Vulkan driver.

### CachyOS / Arch

```sh
sudo pacman -S --needed base-devel clang pkgconf rustup \
    libxkbcommon wayland libx11 libxcursor libxi libxrandr libxinerama \
    alsa-lib vulkan-radeon
rustup default stable
git clone -b stage-6 https://github.com/hop272/linux-trainsim-.git
cd linux-trainsim-
cargo run --release
```

**Sound needs `alsa-lib`.** Install it with `sudo pacman -S alsa-lib` (the
command above already includes it). Without it, Bevy audio cannot open a
sound device and the game runs silently. PipeWire or PulseAudio with ALSA
support also works, because Bevy audio uses the ALSA interface.

### Ubuntu / Debian (including the laptop)

```sh
sudo apt install build-essential pkg-config libasound2-dev \
    libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev \
    libxrandr-dev libxinerama-dev libvulkan1 mesa-vulkan-drivers
```

Install Rust with `rustup` if needed, then clone `-b stage-6` and run
`cargo run --release`. On the laptop start with Low or Medium quality
(Settings, or `G` in Settings).

### Checks

```sh
cargo fmt --all --check
cargo check --all-targets
cargo build
cargo test
```

The tests are self-contained and use only synthetic, self-made fixtures.

## How to use OpenRails content

1. Start the game. Go to **Settings** (`F2`), then click **Browse...** in the
   OpenRails folder row (or press `B`).
2. The folder browser opens at the saved folder, or at your home folder if
   none is saved. Click a folder to open it, `.. (up one folder)` or
   **Up one level** to go up, or press `Enter` on a folder.
3. Point the browser at the folder that holds `ROUTES` and `TRAINS` (for
   example the OpenRails content root), or at one route folder that holds a
   `.trk` file. A folder with a `.trk` inside is marked
   `[route found here]`; one with a `ROUTES` sub-folder is marked
   `[Routes folder]`.
4. Click **Use this folder** (or press `Space`). The line at the top shows
   what was found, for example `Found 2 route(s) and 1 train(s) in ...`, or
   an error line such as `No .trk route file found ...`.
5. Click **Cancel** or press `Esc` to go back to Settings. The folder is
   saved in `settings.ron` and is loaded again at the next start.
6. Go back to the main menu. The route list shows every built-in route and
   every route found in the folder, by its real route name, marked
   `[OpenRails]`. Click a route to select it. Click a train in the train
   list to select it; trains from the folder are marked `(OpenRails)`.
7. Press **Start driving** (or `Enter`).
8. While driving, press `Esc`, then `F10` (or click **Content report**) to
   see what loaded and what failed. The same lines are in the log window
   where you started the game.

The self-made sample is at `assets/openrails/SampleLine` and
`assets/openrails/Trains/Sample`. Pick `assets/openrails` in the browser to
load both the sample route and the sample train.

### Sound check on a desktop

1. Install `alsa-lib` (`sudo pacman -S alsa-lib` on CachyOS).
2. In Settings, set **Sound volume** above 0 (default is 80%).
3. Start a session. You should hear the engine idle and wind ambience at
   once, the engine note rise with `W` and speed, and rail clacks as you
   move.
4. Press `Space` to hear the horn.
5. Turn **AWS signal warning** on in Settings (`K`) and drive past a
   Caution or Danger signal. You should hear the two-tone AWS warning and
   see the sunflower lamp on the HUD. `X` cancels it.
6. If you hear nothing, check the log for `Audio ready: 8 generated sounds`
   and `No audio device found` from Bevy audio.

## Using OpenRails / MSTS content: what is read

- `ROUTES` / `TRAINS` layouts. `.trk` files are found at any depth under the
  picked folder (up to eight folder levels, hidden folders skipped), so
  `ROUTES/<Route>/<Route>.trk` and `ROUTES/<Route>/Sub/<Route>.trk` both
  work. Route names come from the `.trk` `Name` block.
- `.trk`, `.tdb`, `tsection.dat` and `.w`: UTF-16LE/BE, UTF-8, and
  `SIMISA@F` compressed text. `tsection.dat` is read from
  `OpenRails/tsection.dat`, the route folder, `GLOBAL/tsection.dat` next to
  the routes folder, and local `*tsection*.dat` files.
- `.w` world files: `Static` scenery objects are drawn from their `.s`
  shapes with their position, facing and scale when the shape can be read
  (first 50 / 110 / 200 objects near the line for Low / Medium / High,
  within 150 m to the side and 420 m along). `TrackObj` and `RoadObj` stay
  counted in the log.
- `.s` shapes: text shapes and binary SIMISA shapes (`SIMISA@@` with a
  binary sub-header, or `SIMISA@F` compressed). Binary shapes read points,
  UV points, normals, matrices and the matrix hierarchy, images, textures,
  primitive states, vertex states, the first distance level, sub-objects,
  vertices and `indexed_trilist` primitives. Each texture uses its own mesh
  and material.
- `.sd` descriptor files are scanned for shape names; the shape itself is
  looked up by file name recursively under the route folder, `Shapes`
  folders, `GLOBAL/Shapes`, and (for trains) the train folder and the route
  folder.
- `.ace` textures: `SIMISA@F` compressed, `SIMISA@@` uncompressed, or raw
  body; channel table; `RawData` DXT1, DXT3, DXT5, BGR565, BGRA5551 and
  BGRA4444 (full-size mip); and structured channel data (1-bit or 8-bit
  Red / Green / Blue / Alpha / Mask channels). Missing or unreadable
  textures draw as a visible magenta and grey checker pattern and add a
  `Textures:` line to the report. `.dds` (DXT1/3/5 or 32-bit) and `.png`
  (8/16-bit, non-interlaced) are read too. `.ppm` is only used in a folder
  with a `CC0.txt` marker.
- `.eng` / `.wag`: mass, power, tractive effort, maximum speed, brake force,
  `WagonShape` (or `Shape`) and `Size ( width height length )`. Each vehicle
  with a shape draws the shape's own meshes and textures, fitted to the
  vehicle length. When a shape cannot be read or has no triangles, the
  vehicle falls back to the code-built box and the report gives the reason.
  Trains are still driven by the game's own physics.

## Known limits

- `.s` shapes: lod level 0 only, `indexed_trilist` primitives only, no
  animations, no skinning, no interlaced PNG, no ACE formats outside the
  list above. Text `.s` files with `matrix` blocks are not transformed.
- `.w` files must be text (UTF-16 or `SIMISA@F` compressed text); binary
  world files are not read. Scenery is kept only near the loaded track line
  (about 150 m to the side, 420 m along) and is capped at 50 / 110 / 200
  objects. Roads and track shapes from `.w` files stay counted only.
- Terrain: Open Rails binary `.t` terrain files are not read. Heightfield
  terrain comes from `terrain.ron`; without it the ground is a flat plane.
  Real routes therefore draw their own shapes over a flat ground.
- Textures that are missing or unreadable show the checker pattern, not a
  plain colour. A shape whose texture is a different file type (for example
  `.bmp` or `.tga`) needs conversion to `.png` or `.dds`.
- `.eng` consists: wagons are taken from the `.wag` files beside the engine
  in the same trainset folder; `.con` consist files are not read. All
  OpenRails trains use diesel sound and the built-in physics.
- Routes found in the picked folder join the built-in routes. The sample
  route in the repository is always added when the game runs from the repo
  folder.
- The OpenRails folder field is now the folder browser; there is no typed
  path box.
- Signal logic is simple block logic; there is no interlocking. Signals
  never stop the train. Timetable mode is a stub.
- Audio needs a working ALSA / PipeWire device. Without one the game runs
  silently (`No audio device found` in the log).
- Everything was checked headless with Xvfb and software Vulkan (llvmpipe),
  with synthetic fixtures only. Real GPU frame rate, a real desktop, real
  sound output and real BNSF Starter Route content need checking on your
  own machine.

## Open World mode

Open World mode builds the world live along any railway line you pick on a
map, from OpenStreetMap and Copernicus DEM data. See
[OPEN_WORLD.md](OPEN_WORLD.md) for how to start a drive, the controls,
settings, graphics features, texture credits and build steps.

## Licence

linux-trainsim is proprietary software. The game code and the game content
are proprietary: copyright (c) 2026 Struan Mountford, all rights reserved.
The source is visible for reference only. People may buy and play a released
copy of the game for their own personal use. See [LICENSE](LICENSE).

## Credits

See [CREDITS.md](CREDITS.md) and [THIRD_PARTY.md](THIRD_PARTY.md). All game
content is self-made or generated in code; no copyrighted MSTS/OpenRails
content is included.
