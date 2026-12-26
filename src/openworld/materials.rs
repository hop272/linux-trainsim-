//! Open World photoreal materials.
//!
//! - `OwGroundMaterial`: five-layer photo splat terrain (custom fragment).
//! - `OwFoliageMaterial`: alpha-masked leaf and grass cards with a vertex
//!   wind sway (custom vertex, standard PBR fragment).
//! - `Surface`: every solid material of the world (track, ballast, roads,
//!   walls, roofs, frames) built from the curated VasTexture sets.
//! - `OwWaterMaterial`: river, loch and glass surfaces (see `water.rs`).

use bevy::asset::Asset;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::shader::ShaderRef;

use super::textures::{OwTextures, TexSet};

// --- Terrain splat material -------------------------------------------------

pub type OwGroundMaterial = ExtendedMaterial<StandardMaterial, OwGroundExt>;

/// Five blended photo layers: grass, meadow, soil, rock, gravel.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct OwGroundExt {
    /// tile_m, normal_strength, macro, rough_scale
    #[uniform(100)]
    pub params: Vec4,
    #[texture(101)]
    #[sampler(102)]
    pub grass_a: Handle<Image>,
    #[texture(103)]
    #[sampler(104)]
    pub grass_n: Handle<Image>,
    #[texture(105)]
    #[sampler(106)]
    pub meadow_a: Handle<Image>,
    #[texture(107)]
    #[sampler(108)]
    pub meadow_n: Handle<Image>,
    #[texture(109)]
    #[sampler(110)]
    pub soil_a: Handle<Image>,
    #[texture(111)]
    #[sampler(112)]
    pub soil_n: Handle<Image>,
    #[texture(113)]
    #[sampler(114)]
    pub rock_a: Handle<Image>,
    #[texture(115)]
    #[sampler(116)]
    pub rock_n: Handle<Image>,
    #[texture(117)]
    #[sampler(118)]
    pub gravel_a: Handle<Image>,
    #[texture(119)]
    #[sampler(120)]
    pub gravel_n: Handle<Image>,
    /// x = snow cover, y = rain intensity, z = fog, w = falling snow.
    #[uniform(121)]
    pub weather: Vec4,
}

impl MaterialExtension for OwGroundExt {
    fn fragment_shader() -> ShaderRef {
        "shaders/ow_ground.wesl".into()
    }
}

// --- Wind-swayed foliage material -------------------------------------------

pub type OwFoliageMaterial = ExtendedMaterial<StandardMaterial, OwWindExt>;

/// speed, strength (m), flutter (m), wind direction (radians).
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct OwWindExt {
    #[uniform(100)]
    pub wind: Vec4,
    /// x = time in seconds, wrapped to one hour like Bevy's own time
    /// uniform. The shadow map (a prepass stage) cannot read Bevy's time
    /// uniform, so the same clock rides in the material for every stage.
    #[uniform(101)]
    pub clock: Vec4,
    /// x = settled snow cover, y = rain wetness, z = fog, w = falling snow.
    #[uniform(102)]
    pub weather: Vec4,
}

impl MaterialExtension for OwWindExt {
    // Wind sway vertex stage shared by the main pass, the shadow map and
    // any depth prepass; the foliage fragment below keeps the leaf colour.
    fn vertex_shader() -> ShaderRef {
        "shaders/ow_wind.wesl".into()
    }

    // The shadow map and any depth prepass use the same wind offset as the
    // main pass, so a swaying crown also casts its shadow from the swayed
    // position and both stages put every card at the same place.
    fn prepass_vertex_shader() -> ShaderRef {
        "shaders/ow_wind_prepass.wesl".into()
    }

    fn fragment_shader() -> ShaderRef {
        "shaders/ow_foliage.wesl".into()
    }
}

