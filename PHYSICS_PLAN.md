# Real OpenRails train physics for linux-trainsim

Plan only; no sim code changes. Each vehicle will sit on its own wheels and bogies, carry its own mass and forces, and connect to neighbours through couplers, following OpenRails. Sources: repo on `main`; OpenRails `Train.cs`, `TrainCar.cs`, `MSTSWagon.cs`, `MSTSLocomotive.cs`, `MSTSBrakeSystem.cs`, `AirSinglePipe.cs`, `Traveller.cs`; <https://www.openrails.org/learn/physics/> and <https://www.coalstonewcastle.com.au/physics/>.

## 1. Goal and "done" on screen

OpenRails and MSTS routes and trains should look and behave as in OpenRails, using its formulas and constants. No visual tilt added to a one-speed train. No new trains or routes.

Done means:

- Wheels and bogies sit on railheads at their own places. On Pennine Moors climbs and dips the body pitches with the rail under its bogies; no wheel lifts at crests or dips.
- On curves the body follows real track cant when route data gives it. Class 390 tilts as OpenRails does: up to 8 degrees, above 50 km/h.
- Each car has its own mass and speed. Coupler slack runs out car by car; couplers carry pull and push forces.
- The train coasts and slows on grades from per-car gravity and resistance. It holds or rolls away on a hill according to force.
- The locomotive obeys OpenRails power, force and wheel-grip limits.
- Brakes act per car through the brake pipe and shoes, with delay along the train; skid is capped by grip.
- The same works on built-in Pennine Moors (Class 66 + 8 hoppers, HST, Class 158, Class 390, Class 08) and on real BNSF Scenic Sub and Pennine Moors OpenRails content.

`proper`, `no stand-in` and `matches OpenRails` are the acceptance rules.

## 2. What the sim does today

- **One state for the whole train.** `TrainState` (`src/train.rs`) has one `s_front`, one `speed_mps`, and totals for mass, power, traction and brake from `trains.rs` or `openrails_trains.rs`.
- **Yaw only placement.** `update_vehicle_transforms` puts each vehicle root at `track.sample(s_front - center_offset)` with position and yaw only. Wheels and bogies are fixed child meshes (`train_mesh.rs`, `train_build_a.rs`, `train_build_b.rs`); real `.s` shapes are flattened to one mesh (`train_shape.rs`). Rail height under the ends changes, the body stays level, and wheels lift.
- **One grade, generic resistance.** `step_physics` uses the grade at the locomotive centre times total mass, one generic resistance formula (`ROLL_C0/C1/C2`), no starting friction and no curve resistance.
- **Traction, brakes and couplers are simple.** One power/force limit, no grip limit, one constant brake force applied at once, no air delay, no shoe friction or skid limit, no coupler slack or forces. All cars move as one block.
- **Data and save.** `.eng` / `.wag` values are summed into totals; per-car mass, brake and length are mostly dropped. `save.rs` v1 stores one `s_front`, speed, throttle, brake and reverser; `hud.rs`, `cab.rs`, `drive.rs` read `TrainState`.

OpenRails does it differently: every `TrainCar` has its own traveller, speed, mass, forces and brakes. Each axle and bogie is placed at its own offset (`Traveller`, `CalcElevationPositionOffset`), and the body centre line is fitted through those points by weighted linear regression (`TrainCar.ComputePosition`, `TrainCarPart.AddWheelSetLocation` / `FindCenterLine`). Per-car gravity, Davis and starting resistance, curve resistance, couplers, tractive effort, adhesion, air brakes and tilt all follow from that. No curve roll without cant; a non-tilting car does not lean on a plain curve.

## 3. OpenRails pattern

- **Position and fit:** `TrainCar.ComputePosition`, `TrainCarPart.AddWheelSetLocation`, `AddPartLocation`, `FindCenterLine`; `Traveller.CalcElevationPositionOffset`, `GetCurveData`. Axle at own offset; weighted line fit; body forward from fit; roll about `BogiePivotHeightM`; reference 0.275 m above track origin; cant from `PhysElevTable`, `VisElevTable`, `ElevOffsetM`. Average cant and radius over bogie offsets (`TrainCar.UpdateCurvePhys`); cant angle = `asin(SuperElevationM / TrackGaugeM)`; straight radius 0.
- **Gravity:** `TrainCar.UpdateGravity`: `GravityForceN = Mass * g * rise`, `rise` = forward vector Y; percent = `100 * rise / sqrt(1 - rise^2)`.
- **Resistance:** `MSTSWagon` Davis/starting code and `TrainCar.UpdateCurveForce`. Davis high-speed force; below 5 mph interpolate from starting friction `Friction0N`; bearing temperature, axle-load track depression; curve base `g*Mass*WagonCoefficientFriction*(TrackGauge+RigidWheelBase)/(2*Radius)` plus speed term `g*tonnes*1.5*|v^2/R - g*Cant/Gauge|`.
- **Traction and adhesion:** `MSTSLocomotive.GetAvailableTractionForceN`, `UpdateTractiveForce`, `UpdateDriveForce`, `UpdateFrictionCoefficient`, traction curves. Power/force caps, throttle response, max speed cutoff, axle limit; Curtius-Kniffler `A/(v_kmh+B)+C`, weather factor, loco clamp 0.05..0.8; wagon friction default 0.35.
- **Brakes:** `AirSinglePipe`, `MSTSBrakeSystem`, `TrainCar.GetBrakeShoeFrictionFactor`, `UpdateBrakeSlideCalculation`. Cylinder pressure gives shoe force; friction depends on speed; force capped by wheel/rail grip.
- **Couplers:** `Train.ComputeCouplerForces`, `SetupCouplerForceEquations`, `SolveCouplerForceEquations`, `FixCouplerForceEquations`; `TrainCar` getters. One unknown per joined pair; tridiagonal solve; free slack then stiffness. Simple defaults: stiffness 2e7 N/m, max slack 0.03 m (0.035 m second limit).
- **Speeds and layout:** `Train.UpdateCarSpeeds`, `UpdateCouplerSlack`, `CalculatePositionOfCars`. Per-car `dv = F/m*dt`; tip-to-tail start; layout from rear traveller with slack.
- **Tilt:** `TrainCar.UpdateTilting`. Ideal `asin(v^2/(g*R))` clamped 0.99; demand = clamp(ideal - cant, 0, 8 deg); min speed 50 km/h; smoothed.
- **Constants:** `g = 9.80665`; bogie height 1.06 m; bogie centres = length - 4.3 m; rigid wheelbase 1.6764 m freight / 2.4384 m passenger; wheel radius 0.4572 m; gauge 1.435 m standard.

