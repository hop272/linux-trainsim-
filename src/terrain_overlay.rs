//! Terrain material extension that adds an OpenRails style detail overlay.
//!
//! OpenRails terrain draws the route TERRTEX texture and multiplies it with a
//! tiled `microtex` overlay at a higher frequency. In snow it swaps the base
//! texture and the overlay for the route's `TERRTEX/SNOW` textures. The base
//! material here is Bevy's `StandardMaterial`; only the fragment shader is
//! replaced so the ground keeps the normal PBR lighting and fog.

use bevy::{
    pbr::{ExtendedMaterial, MaterialExtension},
    prelude::*,
    render::render_resource::AsBindGroup,
    shader::ShaderRef,
};

pub type TerrainMaterial = ExtendedMaterial<StandardMaterial, TerrainOverlay>;

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct TerrainOverlay {
    /// How many times the detail texture repeats per terrain base UV.
    #[uniform(100)]
    pub overlay_scale: f32,
    /// Tiling day detail texture (`microtex` from the route TERRTEX folder).
    #[texture(101)]
    #[sampler(102)]
    pub overlay_texture: Handle<Image>,
    /// 0 = clear ground, 1 = full snow cover. Updated live with the weather.
    #[uniform(103)]
    pub snow_amount: f32,
    /// Snow base texture from the route TERRTEX/SNOW folder, or a procedural
    /// snow texture when the route has none.
    #[texture(104)]
    #[sampler(105)]
    pub snow_texture: Handle<Image>,
    /// Snow microtexture from the route TERRTEX/SNOW folder, or a procedural
    /// snow detail texture when the route has none.
    #[texture(106)]
    #[sampler(107)]
    pub snow_overlay_texture: Handle<Image>,
}

impl MaterialExtension for TerrainOverlay {
    fn fragment_shader() -> ShaderRef {
        "shaders/terrain_overlay.wesl".into()
    }
}

impl TerrainOverlay {
    pub fn new(
        overlay_texture: Handle<Image>,
        snow_texture: Handle<Image>,
        snow_overlay_texture: Handle<Image>,
        overlay_scale: f32,
        snow_amount: f32,
    ) -> Self {
        Self {
            overlay_scale,
            overlay_texture,
            snow_amount,
            snow_texture,
            snow_overlay_texture,
        }
    }

    /// Terrain material with one base texture and the shared detail overlay.
    #[allow(clippy::too_many_arguments)]
    pub fn material(
        base_texture: Handle<Image>,
        base_color: Color,
        overlay_texture: Handle<Image>,
        snow_texture: Handle<Image>,
        snow_overlay_texture: Handle<Image>,
        overlay_scale: f32,
        snow_amount: f32,
    ) -> TerrainMaterial {
        ExtendedMaterial {
            base: StandardMaterial {
                base_color,
                base_color_texture: Some(base_texture),
                perceptual_roughness: 0.94,
                metallic: 0.0,
                // The main camera mirrors clip-space X, which reverses
                // triangle winding. Draw both sides and keep `double_sided`
                // off so the PBR shader keeps the authored terrain normals.
                cull_mode: None,
                double_sided: false,
                ..default()
            },
            extension: TerrainOverlay::new(
                overlay_texture,
                snow_texture,
                snow_overlay_texture,
                overlay_scale,
                snow_amount,
            ),
        }
    }
}
