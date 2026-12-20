//! Head-up display: speed, throttle, brake and a controls hint.

use bevy::prelude::*;

use crate::{
    camera::CameraRig,
    route::TrackPath,
    train::{MAX_BRAKE, MAX_THROTTLE, Reverser, TrainState},
};

#[derive(Component)]
pub(crate) enum HudField {
    Title,
    SpeedKmh,
    SpeedMph,
    Throttle,
    Brake,
    Status,
}

const PANEL_BG: Color = Color::srgba(0.015, 0.025, 0.045, 0.78);
const TEXT_MAIN: Color = Color::srgb(0.95, 0.96, 0.98);
const TEXT_DIM: Color = Color::srgb(0.68, 0.74, 0.82);
const ACCENT: Color = Color::srgb(0.95, 0.72, 0.24);

pub fn setup_hud(mut commands: Commands, track: Res<TrackPath>) {
    let title = format!("{}  |  0%", track.name.to_uppercase());

    // Driving panel, bottom left.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(22),
                bottom: px(22),
                width: px(400),
                padding: UiRect {
                    left: px(20),
                    right: px(20),
                    top: px(14),
                    bottom: px(16),
                },
                flex_direction: FlexDirection::Column,
                row_gap: px(4),
                border_radius: BorderRadius::all(px(14)),
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|panel| {
            panel.spawn((
                Text::new(title),
                TextFont::from_font_size(15.0),
                TextColor(ACCENT),
                HudField::Title,
            ));

            // Big speed readout in km/h.
            panel
                .spawn(Node {
                    flex_direction: FlexDirection::Row,
                    align_items: AlignItems::Baseline,
                    column_gap: px(8),
                    ..default()
                })
                .with_children(|row| {
                    row.spawn((
                        Text::new("0"),
                        TextFont::from_font_size(58.0),
                        TextColor(TEXT_MAIN),
                        HudField::SpeedKmh,
                    ));
                    row.spawn((
                        Text::new("km/h"),
                        TextFont::from_font_size(22.0),
                        TextColor(TEXT_DIM),
                    ));
                });

            panel.spawn((
                Text::new("0 mph"),
                TextFont::from_font_size(25.0),
                TextColor(TEXT_MAIN),
                Node {
                    margin: UiRect {
                        bottom: px(8),
                        ..default()
                    },
                    ..default()
                },
                HudField::SpeedMph,
            ));

            panel.spawn((
                Text::new("THROTTLE  [........]  0/8"),
                TextFont::from_font_size(19.0),
                TextColor(ACCENT),
                HudField::Throttle,
            ));
            panel.spawn((
                Text::new("BRAKE     [.....]     0/5"),
                TextFont::from_font_size(19.0),
                TextColor(Color::srgb(0.96, 0.56, 0.52)),
                HudField::Brake,
            ));
            panel.spawn((
                Text::new("FWD  |  Grade +0.0%  |  Chase cam"),
                TextFont::from_font_size(15.0),
                TextColor(TEXT_DIM),
                Node {
                    margin: UiRect {
                        top: px(6),
                        ..default()
                    },
                    ..default()
                },
                HudField::Status,
            ));
        });

    // Controls hint, top right.
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                right: px(22),
                top: px(22),
                padding: UiRect {
                    left: px(16),
                    right: px(18),
                    top: px(12),
                    bottom: px(14),
                },
                flex_direction: FlexDirection::Column,
                row_gap: px(6),
                border_radius: BorderRadius::all(px(12)),
                ..default()
            },
            BackgroundColor(PANEL_BG),
        ))
        .with_children(|panel| {
            panel.spawn((
                Text::new("CONTROLS"),
                TextFont::from_font_size(14.0),
                TextColor(ACCENT),
            ));
            panel.spawn((
                Text::new(
                    "W / Up      throttle up\n\
                     S / Down    throttle down\n\
                     A / Left    brake release\n\
                     D / Right   brake apply\n\
                     R           reverser\n\
                     C           cab / chase\n\
                     1-6         views: cab, chase, side,\n\
                                 overhead, trackside, free\n\
                     right mouse look / orbit, wheel zoom\n\
                     B           snap chase behind train\n\
                     T           next trackside spot\n\
                     Esc         quit",
                ),
                TextFont::from_font_size(16.0),
                TextColor(TEXT_DIM),
            ));
        });
}

pub fn update_hud(
    state: Res<TrainState>,
    track: Res<TrackPath>,
    camera_rig: Res<CameraRig>,
    mut fields: Query<(&mut Text, &HudField)>,
) {
    let grade = track.sample((state.s_front - 6.0).max(0.0)).grade_percent;
    let progress = (state.s_front / track.length.max(1.0) * 100.0).clamp(0.0, 100.0);

    let at_front_limit = state.s_front >= track.length - 0.05;
    let at_rear_limit = state.s_front <= state.lower_bound() + 0.05;

    let status = if at_front_limit && state.throttle > 0 && state.reverser != Reverser::Reverse {
        format!(
            "END OF LINE  |  {}  |  {}",
            state.reverser.label(),
            camera_rig.mode.label()
        )
    } else if at_rear_limit && state.throttle > 0 && state.reverser != Reverser::Forward {
        format!(
            "START OF LINE  |  {}  |  {}",
            state.reverser.label(),
            camera_rig.mode.label()
        )
    } else {
        format!(
            "{}  |  Grade {:+.1}%  |  {}",
            state.reverser.label(),
            grade,
            camera_rig.mode.label()
        )
    };

    let throttle_on = state.throttle.clamp(0, MAX_THROTTLE) as usize;
    let throttle_bar = format!(
        "[{}{}]",
        "#".repeat(throttle_on),
        ".".repeat(MAX_THROTTLE as usize - throttle_on)
    );
    let brake_on = state.brake.clamp(0, MAX_BRAKE) as usize;
    let brake_bar = format!(
        "[{}{}]",
        "#".repeat(brake_on),
        ".".repeat(MAX_BRAKE as usize - brake_on)
    );

    for (mut text, field) in &mut fields {
        match field {
            HudField::Title => {
                text.0 = format!("{}  |  {:.0}%", track.name.to_uppercase(), progress);
            }
            HudField::SpeedKmh => text.0 = format!("{:.0}", state.speed_kmh()),
            HudField::SpeedMph => text.0 = format!("{:.0} mph", state.speed_mph()),
            HudField::Throttle => {
                text.0 = format!("THROTTLE  {throttle_bar}  {throttle_on}/{MAX_THROTTLE}");
            }
            HudField::Brake => {
                text.0 = format!("BRAKE     {brake_bar}     {brake_on}/{MAX_BRAKE}");
            }
            HudField::Status => text.0 = status.clone(),
        }
    }
}
