# Third-party notices

`linux-trainsim` is released under the Anti-Capitalist Software License v1.4.
See [LICENSE](LICENSE) and [CREDITS.md](CREDITS.md).

Some parts come from third parties and keep their own licences. Their
copyright notices are kept below.

## Bevy and the Rust crates

- Bevy 0.20.1 (`bevy`, `bevy_ui`): MIT OR Apache-2.0.
  Copyright (c) Bevy contributors.
- ron 0.12.3 and serde 1.0.230: MIT OR Apache-2.0.
  Copyright (c) Ron contributors and serde contributors.
- serde_json 1.0.157, ureq 2.12.1, flate2 1.1.11, image 0.25.10:
  MIT OR Apache-2.0. Copyright their respective authors.
- rusqlite 0.44.0 (bundled SQLite): MIT, SQLite public domain.
  Copyright (c) rusqlite contributors.
- zip 9.10.1: MIT. Copyright (c) zip contributors.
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

## VasTexture PBR texture sets

`assets/openworld/textures/*.jpg` and `*.png` are optimised copies (512 px,
resized and recompressed) of CC0 PBR materials from the VasTexture dataset
(https://sites.google.com/view/infinitexture/home). Licence: CC0 1.0
Universal, https://creativecommons.org/publicdomain/zero/1.0/. Sources:
Hugging Face `FlyingFrog/VastTextures` and Zenodo record 12629301. The exact
archive and folder for each committed set is listed in `CREDITS.md`. The
alpha cards are cut from the same CC0 photos with our own mask. No zips or
unpacked sets are included.

## Sample route texture marker

`assets/openrails/SampleLine/textures/CC0.txt` is a loader requirement for the
sample route's own textures, which are Struan's own work. The loader checks
for this file before it uses `.ppm` textures.