Coals to Newcastle gives the same physics in worked form (Davis `A+B*V+C*V^2`, gradient `W*sin(angle)`, curve resistance `W*F*(D+L)/(2r)` plus speed term, shoe friction falling with speed, coupler slack zones). Use it to check a formula; use OpenRails source for exact code.

## 4. Dependencies, gates and rules

**When written:** `main` is `d9ef0ef`. These remote branches are not in `main`:

- `stage-12-13`: real OpenRails track drawing and visuals (`openrails_frame.rs`, `terrain_overlay.rs`, `terrain_overlay.wesl`, `world_index.track_shapes`, `AppState::Preparing`, mirrored camera projection). Job 2 onward uses its world and track frame.
- `terrain-fix`: draws terrain overlay two-sided in mirrored view. Physics does not use it, but BNSF ground-and-rail proofs need it.
- `train-path`: makes the train follow real rail shapes from route `.tdb` / `tsection.dat` data. Exists on remote (tip `ec12460`), not in `main`. Job 2 must sample track through the same path API that `train-path` lands; do not build a second track path. BNSF rail-height checks wait for it.

**Gate before Job 2 and later:** check all three are in `main` (`git log main` or GitHub). If one is missing, stop and tell Struan. Job 1 is data only and can start on `main`. Do not copy code from those branches.

**Cant data.** OpenRails reads cant from track vector section elevation tables (`Traveller.GetCurveData` reads `PhysElevTable`; `CalcElevationPositionOffset` reads `VisElevTable`, `ElevOffsetM`). The track path must expose the same tables. If not, Job 4 adds reading real elevation data from route files. Never invent cant. Built-in RON routes have zero cant today (open question 3).

**Rules for every job:**

1. Read `AGENTS.md` and this plan; read the OpenRails methods named in the card before coding.
2. New branch from `main`, fresh clone in a clean folder where practical. Do not change `main` or other branches.
3. Never commit MSTS/OpenRails content. Unpack real BNSF Scenic Sub and Pennine Moors content in a temp folder outside the repo (e.g. `/tmp/linux-trainsim-content/`) and delete it after testing. Do not commit screenshots.
4. Show proof screenshots in the reply, then delete them.
5. Run `cargo test` plus `cargo build` or `cargo check`. Keep every test passing. Do not weaken a test or hide an error.
6. Report in simple English: what you checked, what failed, what you did not check.
7. **Licence rule for every job: translate OpenRails formulas into our own Rust code. Do not copy C# code, tables or comments.** Open question 1 asks Struan if he wants direct copying instead.

Each card is one agent job for one turn, cut from `main` after its dependencies are merged. Do them in order. Section 8 is the queue.

## 5. Core jobs in order

### Job 1 - Per-vehicle data model and loader