/// Give the foliage materials the current clock. Run every frame so the
/// shadow map and the main pass sway on the same time value.
pub fn wind_clock(
    time: Res<Time>,
    materials: Option<Res<OwMaterials>>,
    mut foliage: ResMut<Assets<OwFoliageMaterial>>,
) {
    let Some(materials) = materials else {
        return;
    };
    let now = time.elapsed_secs() % 3600.0;
    for handle in [
        &materials.foliage_broad,
        &materials.foliage_conifer,
        &materials.bush,
        &materials.grass,
    ] {
        if let Some(mut m) = foliage.get_mut(handle) {
            m.extension.clock.x = now;
        }
    }
}

/// Wind presets for the vegetation kinds.
pub const WIND_BROADLEAF: Vec4 = Vec4::new(0.75, 0.22, 0.035, 0.62);
pub const WIND_CONIFER: Vec4 = Vec4::new(0.60, 0.16, 0.025, 0.62);
pub const WIND_BUSH: Vec4 = Vec4::new(1.25, 0.09, 0.02, 0.62);
pub const WIND_GRASS: Vec4 = Vec4::new(2.30, 0.11, 0.03, 0.62);
/// Muted natural greens for the leaf cards. The old tints plus the doubled
/// leaf term in the shader clipped sunlit grass and conifer tips to white.
pub const FOLIAGE_BROADLEAF_TINT: [f32; 3] = [0.46, 0.62, 0.32];
pub const FOLIAGE_CONIFER_TINT: [f32; 3] = [0.34, 0.50, 0.32];
pub const FOLIAGE_BUSH_TINT: [f32; 3] = [0.38, 0.53, 0.27];
pub const FOLIAGE_GRASS_TINT: [f32; 3] = [0.32, 0.44, 0.22];

fn foliage_material(
    card: Handle<Image>,
    wind: Vec4,
    tint: [f32; 3],
    roughness: f32,
) -> OwFoliageMaterial {
    ExtendedMaterial {
        base: StandardMaterial {
            base_color: Color::srgb(tint[0], tint[1], tint[2]),
            base_color_texture: Some(card),
            perceptual_roughness: roughness,
            metallic: 0.0,
            reflectance: 0.12,
            // A touch of self-light keeps shaded leaf cards from reading as
            // black, especially when seen from above against the sky.
            emissive: LinearRgba::rgb(tint[0] * 0.020, tint[1] * 0.032, tint[2] * 0.014),
            alpha_mode: AlphaMode::Mask(0.40),
            double_sided: true,
            cull_mode: None,
            ..default()
        },
        extension: OwWindExt {
            wind,
            clock: Vec4::ZERO,
            weather: Vec4::ZERO,
        },
    }
}

// --- Solid surfaces ---------------------------------------------------------

/// Every solid textured material of the Open World scene.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Surface {
    Ballast,
    Sleeper,
    RailSteel,
    MastSteel,
    Wire,
    Concrete,
    PlatformTop,
    PlatformEdge,
    PlatformLine,
    Asphalt,
    Gravel,
    Dirt,
    StoneWarm,
    StoneGrey,
    BrickRed,
    BrickDark,
    RenderWhite,
    RenderCream,
    RenderGrey,
    MetalClad,
    RustClad,
    SlateRoof,
    TileRoof,
    FlatRoof,
    FrameWhite,
    Door,
    DoorGreen,
    ChimneyPot,
    Bark,
    Glass,
    HillWater,
    TunnelSooth,
}

pub const SURFACE_COUNT: usize = 32;

impl Surface {
    pub fn index(self) -> usize {
        self as usize
    }

    /// All surfaces in index order.
    pub fn all() -> [Surface; SURFACE_COUNT] {
        [
            Surface::Ballast,
            Surface::Sleeper,
            Surface::RailSteel,
            Surface::MastSteel,
            Surface::Wire,
            Surface::Concrete,
            Surface::PlatformTop,
            Surface::PlatformEdge,
            Surface::PlatformLine,
            Surface::Asphalt,
            Surface::Gravel,
            Surface::Dirt,
            Surface::StoneWarm,
            Surface::StoneGrey,
            Surface::BrickRed,
            Surface::BrickDark,
            Surface::RenderWhite,
            Surface::RenderCream,
            Surface::RenderGrey,
            Surface::MetalClad,
            Surface::RustClad,
            Surface::SlateRoof,
            Surface::TileRoof,
            Surface::FlatRoof,
            Surface::FrameWhite,
            Surface::Door,
            Surface::DoorGreen,
            Surface::ChimneyPot,
            Surface::Bark,
            Surface::Glass,
            Surface::HillWater,
            Surface::TunnelSooth,
        ]
    }

