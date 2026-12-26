# linux-trainsim

A Linux train simulator in Rust and Bevy. It loads OpenRails routes and
trains, and it has an Open World mode built from open map data.

**Status: work in progress.** Some parts are rough and some are not done
yet. Expect bugs and changes.

## What it is

- **OpenRails route loading.** Load routes and trains you already have on
  your computer. The loader reads the `ROUTES` and `TRAINS` folders with no
  conversion step. It reads track, terrain, scenery, shapes, textures, cab
  views, sounds, consists and activities.
- **Open World mode.** Pick any start and end on the railway line and any
  train. The game builds the world along the line while you drive.
- **Built-in routes and trains.** Built-in routes and British trains work
  with no extra files.

**Project status:** this is early work. Today you can drive Open World
from Network Rail and OpenStreetMap data around the train, with stations,
terrain and loading of other areas. More work is in progress.

There is no timetable, no account and no server.

## Requirements

- Linux
- A working Vulkan driver
- A Rust toolchain (edition 2024, Rust 1.97.1 or newer)
- X11 or Wayland
- ALSA for sound

Install the system libraries for your distro.

**Arch / CachyOS:**

```sh
sudo pacman -S --needed base-devel clang pkgconf libxkbcommon wayland \
    libx11 libxcursor libxi libxrandr libxinerama alsa-lib
```

**Ubuntu / Debian:**

```sh
sudo apt install build-essential pkg-config libasound2-dev \
    libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev \
    libxrandr-dev libxinerama-dev libvulkan1 mesa-vulkan-drivers
```

Without `alsa-lib`, the game runs with no sound.

## Build and run

```sh
git clone https://github.com/hop272/linux-trainsim-.git
cd linux-trainsim-
cargo run --release
```

On a laptop, start with Low or Medium quality in Options.

If a plain cargo command fails on display libraries, use the headless
wrapper `tools/proof_display.sh`:

```sh
tools/proof_display.sh cargo build --release --offline
```

## Controls

| Key | Action |
| --- | --- |
| `F2` | Settings |
| `F5` | Rescan content folder |
| `1` to `6` | Views: cab, chase, side, overhead, trackside, free |
| `C` | Switch cab / chase |
| `B` | Browse content folder / snap chase camera |
| `T` | Next trackside spot |
| `F6` | Save |
| `F9` | Resume a save |
| `F3` | FPS counter |
| `F4` | Sound list |
| `F7` / `F8` | Hour step back / forward |
| `Y` | Next weather |
| `Z` | Electric supply override |
| `Esc` | Pause |
| `F10` | Content report |
| `W` / `S` | Throttle up / down |
| `A` / `D` | Brake release / apply |
| `R` | Reverser |
| `Space` | Horn |
| `H` | Bell |
| `F1` | Key list |
| `F12` | Clean view (hide or show the on-screen display) |
| `U` | Speed units km/h / mph |

Press `F1` in the game to see the full key list.

## Load a route

1. Start the game and press `F2`.
2. Click **Browse...** in the OpenRails content folder row, or press `B`.
3. Pick the folder that holds `ROUTES` and `TRAINS`, or a folder with a
   `.trk` file. Press `Space` to use it.
4. Press `Esc` to go back. The folder is saved for the next start.
5. Press `F5` to rescan after you add content.
6. Pick the route and press **Start driving**.

The self-made sample route is in `assets/openrails/SampleLine`. Pick
`assets/openrails` in the browser to load it.

OpenRails and MSTS content is not shipped with the game. The game reads
files you already have on your computer.

## Data sources

- **Network Rail Track Model** (Great Britain): real track centrelines and
  switches. The player picks the zip in Options or puts it in `localdata/nwr/`.
  The game reads the zip read-only and does not ship it.
- **OpenStreetMap**: railway lines, stations, platforms, buildings, roads,
  water and land use. Search uses OpenStreetMap Nominatim.
- **Copernicus DEM GLO-30**: ground heights.
- **Natural Earth**: map background.
- **Open-Meteo**: live weather.

OS Open Zoomstack is no longer used.

Full notices are in [CREDITS.md](CREDITS.md) and
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Checks

Run these checks before you send a change:

```sh
cargo fmt --all --check
tools/proof_display.sh cargo test --release --offline
tools/proof_display.sh cargo build --release --offline
```

`tools/proof_display.sh` uses a private temp folder and software Vulkan, so
it also works without a display.

## Get in touch

Use the GitHub issues for bugs and ideas.

## Licence

`linux-trainsim` is released under the Anti-Capitalist Software License
v1.4. See [LICENSE](LICENSE).

Third-party parts keep their own licences. See
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and
[CREDITS.md](CREDITS.md).

OpenRails and MSTS content is not included.

## A note

This is a hobby project. I make it because I want a good free train
simulator for Linux. Things will break and change.

## AI disclosure

This project is built with the help of AI coding assistants. See
[AI_DISCLOSURE.md](AI_DISCLOSURE.md).