- **Branch:** `physics-01-car-data`, from `main`.
- **Build:** Add `VehiclePhysics` per vehicle: mass, power, max tractive effort, max braking force, max speed, length, bogie centre length, bogie pivot height, axle offsets/count, powered axles, wheel radius, rigid wheelbase, Davis A/B/C, starting friction inputs, coupler values, tilting flag. Read one per `.eng` / `.wag` in `openrails_trains.rs` in consist order, from OpenRails tokens with defaults when missing (bogie centres = length - 4.3 m, rigid wheelbase 1.6764 / 2.4384 m, wheel radius 0.4572 m, bogie height 1.06 m, gauge 1.435 m). Add per-vehicle fields to `trains.ron` for the five built-in trains from published figures; keep existing totals exact. No new trains or routes.
- **Follow:** `MSTSWagon` defaults/tokens; `TrainCar.SetUpWheels`; `MSTSLocomotive` tokens; `Train.PhysicsUpdate` loop order.
- **Files:** `src/trains.rs`, `assets/trains.ron`, `src/openrails_trains.rs`, `src/train_shape.rs`, `src/train.rs`, tests in `trains.rs` and `openrails_trains.rs`. Keep old totals as derived sums for HUD and menus.
- **Test:** Class 66 consist: 9 vehicles, mass 729.6 t, length 20.1 + 8*12.1 = 116.9 m; 12.1 m wagon bogie centres 7.8 m; rigid wheelbase 1.6764 m; wheel radius 0.4572 m. Synthetic `.eng` + `.wag` + `.con` in Rust strings (our own, not real content) gives one `VehiclePhysics` per vehicle and totals equal to the old loader (mass 0.1 t, brake 0.1 kN). Missing tokens take OpenRails defaults. All fields finite and positive except Davis B/C and power on unpowered wagons.
- **Pennine Moors:** spawn all five built-in trains; menu and HUD totals unchanged; each vehicle appears once in order.
- **BNSF Scenic Sub:** real consist from temp folder; every vehicle gets `VehiclePhysics`; same vehicles appear; no new "skipped" lines. Delete temp folder.
- **Depends on:** nothing. **Licence:** translate parsing rules and defaults; do not copy OpenRails code.

### Job 2 - Wheels on rails and body on bogies (first visible win)

- **Branch:** `physics-02-wheels-on-rails`, from `main` after section 4 gate.
- **Build:** Placement module: place every axle/bogie at its own track distance. Sample track at each bogie/axle offset for rail height, heading, grade, curvature. Put bogie pivots and wheel contacts on the rail reference height. Fit body centre line through those points with OpenRails' weighted straight-line fit: position, forward direction (pitch/yaw), mean roll. Spawn bogies and wheels as separate children of the vehicle, and the body as another child. For built-in vehicles change `train_mesh.rs`, `train_build_a.rs`, `train_build_b.rs` so body, bogies and wheels are separate. For real `.s` shapes see Job 3; here use the whole shape as body on the fitted frame, no fake splitting.
- **Follow:** `TrainCar.ComputePosition` (traveller between axles, `AddWheelSetLocation`, `FindCenterLine`, matrix from `fwd`, `side = Up x fwd`, `up = fwd x side`); `TrainCarPart.FindCenterLine` formula; `Traveller.CalcElevationPositionOffset` (0.275 m reference); `BogiePivotHeightM` roll axis; `Train.CalculatePositionOfCars` order.
- **Files:** new `src/physics/mod.rs`, `src/physics/placement.rs`, `train.rs`, `train_shape.rs`, `train_mesh.rs`, `train_build_a.rs`, `train_build_b.rs`, `main.rs` (drive train system), tests in the module and `train_tests.rs`. Keep `TrainState` single-speed; per-car speeds start in Job 7.
- **Test:** Synthetic track via `TrackPath::from_parts`: 100 m level, 800 m +1.8%, 1100 m -1.5%, 700 m curve radius 480 m. Place a 23.0 m coach, 17.0 m bogie centres, two axles per bogie at +/-1.25 m. On +1.8% body pitch = `atan(0.018) = 1.031` deg (tolerance 0.002); front-to-rear bogie height difference 0.306 m (tolerance 1 mm). On -1.5% sign flips. On every sample every wheel contact is within 1 mm of rail top + OpenRails reference offset, including crest/dip joints. On 480 m curve body yaw follows chord between bogie rail points; every axle lies on the curve. No NaN at route ends; front and rear cars use their own offsets, not loco centre.
- **Pennine Moors:** drive Class 66 + 8 hoppers and HST over "Rise to the Moors" (+1.2%), "High Moor Straight" (+1.8%), "Summit Curve" (-0.4%), "Grainby Descent" (-1.5%) with side chase camera. Check wheels stay on railheads, bodies pitch nose-up climbing and nose-down descending, car ends do not lift at crests/dips, couplings do not open gaps. Show proof screenshots, delete them.
- **BNSF Scenic Sub:** before Job 3 check body frame only: no vehicle level on a visible grade or floating at rail ends; body shape one piece. Full wheel check is Job 3.
- **Depends on:** Job 1; `stage-12-13`, `terrain-fix`, `train-path` in `main`. **Licence:** translate placement and line-fit formulas; do not copy OpenRails code.

### Job 3 - Real shape parts on bogies and wheels (BNSF shapes)