    /// Texture set name, sRGB tint, roughness, metallic, reflectance.
    pub fn spec(self) -> (Option<&'static str>, [f32; 3], f32, f32, f32) {
        match self {
            Surface::Ballast => (Some("ballast"), [0.82, 0.80, 0.76], 0.95, 0.0, 0.35),
            Surface::Sleeper => (Some("concrete"), [0.58, 0.55, 0.50], 0.88, 0.0, 0.35),
            // Polished running surface: a real metal response (sky reflection
            // from the environment map) rather than grey plastic.
            Surface::RailSteel => (None, [0.58, 0.57, 0.55], 0.30, 0.82, 0.62),
            Surface::MastSteel => (Some("metal"), [0.52, 0.54, 0.56], 0.55, 0.55, 0.5),
            Surface::Wire => (None, [0.52, 0.53, 0.56], 0.50, 0.15, 0.5),
            Surface::Concrete => (Some("concrete"), [0.86, 0.85, 0.82], 0.90, 0.0, 0.4),
            Surface::PlatformTop => (Some("concrete"), [0.76, 0.74, 0.70], 0.88, 0.0, 0.4),
            Surface::PlatformEdge => (Some("concrete"), [0.95, 0.93, 0.88], 0.85, 0.0, 0.4),
            Surface::PlatformLine => (None, [0.93, 0.88, 0.62], 0.75, 0.0, 0.4),
            Surface::Asphalt => (Some("asphalt"), [0.86, 0.86, 0.88], 0.80, 0.0, 0.45),
            Surface::Gravel => (Some("gravel"), [0.78, 0.74, 0.68], 0.92, 0.0, 0.35),
            Surface::Dirt => (Some("dirt"), [0.80, 0.74, 0.68], 0.94, 0.0, 0.35),
            Surface::StoneWarm => (Some("stone"), [1.0, 0.86, 0.68], 0.88, 0.0, 0.4),
            Surface::StoneGrey => (Some("stone"), [0.78, 0.78, 0.80], 0.88, 0.0, 0.4),
            Surface::BrickRed => (Some("brick"), [0.80, 0.64, 0.54], 0.84, 0.0, 0.4),
            Surface::BrickDark => (Some("brick"), [0.48, 0.38, 0.34], 0.84, 0.0, 0.4),
            Surface::RenderWhite => (Some("render"), [0.90, 0.89, 0.86], 0.88, 0.0, 0.35),
            Surface::RenderCream => (Some("render"), [0.90, 0.82, 0.66], 0.88, 0.0, 0.35),
            Surface::RenderGrey => (Some("render"), [0.70, 0.73, 0.76], 0.90, 0.0, 0.35),
            Surface::MetalClad => (Some("metal"), [0.72, 0.76, 0.80], 0.52, 0.25, 0.5),
            Surface::RustClad => (Some("rust"), [0.82, 0.72, 0.66], 0.72, 0.1, 0.4),
            Surface::SlateRoof => (Some("slate"), [0.72, 0.76, 0.82], 0.62, 0.0, 0.45),
            Surface::TileRoof => (Some("rooftile"), [0.88, 0.64, 0.48], 0.72, 0.0, 0.42),
            Surface::FlatRoof => (Some("concrete"), [0.80, 0.79, 0.75], 0.88, 0.0, 0.35),
            Surface::FrameWhite => (Some("render"), [0.98, 0.98, 0.96], 0.62, 0.0, 0.45),
            Surface::Door => (Some("wood"), [0.42, 0.30, 0.24], 0.70, 0.0, 0.4),
            Surface::DoorGreen => (Some("wood"), [0.26, 0.40, 0.32], 0.70, 0.0, 0.4),
            Surface::ChimneyPot => (Some("rooftile"), [0.72, 0.46, 0.34], 0.82, 0.0, 0.4),
            Surface::Bark => (Some("bark"), [0.52, 0.45, 0.38], 0.94, 0.0, 0.3),
            Surface::Glass => (None, [0.035, 0.05, 0.06], 0.07, 0.55, 0.75),
            Surface::HillWater => (None, [0.05, 0.12, 0.16], 0.06, 0.15, 0.6),
            // Tunnel lining: very dark, fully rough and no specular, so strong
            // direct sun never lights bright facets inside the bore.
            Surface::TunnelSooth => (None, [0.06, 0.058, 0.055], 1.0, 0.0, 0.0),
        }
    }
}

