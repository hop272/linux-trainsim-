# Rules for this project

## Language and tokens

- Write user-facing reports in simple English (ASD-STE100 style).
- Use short sentences. Use active voice. Do not use unexplained jargon.
- Unlimited tokens and languages are allowed if the work is correct.
- Use an existing library when the project already uses it.

## Goal and dream

Make `linux-trainsim` the best free train simulator for Linux. Play real
OpenRails and MSTS routes and trains. The dream is that a route from
OpenRails looks and feels as it does in OpenRails: true track, true ground,
true scenery, true consists, true sound and a clear menu.

## Hard rules

- Do not add new trains or routes in this stage.
- Never commit copyrighted MSTS or OpenRails content to this repository.
  Unpack test content in a temporary folder outside the repository. Delete
  it after testing.
- Make a new branch for each stage. Leave `main` and old branches alone.
- Keep every test passing. Run the check that covers each change.
- Take screenshots as proof of visual work. Do not commit screenshots.
- Delete proof screenshots and temporary route content after use. Keep them out of the repository.
- Stop and report at the end of the stage.

## Track and signal drawing rules

- Every rail pair has one owner. Draw one pair of rails per track at 1435 mm gauge. Never draw a ghost copy or a strip beside a rail.
- Keep real branches, parallel tracks, sidings and crossings. Never invent rails, companion tracks or junction curves where the data has no mapped switch.
- A switch keeps its real turnout assembly and is drawn once.
- Signals stand beside the line they control, outside the loading gauge of every running line.

## OpenRails source

Read the real OpenRails source at `github.com/openrails/openrails` for each
area. Follow its approach: `.tdb` pins and directions, `tsection.dat`,
terrain `.t` shaders and heights, world files, shapes, textures, signals,
roads, consists, sound and loading.