- **Branch:** `physics-03-shape-bogies`, from `main` after Job 2. **Build:** Read the `.s` matrix hierarchy (body/bogie/wheel parts), which `shapes.rs` / `train_shape.rs` flattens. Keep part identity using OpenRails rules for finding bogies and wheelsets. Build separate meshes per body / bogie / wheelset; feed offsets to Job 2 placement. If a shape has no usable wheel/bogie matrices, keep the OpenRails fallback: one body on the fitted frame, no guessed cuts.
- **Follow:** `TrainCar.SetUpWheels`, `SetUpWheelsArticulation`, `WheelAxle`, `TrainCarPart` hierarchy, `MSTSWagon` shape part setup, OpenRails shape matrix reader (find in source how wheel/bogie matrices are marked; do not guess from names).
- **Files:** `src/shapes.rs` (or new `src/shape_parts.rs`), `train_shape.rs`, shared helpers in `train_build_a.rs` / `train_build_b.rs` if needed, `physics/placement.rs`, new-module tests.
- **Test:** Synthetic `.s` in a test (our own file) with body matrix, two bogie matrices, two wheel matrices each: two bogies, four wheelsets, offsets match matrix transforms within 1 mm, wheel bottoms on rail reference within 1 mm on +1.8%. Shape with no wheel matrices gives one body, no invented bogies.
- **Pennine Moors:** Class 66 + hoppers still use Job 2 parts; spawn order, length, scale unchanged. **BNSF Scenic Sub:** real `.s` train. Side view on grade: bogie wheels follow rails while body pitches; at crest and dip no wheel buried/floating; bogie frames under body. Show screenshots, delete them.
- **Depends on:** Job 2; real content in temp folder. **Licence:** translate matrix rules; do not copy OpenRails shape-reader code.

### Job 4 - Track cant, body roll and tilting stock

- **Branch:** `physics-04-cant-tilt`, from `main` after Job 2 (may run beside Job 3). **Build:** Add cant (metres, angle) to track samples, read from real track data at bogie positions and averaged over bogie offsets as OpenRails does. Roll body about bogie pivot when cant exists. Add tilting for vehicles that have it (Class 390 in `trains.ron`; real stock with OpenRails tilting setting). Non-tilting cars do not lean without cant. Built-in RON routes stay zero cant (open question 3).
- **Follow:** `Traveller.GetCurveData`, `GetVisualElevation`, `CalcElevationPositionOffset` (`ElevOffsetM`, height offset `0.275 - BogiePivotHeightM`); `TrainCar.UpdateCurvePhys`; `TrainCar.UpdateTilting` (ideal `asin(v^2/(g*R))` clamped 0.99; demand = clamp(ideal - cant, 0, 8 deg); min speed 50 km/h; `TiltingZRot += (demand - TiltingZRot) * dt`; sign from curve and travel direction).
- **Files:** `route.rs` (cant on `TrackSample`, default 0 for RON), `openrails_track.rs` and/or `openrails.rs` / `topology.rs` if cant read from `.tdb` / `tsection.dat` (section 4), `placement.rs`, `train.rs`, `trains.rs`, tests in `route.rs` and placement.
- **Test:** Cant 0.05 m on 1.435 m gauge gives roll `asin(0.05/1.435) = 1.997` deg (tolerance 0.005) about bogie pivot; cant 0 gives 0. Tilt, no cant, R 480 m: 49 km/h demand 0; 50.1 km/h about 2.35 deg; 100 km/h ideal 9.43 clamped to 8.0; after 1 s toward 8.0 tilt = `8*(1-e^-1) = 5.06` deg (tolerance 0.05). Tilt 0 on straight and for non-tilting cars.
- **Pennine Moors:** normal cars upright on curves; Class 390 tilts above 50 km/h on "Windy Corner" (480 m) and "Summit Curve" (900 m), upright below 50 km/h and on straight. Side-view screenshot, delete after. **BNSF Scenic Sub:** bodies lean by real cant on superelevated curves; bogies/wheels stay on rails; no cant data means upright (correct OpenRails behaviour). Screenshot, delete after.
- **Depends on:** Job 2; cant data from `train-path` / `.tdb`; Job 1 tilting flag. **Licence:** translate cant and tilt formulas; do not copy OpenRails code.

### Job 5 - Per-car force model (gravity, Davis/starting and curve resistance)

- **Branch:** `physics-05-car-forces`, from `main` after Job 4. **Build:** Pure module: input one car's fitted orientation, track sample (radius, cant), speed and `VehiclePhysics`; output gravity, straight-track resistance, curve resistance in N. Include low-speed/starting friction, Davis high-speed force, bearing temperature, axle-load track depression, curve base + speed term. Module and tests only; live driving keeps `step_physics` until Job 7. Do not wire a half-model into the game.
- **Follow:** `TrainCar.UpdateGravity`; `MSTSWagon` resistance (`CalcDavisAValue`, `CalcDavisBValue`, `CalcDavisCValue` or equivalent, `DavisDragConstant`, `WagonFrontalAreaM2`, `Friction0N`, below 5 mph interpolation, roller vs friction bearing constants, temperature factor, axle load/track depression); `TrainCar.UpdateCurveForce` (base `g*Mass*WagonCoefficientFriction*(TrackGauge+RigidWheelBase)/(2*Radius)`; speed term `g*tonnes*1.5*|v^2/R - g*Cant/Gauge|`; smoothing as OpenRails).
- **Files:** new `src/physics/forces.rs`, `physics/mod.rs`, tests in `forces.rs`; `openrails_trains.rs` / `trains.rs` only if extra inputs (bearing type, temperature, frontal area) needed.
- **Test:** Gravity: 100 t car, rise `sin(atan(0.018))`, gives 17.65 kN on +1.8%, -14.71 kN on -1.5% (tolerance 0.02 kN); 100 t on +1.0% gives 9.806 kN. Curve: 100 t passenger car, rigid wheelbase 2.4384 m, gauge 1.435 m, friction 0.35, R 480 m, cant 0: base 1.385 kN (tolerance 5 N); total at 100 km/h = 1.385 + 2.365 = 3.750 kN (tolerance 10 N); straight 0. Davis: SI fields A = 500 N, B = 20 N/(m/s), C = 2 N/(m/s)^2 give 500 + 200 + 200 = 900 N at 10 m/s (tolerance 0.5 N); standstill force = `Friction0N`; at 5 mph force = high-speed formula within 0.1%; cold (-20 C) starting force > warm (20 C); heavier axle load raises track depression; roller bearings < friction bearings. Synthetic `.wag` checks `ORTSDavis_A/B/C` and `MaxBrakeForce` / `MaxBrakingForce` fill fields with OpenRails unit conversion.
- **Pennine Moors:** no visible change; run game and check driving is exactly as before (no half-wiring). **BNSF Scenic Sub:** no visible change; synthetic `.wag` tests cover tokens; real values checked in Job 7.
- **Depends on:** Job 1, Job 4. **Licence:** translate gravity, Davis and curve formulas; do not copy OpenRails code.