/// Wet and snow look for one solid surface: `(roughness, sRGB tint)`.
/// Wet surfaces darken and get smoother; rail heads get a mirror shine.
/// Snow settles on up-facing surfaces (ballast, platforms, roads, roofs).
pub fn surface_weather_look(surface: Surface, wet: f32, snow: f32) -> (f32, [f32; 3]) {
    let (_, tint, rough, _, _) = surface.spec();
    let wet = wet.clamp(0.0, 1.0);
    let snow = snow.clamp(0.0, 1.0);
    // How much each surface soaks and shines in rain.
    let soak = match surface {
        Surface::Ballast | Surface::Gravel | Surface::Dirt | Surface::Asphalt => 0.95,
        Surface::Sleeper => 0.90,
        Surface::RailSteel => 1.0,
        Surface::MastSteel | Surface::MetalClad | Surface::RustClad => 0.85,
        Surface::Wire => 0.70,
        Surface::Concrete
        | Surface::PlatformTop
        | Surface::PlatformEdge
        | Surface::PlatformLine
        | Surface::StoneWarm
        | Surface::StoneGrey
        | Surface::BrickRed
        | Surface::BrickDark
        | Surface::RenderWhite
        | Surface::RenderCream
        | Surface::RenderGrey
        | Surface::ChimneyPot => 0.80,
        Surface::SlateRoof | Surface::TileRoof | Surface::FlatRoof => 0.90,
        Surface::FrameWhite | Surface::Door | Surface::DoorGreen | Surface::Bark => 0.60,
        Surface::Glass | Surface::HillWater => 0.30,
        Surface::TunnelSooth => 0.0,
    };
    let w = wet * soak;
    let darken = match surface {
        Surface::RailSteel => 1.0 + 0.12 * w,
        Surface::TunnelSooth => 1.0,
        Surface::SlateRoof | Surface::TileRoof => 1.0 - 0.46 * w,
        Surface::Ballast | Surface::Gravel | Surface::Dirt | Surface::Asphalt => 1.0 - 0.44 * w,
        Surface::Glass | Surface::HillWater => 1.0,
        _ => 1.0 - 0.36 * w,
    };
    let rough_scale = match surface {
        Surface::RailSteel => 1.0 - 0.82 * w,
        Surface::SlateRoof | Surface::TileRoof | Surface::FlatRoof => 1.0 - 0.24 * w,
        Surface::Glass | Surface::HillWater => 1.0 - 0.20 * w,
        Surface::Asphalt
        | Surface::Concrete
        | Surface::PlatformTop
        | Surface::PlatformEdge
        | Surface::PlatformLine => 1.0 - 0.28 * w,
        _ => 1.0 - 0.18 * w,
    };
    let mut out_tint = [tint[0] * darken, tint[1] * darken, tint[2] * darken];
    let mut out_rough = rough * rough_scale;
    let catches_snow = matches!(
        surface,
        Surface::Ballast
            | Surface::Sleeper
            | Surface::PlatformTop
            | Surface::PlatformEdge
            | Surface::PlatformLine
            | Surface::Asphalt
            | Surface::Gravel
            | Surface::Dirt
            | Surface::SlateRoof
            | Surface::TileRoof
            | Surface::FlatRoof
            | Surface::Concrete
            | Surface::Glass
            | Surface::HillWater
    );
    if catches_snow && snow > 0.002 {
        let sn = (snow * 0.96).clamp(0.0, 1.0);
        out_tint = [
            out_tint[0] * (1.0 - sn) + 0.90 * sn,
            out_tint[1] * (1.0 - sn) + 0.93 * sn,
            out_tint[2] * (1.0 - sn) + 0.97 * sn,
        ];
        out_rough = out_rough * (1.0 - sn) + 0.92 * sn;
    }
    (out_rough.clamp(0.04, 1.0), out_tint)
}

