use bevy::{input::mouse::AccumulatedMouseMotion, prelude::*};

#[derive(Component)]
pub struct Globe;

pub fn spawn(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(0.0, 0.0, 7.5).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    commands.spawn((
        Mesh3d(meshes.add(Sphere::new(2.35).mesh().uv(72, 48))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color: Color::srgb(0.045, 0.22, 0.27),
            metallic: 0.12,
            perceptual_roughness: 0.72,
            ..default()
        })),
        Globe,
    ));

    commands.spawn((
        PointLight {
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(-3.5, 4.0, 5.5),
    ));

    commands.spawn((
        DirectionalLight {
            illuminance: 1_200.0,
            ..default()
        },
        Transform::from_xyz(4.0, 2.0, -3.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

pub fn rotate(
    time: Res<Time>,
    buttons: Res<ButtonInput<MouseButton>>,
    mouse_motion: Res<AccumulatedMouseMotion>,
    mut globe: Query<&mut Transform, With<Globe>>,
) {
    let Ok(mut transform) = globe.single_mut() else {
        return;
    };

    if buttons.pressed(MouseButton::Left) && mouse_motion.delta.length_squared() > 0.0 {
        transform.rotate_y(mouse_motion.delta.x * 0.006);
        transform.rotate_local_x(mouse_motion.delta.y * 0.006);
    } else {
        transform.rotate_y(time.delta_secs() * 0.055);
    }
}