### Job 6 - Coupler slack and force solver library

- **Branch:** `physics-06-couplers`, from `main` after Job 5. **Build:** Pure solver for N cars: one unknown force per joined pair. OpenRails simple model: slack and stiffness; zero force in free slack; force from displacement beyond slack. Set up and solve the tridiagonal system from neighbouring speed/force differences with the same boundary conditions and sign convention as OpenRails. Add tip-to-tail start rule (rest car moves only when net force beats resistance). Keep `CouplerSlackM` per pair; update after speeds. Include `.eng` / `.wag` coupler tokens. Library only; wired in Job 7.
- **Follow:** `Train.ComputeCouplerForces`, `SetupCouplerForceEquations`, `SolveCouplerForceEquations`, `FixCouplerForceEquations`; `TrainCar` simple getters (stiffness 2e7 N/m, max slack 0.03 m and 0.035 m, slack A = 0, B = 0.1 m); `MSTSWagon` coupler overrides (`R0`, `Stiffness`, `Slack`, rigid); `Train.UpdateCouplerSlack`, `UpdateCarSpeeds`; `TrainCar.GetCouplerZeroLengthM`.
- **Files:** new `src/physics/couplers.rs`, `physics/mod.rs`, `openrails_trains.rs` / `trains.rs` (coupler tokens), tests in `couplers.rs`. No live-driving or save change.
- **Test:** Two 100 t cars, stiffness 2e7 N/m, slack 0.03 m: 0.02 m stretch force 0; 0.04 m stretch 200 kN (tolerance 0.1 kN); 0.01 m stretch from rest length 200 kN; compression same magnitude with OpenRails sign. Three-car train, forces (100 kN, 0, 0): coupler forces match hand solution of tridiagonal equations (tolerance 0.1 kN); total force = total mass*acceleration. 30 t car at rest with 5 kN force and 20 kN resistance stays still; 25 kN accelerates. Default getters match OpenRails; synthetic `.wag` tokens override.
- **Pennine Moors:** no visible change; existing driving unchanged. **BNSF Scenic Sub:** no visible change; tokens parse in tests; real behaviour checked in Job 7.
- **Depends on:** Job 5, Job 1. **Licence:** translate tridiagonal coupler method and defaults; do not copy OpenRails code.

### Job 7 - Per-car running gear wired into the game

- **Branch:** `physics-07-per-car-sim`, from `main` after Job 6. **Build:** Replace one-speed `step_physics` with a per-car loop in OpenRails order. Each car keeps own track position, speed, orientation, net force, coupler state. Each step: place cars from rear with slack; fit each to rails; per-car gravity/resistance; add current drive/brake force per car (simple inputs from existing throttle/brake fractions until Jobs 8-9); solve couplers; update each car speed (tip-to-tail near zero); update slack. Lay out in `CalculatePositionOfCars` order. Keep `TrainState.s_front`, `speed_mps`, `consist_length`, `loco_center_offset` as derived values for HUD, cab, camera, drive assist, audio. `main.rs::drive_train` passes control commands only; `drive.rs` speed assist changes brake command only. Bump `save.rs` `SAVE_VERSION` to 2, store per-car state and slack; load v1 saves as old train at `s_front` with shared speed. Update `KeepState` / `ReloadKeep`.
- **Follow:** `Train.physicsUpdate` order (clear motive force; car updates; total = motive + gravity; resistance/brake/curve subtracted by direction of `SpeedMpS`; coupler solve; `UpdateCarSpeeds`; `UpdateCouplerSlack`; `CalculatePositionOfCars`); `TrainCar.UpdateGravity`; `MSTSWagon` resistance; `TrainCar.UpdateCurveForce`; `Train.UpdateCarSpeeds`; `Train.CalculatePositionOfCars` (rear to front, `CouplerSlackM + GetCouplerZeroLengthM()` between cars, `CarLengthM`).
- **Files:** `src/train.rs`, new `physics/` wiring, `main.rs`, `drive.rs`, `save.rs`, `hud.rs`, `cab.rs` (derived values only), tests in `train_tests.rs`, `save.rs`, `physics/`. Remove old one-grade / rigid-block physics and old tests; do not keep both.
- **Test:** Class 66 + 8 hoppers (729.6 t), level, full throttle from rest: after 60 s every car moved; first car moved more than last by no more than total slack; every car speed positive and within 1 m/s of mean. +1.8%, zero throttle, brakes off: rolls back at about `g*sin(atan(0.018)) = 0.176 m/s^2` minus resistance (within 5% of hand calculation). With current brake force at standstill train stays at 0 (no creep). Coasting from 60 km/h level to rest matches hand integration within 5%; speed never negative. Brake from 60 km/h: rear cars bunch (compression), stop without oscillation, final speeds 0. Save v1 loads; v2 round-trip keeps speeds within 0.001 m/s, positions within 1 mm.
- **Pennine Moors:** Class 66 + 8 hoppers over +1.8% climb and -1.5% descent: slows on climb, speeds up or holds on descent by throttle/brake; starts smoothly with slack; HUD/cab speed right. Show proof screenshots, delete them. **BNSF Scenic Sub:** real consist from temp content on a grade: per-car behaviour; no car stays at speed 0 while loco moves except during slack take-up; no explosion/NaN in speed or position on long train. Delete temp content.
- **Depends on:** Jobs 6, 5, 4, 3, 2, 1. **Licence:** translate physics loop, speed rule and layout; do not copy OpenRails code.

