# Credits and licences

linux-trainsim is released under the Anti-Capitalist Software License
v1.4. See [LICENSE](LICENSE) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
Copyright © 2026 Struan (hop272).

Some third-party parts keep their own licences. They are listed below.

## Code and libraries

| Project | Licence | Use |
| --- | --- | --- |
| [Bevy](https://bevyengine.org) 0.20.1 (`bevy`, `bevy_ui`) | MIT OR Apache-2.0 | Engine: rendering, UI, audio, input, windowing |
| [ron](https://github.com/ron-rs/ron) 0.12.3 | MIT OR Apache-2.0 | Route and train data files |
| [serde](https://serde.rs) 1.0.230 | MIT OR Apache-2.0 | Data file decoding |
| [serde_json](https://github.com/serde-rs/json) 1.0.157 | MIT OR Apache-2.0 | OpenStreetMap and Open-Meteo JSON |
| [ureq](https://github.com/algesten/ureq) 2.12.1 | MIT OR Apache-2.0 | Open World HTTPS fetch |
| [flate2](https://github.com/rust-lang/flate2-rs) 1.1.11 | MIT OR Apache-2.0 | Copernicus DEM GeoTIFF sub-tile decompression |
| [image](https://github.com/image-rs/image) 0.25.10 | MIT OR Apache-2.0 | Open World JPEG texture decode |
| [rusqlite](https://github.com/rusqlite/rusqlite) 0.44.0 (bundled SQLite) | MIT, SQLite public domain | OS Open Zoomstack GeoPackage read |
| [zip](https://github.com/zip-rs/zip2) 9.10.1 | MIT | Network Rail Track Model and OS zip read |
| Rust standard library and the crates Bevy pulls in | MIT OR Apache-2.0 (see each crate) | Build and run time |

The repository does not include `Cargo.lock`. The versions above come from
`Cargo.toml`. Each crate that Bevy pulls in has its own licence file. Most use
MIT OR Apache-2.0; some use other licences such as BSD or Zlib. Check each
crate before a release.

The game links against system libraries (Vulkan loader, X11, Wayland, ALSA,
libxkbcommon). These are not bundled with this repository.

## Development tools

`assets/sounds/generate.py`, `tools/openworld_proof.py`,
`tools/test_openworld_proof.py`, `tools/proof_display.sh` and
`tools/openworld/build_basemap.py` are our own code. `tools/proof_display.sh`
downloads Ubuntu packages into a private temp folder to provide a headless
display and software Vulkan for proof runs; those packages keep their own
licences and are not redistributed with this repository.

## Shaders

- `src/shaders/fsr.wesl`: FidelityFX Super Resolution 1 (EASU and RCAS), ported
to WGSL for Bevy. Derived from AMD FidelityFX FSR1 `ffx_fsr1.h`.
Licence: MIT. Copyright (C) 2021 Advanced Micro Devices, Inc.
- `assets/shaders/terrain_overlay.wesl`: written for this project. It follows
the OpenRails terrain shader approach. No OpenRails code is copied.

## Fonts

- `assets/fonts/LiberationSans-Regular.ttf`
- `assets/fonts/LiberationSans-Bold.ttf`

Liberation Sans, version 2.1.5. Licence: SIL Open Font License 1.1.
Copyright (c) 2010 Google Corporation. Copyright (c) 2012 Red Hat, Inc.
Liberation is a trademark of Red Hat, Inc. The font files stay under the SIL
Open Font License. The full licence text is in `assets/fonts/OFL.txt`.

## Map and track data

The credit lines below are the exact text shown by the game where the data
is used.

- **Network Rail Track Model**: Contains Network Rail Track Model data © Network Rail (Open Government Licence v3.0), https://www.nationalarchives.gov.uk/doc/open-government-licence/version/3/. The player downloads the Shapefile zip from raildata.org.uk and picks it in Options, or puts it in `localdata/nwr/`. The game reads the zip read-only, never unpacks it, and does not ship it.
- **OS Open Zoomstack**: Contains OS data © Crown copyright and database right. Licensed under the Open Government Licence v3.0, https://www.nationalarchives.gov.uk/doc/open-government-licence/version/3/. The player downloads the GeoPackage through Options, or puts it in `localdata/os/`. The game reads it read-only and does not ship it.
- **OpenStreetMap**: Map data © OpenStreetMap contributors, ODbL 1.0, https://opendatacommons.org/licenses/odbl/.
- **Copernicus DEM GLO-30**: Elevation: Copernicus DEM GLO-30 © DLR e.V. 2010-2014, Airbus DS GmbH, ESA, https://doi.org/10.5270/ESA-c5d3d65.
- **Natural Earth**: map background, public domain, https://www.naturalearthdata.com.
- **Open-Meteo**: Weather data by Open-Meteo.com (CC BY 4.0), https://creativecommons.org/licenses/by/4.0/. Free access is for non-commercial use.

## Game content

Routes, trains, sounds, textures, shapes and scenery in `assets/` and `src/`
were made for this project, by hand or by generated code. They are part of
linux-trainsim, copyright © 2026 Struan (hop272), under the Anti-Capitalist
Software License v1.4, except where a different licence is stated above.

- **Train models, routes, shapes and scenery**: built in code or written as
  data for this project. Class figures come from public references such as
  Wikipedia class pages and Railway Performance Society data. Facts are not
  copyrightable and no text was copied from those sources. Liveries are
  approximate; no trade marks or logos are included.
- **Sample OpenRails route and train** (`assets/openrails/`): the `SampleLine`
  route and the `Sample` train were written for this project. They follow the
  *format* of MSTS/OpenRails text files. No MSTS or OpenRails files, shapes,
  routes or trains are redistributed. The file
  `assets/openrails/SampleLine/textures/CC0.txt` is a marker that the loader
  checks; its text says CC0 1.0. The textures are our own work.
- **Sounds** (`assets/sounds/*.wav`): eight 16-bit WAV files generated by
  `assets/sounds/generate.py`, which is our own code. No recorded or
  third-party samples.

## OpenRails and MSTS

OpenRails and MSTS content is not shipped with the game. No MSTS or OpenRails
routes, trains, sounds, shapes, textures or other assets are included or
downloaded. The loader only reads files the user already has on their own
computer.

Our code follows OpenRails behaviour and formulas. No OpenRails GPL code is
copied or linked into this game, and the game is not derived from OpenRails
source. The OpenRails source (`github.com/openrails/openrails`, GPL-3.0) was
read as a format and behaviour reference, for example `SBR.cs`, `TokenID.cs`,
`STFReader.cs`, `ShapeFile.cs`, `AceFile.cs`, `WorldFile.cs`, `EngineFile.cs`,
`WagonFile.cs`, `MSTSWagon.cs`, `MSTSLocomotive.cs`, `Simulator.cs`,
`CabViewFile.cs`, `CabViewDigitalRenderer.cs` and the sound and terrain
file readers.

Microsoft Train Simulator, OpenRails and railway company names and logos are
the property of their owners. They are used here only as factual references
(class names, numbers and specifications).

## Open World Mode data and sources

Open World Mode fetches its world data live on the player's machine. No
OpenStreetMap, elevation, model or texture data is stored in this repository.

- **OpenStreetMap** (https://www.openstreetmap.org): railway lines, stations,
  platforms, buildings, roads, paths, water, land use, woodland and trees,
  fetched on demand from the Overpass API and cached under the user's data
  folder. Data © OpenStreetMap contributors, available under the Open
  Database License (ODbL) 1.0, https://opendatacommons.org/licenses/odbl/.
  Derived caches keep the ODbL notice and the OSM data date.
- **Nominatim** (https://nominatim.openstreetmap.org): place and station
  search, on explicit search only. Search by OpenStreetMap Nominatim. Data ©
  OpenStreetMap contributors, ODbL 1.0.
- **Natural Earth** (https://www.naturalearthdata.com): the map background
  (land, lakes, country borders). Public domain.
  `assets/openworld/basemap.bin` is built from the Natural Earth 1:50m
  Cultural and Physical vectors by `tools/openworld/build_basemap.py`.
- **Copernicus DEM GLO-30** (https://doi.org/10.5270/ESA-c5d3d65): ground
  height for the terrain and the rail profile. © DLR e.V. 2010-2014 and ©
  Airbus Defence and Space GmbH 2014-2018, provided under COPERNICUS by the
  European Union and ESA; all rights reserved.
- **Open-Meteo** (https://open-meteo.com/): live Open World weather
  (current conditions and hourly forecast: cloud cover, precipitation, rain,
  showers, snowfall, temperature, visibility, humidity, wind, weather code),
  fetched on demand by latitude and longitude and cached under the user's
  data folder. Weather data by Open-Meteo.com, licence CC BY 4.0
  (https://creativecommons.org/licenses/by/4.0/). Free access is for
  non-commercial use; the credit line is shown on the map screen and in the
  content report.
- **OS Open Zoomstack** (https://osdatahub.os.uk/downloads/open/OpenZoomstack):
  optional Great Britain rail, stations, roads, buildings, woodland, contours
  and surface water. Contains OS data © Crown copyright and database right,
  licensed under the Open Government Licence v3.0. The player downloads the
  GeoPackage through Options or puts it in `localdata/os/`; the game reads it
  read-only and does not ship it. Credit line: `Contains OS data © Crown
  copyright and database right`.
- **Network Rail Track Model** (https://raildata.org.uk): optional Great
  Britain Railway Links and Railway Nodes. Contains Network Rail Track Model
  data © Network Rail (Open Government Licence v3.0). The player downloads
  the Shapefile zip and picks it in Options, or puts it in `localdata/nwr/`;
  the game reads the zip read-only, never unpacks it and does not ship it.
  Credit line: `Contains Network Rail Track Model data © Network Rail (Open
  Government Licence v3.0)`.
- **VasTexture PBR materials** (https://sites.google.com/view/infinitexture/home):
  the Open World photoreal textures in `assets/openworld/textures/` are
  optimised copies of real-world photo-derived PBR materials from the
  VasTexture dataset ("VasTexture: Vast repository of textures and PBR
  Materials extracted from images using unsupervised approach"). Licence:
  CC0 1.0 Universal, https://creativecommons.org/publicdomain/zero/1.0/.
  Copied from the reachable copies: Hugging Face
  `FlyingFrog/VastTextures` (https://huggingface.co/datasets/FlyingFrog/VastTextures)
  and Zenodo record 12629301 (https://zenodo.org/records/12629301).
  Each set is resized to 512 px, sharpened slightly, and stored as an
  albedo, normal and roughness map (`<name>_albedo.jpg`, `<name>_normal.jpg`,
  `<name>_rough.jpg`). The three alpha cards (`foliage_broad.png`,
  `foliage_conifer.png`, `grass_card.png`) are cut from the `foliage_a` and
  `grass` VasTexture photos with our own alpha mask. Raw zips and unpacked
  sets are not kept in this repository.

  | Committed set | Source sample archive (Zenodo 12629301) | Source folder in the archive |
  | --- | --- | --- |
  | `grass` | Sample_Mixed_PBRS.zip | `200` |
  | `meadow` | Sample_PBR_Materials_2.zip | `04a916e5b69aade4_2_Score_6163_TileSize40_Texture` |
  | `forest` | Sample_PBR_Materials_1.zip | `059a1fae4bc784fc_20_Score_5054_TileSize40_Texture` |
  | `soil` | Sample_PBR_Materials_3.zip | `044bd906956bf3d0_18_Score_5121_TileSize40_Texture` |
  | `dirt` | Sample_PBR_Materials_3.zip | `01da9655350ca013_21_Score_5336_TileSize40_Texture` |
  | `ballast` | Sample_PBR_Materials_3.zip | `06d575f9e7f097e4_0_Score_5105_TileSize40_Texture` |
  | `gravel` | Sample_PBR_Materials_1.zip | `05a3d6cf8805b577_0_Score_5036_TileSize40_Texture` |
  | `rock` | Sampled_PBR_LargeSeamless_1.zip | `sa_242009_55_Score_5119_TileSize75_Texture` |
  | `asphalt` | Sample_PBR_Materials_2.zip | `00164b0a643be85b_9_Score_5484_TileSize40_Texture` |
  | `concrete` | Sample_PBR_Materials_2.zip | `010e34068ddd7fba_1_Score_5769_TileSize40_Texture` |
  | `slate` | Sample_Mixed_PBRS.zip | `39` |
  | `rooftile` | Sample_Mixed_PBRS.zip | `15` |
  | `brick` | Sample_Mixed_PBRS.zip | `2` |
  | `stone` | Sample_PBR_Materials_1.zip | `07fd5dfadfd58faa_4_Score_6764_TileSize40_Texture` |
  | `render` | Sampled_PBR_LargeSeamless_1.zip | `sa_320157_4_Score_5121_TileSize39_Texture` |
  | `metal` | Sample_Mixed_PBRS.zip | `133` |
  | `rust` | Sample_Mixed_PBRS.zip | `138` |
  | `wood` | Sample_Mixed_PBRS.zip | `61` |
  | `bark` | Sampled_PBR_LargeSeamless_1.zip | `sa_293679_11_Score_5007_TileSize39_Texture` |
  | cards | Sample_Mixed_PBRS.zip (`foliage_a` = `36`, `grass` = `200`) | cut-out from the same photos |

  textures.com content is not used.