/// Push wetness and snow into every solid surface material. The handles are
/// shared by every chunk of the world, so all chunks change together.
pub fn apply_surface_weather(
    standard: &mut Assets<StandardMaterial>,
    mats: &OwMaterials,
    wet: f32,
    snow: f32,
) {
    for surface in Surface::all() {
        let Some(handle) = mats.surfaces.get(surface.index()) else {
            continue;
        };
        let (new_rough, new_tint) = surface_weather_look(surface, wet, snow);
        if let Some(mut m) = standard.get_mut(handle) {
            m.perceptual_roughness = new_rough;
            m.base_color = Color::srgb(new_tint[0], new_tint[1], new_tint[2]);
        }
    }
}

// --- Material registry ------------------------------------------------------

#[derive(Resource, Default)]
pub struct OwMaterials {
    pub ground: Handle<OwGroundMaterial>,
    pub foliage_broad: Handle<OwFoliageMaterial>,
    pub foliage_conifer: Handle<OwFoliageMaterial>,
    pub bush: Handle<OwFoliageMaterial>,
    pub grass: Handle<OwFoliageMaterial>,
    pub surfaces: Vec<Handle<StandardMaterial>>,
    pub water: Handle<super::water::OwWaterMaterial>,
    /// Reflective glass for building windows (ray-traced reflection).
    pub glass: Handle<super::water::OwWaterMaterial>,
}

impl OwMaterials {
    pub fn surface(&self, surface: Surface) -> Handle<StandardMaterial> {
        self.surfaces
            .get(surface.index())
            .cloned()
            .unwrap_or_default()
    }
}

fn set(textures: &OwTextures, name: &str) -> TexSet {
    textures.set(name).cloned().unwrap_or_else(|| TexSet {
        albedo: Handle::default(),
        normal: Handle::default(),
        rough: Handle::default(),
    })
}