### Job 8 - Tractive effort and adhesion per powered car

- **Branch:** `physics-08-traction`, from `main` after Job 7. **Build:** Give every powered vehicle its own drive force. Read `ORTSMaxTractiveForceCurves` (or exact OpenRails token) if present; evaluate like OpenRails. Otherwise use OpenRails rule: diesel `MaxPowerW * throttle`, electric `MaxPowerW * throttle^2` (check both in `MSTSLocomotive.GetAvailableTractionForceN`), capped by `MaxForceN * throttle`, then power-capped so `force * speed <= power`, with unload-speed decay and max-speed cutoff. Limit each powered axle with `UpdateDriveForce`. Apply adhesion from `UpdateFrictionCoefficient`: Curtius-Kniffler `A/(v_kmh+B)+C`, OpenRails constants, weather factor, clamp 0.05..0.8, using mass on powered axles. Multiple powered cars (HST power cars, Pendolino, DMUs) each add force. Map throttle notch 0..8 to fraction (notch/8); no new controls.
- **Follow:** `MSTSLocomotive.GetAvailableTractionForceN`, `UpdateTractiveForce`, `UpdateDriveForce`, `UpdateFrictionCoefficient`, traction curve evaluation; `MSTSWagon` wagon friction default 0.35; `TrainCar.UpdateBrakeSlideCalculation`.
- **Files:** new `src/physics/traction.rs`, `physics/mod.rs`, `openrails_trains.rs` (curves, powered axles), `trains.rs` / `trains.ron` (per-car power, tractive effort, adhesive mass, max speed), `train.rs`, tests in `traction.rs` and loader.
- **Test:** Class 66 (2,460 kW, 409 kN max): 409 kN at 5 m/s; corner speed `P/F = 6.015 m/s`; 123.0 kN at 20 m/s (tolerance 0.2 kN); 0 above max speed. Class 158 (426 kW, 60 kN max): 21.3 kN at 20 m/s; corner 7.1 m/s. HST two power cars (2 x 2,250 kW, 2 x 179 kN) give 225 kN at 20 m/s. Adhesion: Class 66 with 129.9 t on drivers, dry 0.35 gives 446 kN grip, so 409 kN max applies; wet 0.20 gives 255 kN grip (tolerance 1 kN) and is the limit. +1.8% with 729.6 t: grade force 128.8 kN; hand calculation with Davis gives balance speed, sim settles within 1 km/h (grade-only upper bound 68.8 km/h). Synthetic `ORTSMaxTractiveForceCurves` matches OpenRails interpolation.
- **Pennine Moors:** Class 66 + 8 hoppers cannot hold high speed on "High Moor Straight" (+1.8%) and slows when power-limited, but climbs from rest at full throttle if load allows. Class 158/08 feel weaker with speed. HST uses both power cars. Screenshot speed settling, delete after. **BNSF Scenic Sub:** real freight slows on grade when power- or grip-limited; heavy train stalls or creeps where OpenRails would. Delete temp content.
- **Depends on:** Job 7, Job 1. **Licence:** translate traction and adhesion formulas; do not copy OpenRails code or curve tables.

### Job 9 - Per-car air brakes, shoe friction and skid limit

