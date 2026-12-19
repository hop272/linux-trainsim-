# linux-trainsim

A small, open-ended train simulator for Linux, written in Rust with Bevy. Stage 1 is a proof that driving is fun: one hand-made route, one locomotive with three wagons, keyboard driving, basic train physics, two cameras and a minimal HUD.

There is no timetable and no speed limit. Pick a direction, open the throttle and drive as fast as the train allows.

## Requirements

- Linux with a working Vulkan driver. On a Radeon RX 7600 this is the RADV driver from the `vulkan-radeon` package. It is assumed to be installed already.
- Rust 1.97.1 or newer (Bevy 0.20.1 needs it).
- A desktop session (X11 or Wayland; both are built in) and a keyboard.

### Install prerequisites on CachyOS / Arch

The project turns off Bevy's audio and gamepad features, so ALSA and libudev development packages are not needed.

```bash
sudo pacman -S --needed base-devel clang pkgconf rustup libxkbcommon wayland libx11 libxcursor libxi libxrandr libxinerama
rustup default stable
```

If you already use `rustup` and have a stable toolchain, skip `rustup default stable`. Update an old toolchain with `rustup update stable`.

Optional check that Vulkan is visible (install `vulkan-tools` first if this command is missing):

```bash
sudo pacman -S --needed vulkan-tools
vulkaninfo --summary
```

## Build and run

From the repository root:

```bash
cargo run
```

The first build downloads and compiles Bevy, so it can take several minutes. After that, start the game with the same command. The binary is at `target/debug/linux-trainsim` if you prefer to run it directly.

For a faster-running build (longer compile time):

```bash
cargo run --release
```

The game opens a 1280x720 window. Everything in the scene is generated in code; it does not download or load models, textures or fonts.

## Controls

| Key | Action |
| --- | --- |
| `W` or `Up` | Throttle up one notch (0 to 8) |
| `S` or `Down` | Throttle down one notch |
| `A` or `Left` | Release the brake one notch |
| `D` or `Right` | Apply the brake one notch (0 to 5) |
| `R` | Cycle the reverser: Forward, Neutral, Reverse, Forward |
| `C` | Switch camera: chase or cab view |
| `Esc` | Quit |

Notes:

- The train starts with the throttle at 0 and the brake released. Press `W` a few times to pull away.
- The throttle and brake are notches. One key press moves one notch.
- The reverser starts in Forward. Changing the reverser returns the throttle to idle. Stop the train before you reverse direction.
- The brake at notch 5 holds the train on the 2 percent climb.
- There is no speed limit. The locomotive is power-limited, so speed settles where tractive effort, gradient and resistance balance.
- At the end of the line the train stops at the buffer stop. If the throttle is still open, the HUD shows `END OF LINE`. The same applies at the start if you reverse all the way back.

## The route

The route is defined in [`assets/route.ron`](assets/route.ron). It is a 4.5 km single-track branch line, built from seven segments:

| Segment | Length | Curve | Grade |
| --- | ---: | --- | ---: |
| Depot Straight | 420 m | straight | 0.0% |
| Cedar Bank | 760 m | left, 520 m radius | +1.4% |
| Ridge Climb | 620 m | straight | +2.0% |
| Valley Curve | 820 m | right, 430 m radius | +0.8% |
| Mill Descent | 780 m | right, 650 m radius | -1.6% |
| Meadow Run | 700 m | straight | -1.0% |
| Terminus Approach | 400 m | left, 700 m radius | 0.0% |

The route file is compiled into the binary with `include_str!`, so after you edit `assets/route.ron` run `cargo run` again to rebuild. Curve radii must be greater than 0. Lengths must be greater than 0. Grades must be between -20% and 20%.

The track, sleepers, ballast, terrain, trees, station, water tower, barn, telegraph poles and train are all built from Bevy primitives or generated meshes in code.

## Physics

The train is a one-dimensional model (about 218 tonnes):

- Tractive effort: 320 kN at low speed, limited to 2.5 MW above about 8 m/s. Throttle 8 is full power.
- Gradient: gravity acts along the grade under the locomotive. The climb is 2% at its steepest.
- Resistance: rolling resistance is 1.0% of weight plus speed and aerodynamic terms.
- Brake: full service brake gives about 0.85 m/s^2 deceleration on level track.
- At a standstill, brakes and rolling resistance hold the train until throttle and gravity together are larger than the holding force.

Speed is shown in km/h and mph. The reverser sets the direction of tractive effort; if it opposes the current motion, the train slows down first.

## What is in stage 1

- A Bevy app for Linux with Vulkan rendering.
- One data-driven route a few kilometres long, with curves and gradients.
- One locomotive and three wagons, built from boxes and cylinders.
- Keyboard driving with throttle, brake, reverser and two cameras.
- A HUD with km/h, mph, throttle position, brake position, reverser, grade, camera and a controls hint.
- Headless unit tests for route parsing, route geometry and train physics (`cargo test`).

Deliberately not in this stage: timetable, signals, switches, route editor, networking, accounts, money, servers, sound and downloaded art assets. The route data, physics step, world builder and HUD are separate modules, so later stages can add more routes, trains and driving features without changing the core physics.

## Project layout

| Path | Purpose |
| --- | --- |
| `assets/route.ron` | Route data: name, segments, curve radius, length and grade |
| `src/main.rs` | App setup, keyboard input and the frame update order |
| `src/route.rs` | Route data parsing and the baked track centre line |
| `src/train.rs` | Train state, physics, locomotive and wagons |
| `src/world.rs` | Terrain, track, scenery, lighting and cameras |
| `src/hud.rs` | On-screen speed, throttle, brake and controls hint |

## Tests

```bash
cargo test
```

The tests do not open a window or need Vulkan. They check the embedded route file, route geometry and the physics model.