/// Build the ground, foliage and surface materials from the loaded textures.
pub fn create_materials(
    textures: &OwTextures,
    ground_mats: &mut Assets<OwGroundMaterial>,
    foliage_mats: &mut Assets<OwFoliageMaterial>,
    water_mats: &mut Assets<super::water::OwWaterMaterial>,
    standard: &mut Assets<StandardMaterial>,
    reflection_map: Handle<Image>,
    refraction_map: Handle<Image>,
    rt_on: bool,
) -> OwMaterials {
    let mut out = OwMaterials::default();

    // Ground: 5 layers of albedo + normal.
    let l = |name: &str| (set(textures, name).albedo, set(textures, name).normal);
    let (grass_a, grass_n) = l("grass");
    let (meadow_a, meadow_n) = l("meadow");
    let (soil_a, soil_n) = l("soil");
    let (rock_a, rock_n) = l("rock");
    let (gravel_a, gravel_n) = l("gravel");
    out.ground = ground_mats.add(ExtendedMaterial {
        base: StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: 1.0,
            metallic: 0.0,
            cull_mode: None,
            double_sided: false,
            ..default()
        },
        extension: OwGroundExt {
            // 5.5 m photo tile, gentle normal strength so grazing slopes do
            // not turn the photo normal map into long lit streaks, macro
            // variation, roughness scale.
            params: Vec4::new(4.0, 0.55, 1.0, 1.0),
            grass_a,
            grass_n,
            meadow_a,
            meadow_n,
            soil_a,
            soil_n,
            rock_a,
            rock_n,
            gravel_a,
            gravel_n,
            weather: Vec4::ZERO,
        },
    });

    // Vegetation cards.
    out.foliage_broad = foliage_mats.add(foliage_material(
        textures.foliage_broad.clone(),
        WIND_BROADLEAF,
        FOLIAGE_BROADLEAF_TINT,
        0.82,
    ));
    // The conifer sprays use the broadleaf leaf card. Under the foliage
    // material the old conifer card rendered pale grey-blue in the field
    // (proof shots), while the same card in true green reads as a conifer.
    out.foliage_conifer = foliage_mats.add(foliage_material(
        textures.foliage_broad.clone(),
        WIND_CONIFER,
        FOLIAGE_CONIFER_TINT,
        0.84,
    ));
    out.bush = foliage_mats.add(foliage_material(
        textures.foliage_broad.clone(),
        WIND_BUSH,
        FOLIAGE_BUSH_TINT,
        0.84,
    ));
    out.grass = foliage_mats.add(foliage_material(
        textures.grass_card.clone(),
        WIND_GRASS,
        // The grass photo is pale and dry: a deeper green tint reads as
        // lineside grass instead of pale specks on the ground.
        FOLIAGE_GRASS_TINT,
        0.86,
    ));

    // Solid surfaces.
    for surface in Surface::all() {
        let (tex, tint, rough, metallic, reflectance) = surface.spec();
        let mut material = StandardMaterial {
            base_color: Color::srgb(tint[0], tint[1], tint[2]),
            perceptual_roughness: rough,
            metallic,
            reflectance,
            ..default()
        };
        if let Some(name) = tex {
            let s = set(textures, name);
            material.base_color_texture = Some(s.albedo);
            material.normal_map_texture = Some(s.normal);
            if metallic > 0.05 {
                // The roughness maps hold roughness in every channel. Binding
                // one to a metal would read its blue channel as a second
                // metallic factor and wash the metal out; keep the scalar
                // metallic and roughness for these true metal surfaces.
                material.metallic = metallic;
            } else {
                // Grayscale roughness map: Bevy reads roughness from green and
                // metallic from blue, so both channels hold the roughness value.
                material.metallic_roughness_texture = Some(s.rough);
                material.metallic = 0.0;
            }
        }
        if surface == Surface::Glass {
            material.cull_mode = None;
        }
        out.surfaces.push(standard.add(material));
    }

    let mut water = super::water::make_water_material(
        textures.water_normal.clone(),
        reflection_map.clone(),
        refraction_map.clone(),
    );
    let mut glass = super::water::make_glass_material(
        textures.water_normal.clone(),
        reflection_map.clone(),
        refraction_map.clone(),
    );
    if !rt_on {
        // Analytic sky reflection fallback only.
        water.extension.water.look.y = 0.0;
        glass.extension.water.look.y = 0.0;
    }
    out.water = water_mats.add(water);
    out.glass = water_mats.add(glass);
    out
}

