//! Terrain material extension that adds an OpenRails style detail overlay.
//!
//! OpenRails terrain draws the route TERRTEX texture and multiplies it with a
//! tiled `microtex` overlay at a higher frequency. The base material here is
//! Bevy's `StandardMaterial`; only the fragment shader is replaced so the
//! ground keeps the normal PBR lighting and fog.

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
    /// Tiling detail texture (`microtex.dds` from the route TERRTEX folder).
    #[texture(101)]
    #[sampler(102)]
    pub overlay_texture: Handle<Image>,
}

impl MaterialExtension for TerrainOverlay {
    fn fragment_shader() -> ShaderRef {
        "shaders/terrain_overlay.wesl".into()
    }
}

impl TerrainOverlay {
    pub fn new(overlay_texture: Handle<Image>, overlay_scale: f32) -> Self {
        Self {
            overlay_scale,
            overlay_texture,
        }
    }

    /// Terrain material with one base texture and the shared detail overlay.
    pub fn material(
        base_texture: Handle<Image>,
        base_color: Color,
        overlay_texture: Handle<Image>,
        overlay_scale: f32,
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
            extension: TerrainOverlay::new(overlay_texture, overlay_scale),
        }
    }
}