- **Branch:** `physics-09-brakes`, from `main` after Job 8. **Build:** Replace one constant brake force with OpenRails air brakes per car. Cab brake notch 0..5 drives a controller reducing brake pipe pressure; 0 release, 5 full service (no new keys unless Struan asks). Each car has brake pipe, auxiliary reservoir, brake cylinder, so pressure travels with delay and rear brakes apply after front. Compute cylinder pressure and `BrakeShoeForceN` per car with OpenRails defaults when no brake block exists. Speed-dependent shoe friction (`GetBrakeShoeFrictionFactor`, legacy default; OpenRails shoe types if named). Cap brake force by skid limit (`Mass*g*SkidFriction`). Hold at standstill when net force is below brake force; release with same pressure model. Update HUD/cab pressure if shown; keep `state.brake` as command label.
- **Follow:** `AirSinglePipe` (`BrakeShoeForceN = MaxBrakeForceN * max((CylPressure - SpringPressure)/(ReferencePressure - SpringPressure), 0)`, `BrakeRetardForceN = BrakeShoeForceN * friction`), `MSTSBrakeSystem`, `TrainCar.GetBrakeShoeFrictionFactor` (legacy `(7.6/(kmh+17.5)+0.07)/0.2`, clamp 0.01..1.0), `TrainCar.UpdateBrakeSlideCalculation`, brake tokens in `MSTSWagon` (`MaxBrakeForce`, `MaxBrakingForce`, `ORTSMaxBrakeShoeForce`).
- **Files:** new `src/physics/brakes.rs`, `physics/mod.rs`, `train.rs` (brake state, pipe controller), `openrails_trains.rs` / `trains.rs` / `trains.ron` (per-car brake force, defaults), `hud.rs` / `cab.rs` if pressure shown, tests in `brakes.rs`, `train_tests.rs`, loader.
- **Test:** 30 t car, 80 kN max brake force: at 80 km/h full cylinder pressure, shoe factor `(7.6/97.5+0.07)/0.2 = 0.7397` (tolerance 0.001), retard force 59.2 kN (tolerance 0.2 kN), deceleration 1.97 m/s^2 before resistance/grade; at 0 km/h factor clamps 1.0, force 80 kN. 10-car train full service: rear brake force 0 at t = 0, starts later than front, all reach same steady cylinder pressure within 0.1 psi after propagation; release starts at front. 50-car train rear lag > 1 s. Skid: light empty car on low-adhesion rail capped at `Mass*g*SkidFriction`; loaded car on dry rail not capped at normal braking. Full-service stop from 80 km/h for Class 66 + 8 hoppers matches hand integration within 5%; stop longer with air delay than without.
- **Pennine Moors:** Class 66 + 8 hoppers on "Grainby Descent" (-1.5%): full brake slows train without wheel lock; application travels down train (watch rear cars side-on); stops and holds on grade. Class 158 stops smoothly. Screenshot, delete after. **BNSF Scenic Sub:** real freight: brake from line speed slows whole train with visible front-to-rear spread, no skid on dry rail, holds on grade at standstill. Delete temp content.
- **Depends on:** Job 8, Job 7, Job 1. **Licence:** translate air brake rules and friction formula; do not copy OpenRails code.

### Job 10 - Acceptance run on Pennine Moors and BNSF Scenic Sub

- **Branch:** `physics-10-acceptance`, from `main` after Job 9. **Build:** No new physics. Run all tests and full game on both routes. Check section 1 on screen and record results. If something fails, stop and report; do not patch around it. **Follow:** OpenRails HUD/internal values as reference where available; compare behaviour, not pixels. **Files:** none expected; report proof-only bugs for a follow-up branch.
- **Test:** `cargo test` passes Jobs 1-9 tests. Record balance speed on +1.8% for Class 66 + 8 hoppers, 80 km/h stop distance, coupler force at full throttle from rest, Pendolino tilt on 480 m at 100 km/h (8.0 deg); compare with Jobs 4, 7, 8, 9 values. Real content tests run from temp folder, not committed.
- **Pennine Moors:** Class 66 + 8 hoppers over +1.8% climb and -1.5% dip: wheels on rails, body pitches, slows on climb, coasts/brakes on dip, starts with slack, brakes hold on grade. HST, 158, 390, 08 start/run/stop without faults; 390 tilts. Show screenshots, delete them. **BNSF Scenic Sub:** real consist and shapes from temp folder: wheels/bogies on rails through curves, grades, dips, switches; correct start, coasting, braking, stopping; no floating, flat bodies on grades or exploding couplers. Show screenshots, delete them and temp folder.
- **Depends on:** Jobs 1-9. **Licence:** no copying; verifies our own code only.

## 6. Optional jobs (only if Struan asks, open question 2)

**Job 11 - Advanced couplers and coupler breaking** (`physics-11-advanced-couplers`, from `main` after Job 10). Add OpenRails three-zone coupler for stock with `ORTSTensionStiffness`, `ORTSTensionR0`, `ORTSTensionSlack`, `ORTSCompressionStiffness`, `ORTSCompressionR0`, `ORTSCompressionSlack`, `ORTSBreak`, rigid connection; damping and break checks (`Break1N`, `Break2N`) when content asks; simple couplers keep Job 6 model. Follow `TrainCar` advanced getters/setup, `MSTSWagon.GetAdvancedCouplerFlag` / `MSTSCoupling`, `Train.ComputeCouplerForces` advanced branch, `MSTSWagon` break checks. Files: `src/physics/couplers.rs`, `openrails_trains.rs`, `train.rs`. Test: Miner M-901E example (50,000/511,000 lbf stiffness, R0 0/1.0 in, slack 2.75/0.4 in) matches OpenRails force-displacement graph within 1%; free zone zero; tension/compression separate; break flag at threshold. Pennine Moors unchanged without tokens. BNSF Scenic Sub: long freight slack run-in/out; excessive force with break option separates train. Show screenshots, delete them. Licence: translate three-zone formulas; do not copy OpenRails code.

