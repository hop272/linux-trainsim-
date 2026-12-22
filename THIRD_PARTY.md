# Third-party notices

linux-trainsim is proprietary software. See [LICENSE](LICENSE) and
[CREDITS.md](CREDITS.md).

Some parts come from third parties and keep their own licences.

## Bevy and the Rust crates

- Bevy 0.20.1 (`bevy`, `bevy_ui`): MIT OR Apache-2.0.
- ron 0.12.3 and serde 1.0.230: MIT OR Apache-2.0.
- The Rust standard library and the other crates Bevy pulls in: each crate
  has its own licence. Most use MIT OR Apache-2.0; some use other licences
  such as BSD or Zlib.

`Cargo.lock` is not in this repository, so the versions above come from
`Cargo.toml`. Check each crate's licence file before a release.

## Liberation fonts

- `assets/fonts/LiberationSans-Regular.ttf`
- `assets/fonts/LiberationSans-Bold.ttf`

Liberation Sans, version 2.1.5. Licence: SIL Open Font License 1.1.
Copyright (c) 2010 Google Corporation. Copyright (c) 2012 Red Hat, Inc.
Liberation is a trademark of Red Hat, Inc. The full licence text is in
`assets/fonts/OFL.txt`.

## AMD FidelityFX FSR1 shader

- `src/shaders/fsr.wesl`: derived from AMD FidelityFX FSR1 `ffx_fsr1.h`.
  Licence: MIT. Copyright (C) 2021 Advanced Micro Devices, Inc.

## Sample route texture marker

`assets/openrails/SampleLine/textures/CC0.txt` is a loader requirement for the
sample route's own textures, which are Struan Mountford's own work. The loader
checks for this file before it uses `.ppm` textures.