// Re-export for the plugin registration in main.
pub fn plugins(app: &mut App) {
    app.add_plugins(bevy::pbr::MaterialPlugin::<OwGroundMaterial>::default())
        .add_plugins(bevy::pbr::MaterialPlugin::<OwFoliageMaterial>::default())
        .add_plugins(bevy::pbr::MaterialPlugin::<super::water::OwWaterMaterial>::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_indices_match_table() {
        assert_eq!(Surface::all().len(), SURFACE_COUNT);
        for (i, s) in Surface::all().iter().enumerate() {
            assert_eq!(s.index(), i, "{s:?}");
        }
    }

    #[test]
    fn wet_surfaces_darken_and_shine_and_snow_covers_roofs() {
        let (dry_ballast, dry_tint) = surface_weather_look(Surface::Ballast, 0.0, 0.0);
        let (wet_ballast, wet_tint) = surface_weather_look(Surface::Ballast, 1.0, 0.0);
        assert!(
            wet_ballast < dry_ballast - 0.10,
            "ballast wet rough {wet_ballast} dry {dry_ballast}"
        );
        assert!(wet_tint[0] < dry_tint[0] * 0.8, "wet ballast must darken");
        let (dry_rail, _) = surface_weather_look(Surface::RailSteel, 0.0, 0.0);
        let (wet_rail, wet_rail_tint) = surface_weather_look(Surface::RailSteel, 1.0, 0.0);
        assert!(
            wet_rail < 0.10 && wet_rail < dry_rail * 0.4,
            "wet rail {wet_rail}"
        );
        assert!(wet_rail_tint[0] > 0.40, "wet rail stays bright");
        let (dry_roof, dry_roof_tint) = surface_weather_look(Surface::SlateRoof, 0.0, 0.0);
        let (wet_roof, wet_roof_tint) = surface_weather_look(Surface::SlateRoof, 1.0, 0.0);
        assert!(wet_roof < dry_roof * 0.85);
        assert!(wet_roof_tint[0] < dry_roof_tint[0] * 0.8);
        let (snow_roof, snow_tint) = surface_weather_look(Surface::SlateRoof, 0.0, 1.0);
        assert!(snow_roof > 0.85, "snow roof rough {snow_roof}");
        assert!(
            snow_tint[0] > 0.85 && snow_tint[2] > 0.90,
            "snow roof must turn white"
        );
        let (dry_platform, _) = surface_weather_look(Surface::PlatformTop, 0.0, 0.0);
        let (wet_platform, _) = surface_weather_look(Surface::PlatformTop, 1.0, 0.0);
        assert!(
            wet_platform < dry_platform * 0.85,
            "wet platform must shine"
        );
    }

    #[test]
    fn rail_head_and_metals_use_a_metal_spec() {
        let (_, _, rail_rough, rail_metal, _) = Surface::RailSteel.spec();
        assert!(rail_metal > 0.7, "rail metal {rail_metal}");
        assert!(rail_rough < 0.4, "rail rough {rail_rough}");
        for s in [
            Surface::Ballast,
            Surface::Asphalt,
            Surface::BrickRed,
            Surface::SlateRoof,
            Surface::TileRoof,
            Surface::Sleeper,
        ] {
            let (tex, _, rough, _, _) = s.spec();
            assert!(tex.is_some(), "{s:?} has a texture set");
            assert!(rough >= 0.6 && rough <= 1.0, "{s:?} rough {rough}");
        }
    }

    #[test]
    fn textured_surfaces_name_a_known_set() {
        for s in Surface::all() {
            if let Some(name) = s.spec().0 {
                assert!(
                    super::super::textures::OW_TEXTURE_SETS.contains(&name),
                    "{s:?} uses unknown set {name}"
                );
            }
        }
    }
}

/// Startup: load the curated texture sets and our own water normal map.
pub fn startup_ow_textures(
    mut commands: Commands,
    asset_server: Res<AssetServer>,
    mut images: ResMut<Assets<Image>>,
) {
    let water_normal = images.add(super::water::make_water_normal_image());
    let textures = OwTextures::load(&asset_server, water_normal);
    commands.insert_resource(textures);
}

/// Startup (chained after `startup_ow_textures`): create every Open World
/// material and store the handles in the `OwMaterials` resource.
pub fn create_ow_materials(
    mut commands: Commands,
    textures: Option<Res<OwTextures>>,
    mut images: ResMut<Assets<Image>>,
    mut ground_mats: ResMut<Assets<OwGroundMaterial>>,
    mut foliage_mats: ResMut<Assets<OwFoliageMaterial>>,
    mut water_mats: ResMut<Assets<super::water::OwWaterMaterial>>,
    mut standard: ResMut<Assets<StandardMaterial>>,
) {
    let Some(textures) = textures else {
        return;
    };
    let cfg = super::rt::RtConfig::from_env();
    let reflection = images.add(super::rt::atlas_image(&cfg));
    let refraction = images.add(super::rt::atlas_image(&cfg));
    commands.insert_resource(super::rt::OwRtAtlas {
        reflection: reflection.clone(),
        refraction: refraction.clone(),
        config: cfg,
    });
    let mats = create_materials(
        &textures,
        &mut ground_mats,
        &mut foliage_mats,
        &mut water_mats,
        &mut standard,
        reflection,
        refraction,
        cfg.enabled,
    );
    commands.insert_resource(mats);
}