**Job 12 - Wheel slip, weather, wind/tunnel resistance, force HUD** (`physics-12-or-extras`, from `main` after Job 10). Add wheel slip when drive force exceeds adhesion (wheel speed, force from wheel speed), weather adhesion factor, wind resistance, tunnel resistance where route data gives flags, remaining shoe types (e.g. Karwatzki), debug HUD (toggle key) showing per-car speed, gradient, gravity, Davis, curve, coupler force, brake cylinder. Only add pieces matching an OpenRails method; skip missing route data and say so. Follow `MSTSLocomotive.UpdateTractiveForce` / `UpdateFrictionCoefficient`, `MSTSWagon` wind/tunnel resistance, `TrainCar.GetBrakeShoeFrictionFactor`, `Train.Update` bookkeeping. Files: `src/physics/traction.rs`, `forces.rs`, `brakes.rs`, `mod.rs`, `route.rs` / `openrails.rs` (tunnel/wind data if available), `hud.rs`. Test: wet drive force above adhesion slips (wheel speed > car speed) and drops to adhesion limit; dry full throttle stays below slip; named shoe type friction matches OpenRails at 20 and 80 km/h within 1%; tunnel resistance 0 outside, OpenRails value inside; HUD shows solver coupler forces for a 3-car train. Pennine Moors: wet full throttle from rest on heavy freight shows slip/grip limit; HUD sensible on +1.8% climb. BNSF Scenic Sub: tunnel/wind sections change resistance where data exists; HUD proves forces. Delete temp content and screenshots. Licence: translate formulas; do not copy OpenRails code.

## 7. Open questions for Struan

1. **Licence: translate or copy.** OpenRails is free software under the GNU GPL. If we copy its C# code into linux-trainsim, distributing the game may force us to give everyone the source under the GPL. If we only read OpenRails to learn the formulas and write our own Rust code, that risk is much lower. Every job card says "translate, do not copy", so jobs can start now. Do you want that for all jobs, or do you allow direct copying of OpenRails code and accept GPL obligations for linux-trainsim? This is your decision; the plan does not make it for you.
2. **How far to go.** Jobs 1-10 give the full visible behaviour and core physics. Jobs 11-12 add advanced couplers, wheel slip, weather and extra resistance. Core only tonight, or optional jobs too?
3. **Cant on built-in Pennine Moors.** Built-in RON routes have no cant data. OpenRails only leans normal cars on curves when the route gives cant, or when the train tilts (Class 390). Should Pennine Moors stay at zero cant (only Class 390 tilts), or should we give the built-in route real-style cant values? Real BNSF/OpenRails routes use their own cant either way.
4. **Where is the real test content?** Agents need the BNSF Scenic Sub and Pennine Moors OpenRails/MSTS folders in a temp location outside the repo. Where should they copy from, or will you place it in a temp folder for them? It is deleted after each test and never committed.

## 8. Job queue

One agent job per row, new branch from `main`, cut after dependencies are merged. Optional jobs only if Struan asks.

| # | Job | Branch | Depends on | Proof |
| --- | --- | --- | --- | --- |
| 1 | Per-vehicle data and loader | `physics-01-car-data` | none | Totals match; per-car fields present |
| 2 | Wheels on rails, body on bogies | `physics-02-wheels-on-rails` | 1; section 4 gate | Pitch 1.031 deg on +1.8%; wheels within 1 mm |
| 3 | Real shape parts on bogies | `physics-03-shape-bogies` | 2 | Synthetic shape parts within 1 mm; BNSF wheels on rails |
| 4 | Cant, roll and tilting | `physics-04-cant-tilt` | 2, cant data | Roll 1.997 deg for 0.05 m cant; tilt 8 deg clamp |
| 5 | Per-car force model | `physics-05-car-forces` | 1, 4 | Gravity 17.65 kN per 100 t on +1.8%; curve 3.750 kN at 100 km/h, R 480 m |
| 6 | Coupler solver library | `physics-06-couplers` | 5 | 0.04 m stretch gives 200 kN with 0.03 m slack; 3-car hand match |
| 7 | Per-car running gear live | `physics-07-per-car-sim` | 1-6 | Slack start; 0.176 m/s^2 roll-back on +1.8%; stop/save tests |
| 8 | Tractive effort and adhesion | `physics-08-traction` | 7 | 409 kN below 6.015 m/s; 123 kN at 20 m/s; wet grip 255 kN |
| 9 | Air brakes per car | `physics-09-brakes` | 8 | Shoe factor 0.7397 at 80 km/h; 59.2 kN on 30 t; lag > 1 s on 50 cars |
| 10 | Acceptance both routes | `physics-10-acceptance` | 1-9 | Section 1 checklist passes on screen; recorded numbers match |
| 11 (opt) | Advanced couplers | `physics-11-advanced-couplers` | 10 | Three-zone Miner example within 1% |
| 12 (opt) | Wheel slip, weather, HUD | `physics-12-or-extras` | 10 | Wet slip at adhesion limit; shoe curve within 1% |

**First job to pick up:** `physics-01-car-data` from fresh `main`. Read sections 3-5 first. Do not start Job 2 until the three branches in section 4 are in `main`.
