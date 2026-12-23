//! Mesure le coût des opérations sur le plus grand terrain.
//! `cargo run --release --example mesure`

use glam::Vec2;
use std::time::Instant;
use terrain_for_maker::brush::{Brush, Stroke, Tool};
use terrain_for_maker::{history::History, project::Project, stl};

fn main() {
    let mut project = Project::new(500.0, 500.0, 0.1);
    let field = &mut project.field;
    println!("{} x {} points", field.cols(), field.rows());
    for (tool, name) in [
        (Tool::Raise, "élever"),
        (Tool::Smooth, "lisser"),
        (Tool::Flatten, "aplanir"),
    ] {
        for radius_mm in [15.0, 50.0, 250.0] {
            let brush = Brush {
                radius_mm,
                ..Default::default()
            };
            let mut history = History::default();
            let mut stroke = Stroke::begin(field, &mut history, Vec2::splat(250.0));
            // La première image copie la zone pour l'annulation.
            stroke.advance(field, &mut history, &brush, tool, Vec2::splat(250.0), 0.016);
            let start = Instant::now();
            for i in 0..20 {
                let to = Vec2::splat(250.0 + i as f32 * radius_mm * 0.01);
                stroke.advance(field, &mut history, &brush, tool, to, 0.016);
            }
            let ms = start.elapsed().as_secs_f64() * 1000.0 / 20.0;
            println!("{name:8} rayon {radius_mm:5} mm : {ms:6.2} ms par image");
        }
    }

    let path = std::env::temp_dir().join("mesure.terrain");
    let start = Instant::now();
    project.save(&path).unwrap();
    println!("enregistrer : {:.2} s", start.elapsed().as_secs_f64());
    let start = Instant::now();
    let project = Project::load(&path).unwrap();
    println!("ouvrir : {:.2} s", start.elapsed().as_secs_f64());
    std::fs::remove_file(&path).unwrap();

    let step = 3;
    let start = Instant::now();
    stl::write(
        &project.field,
        3.0,
        step,
        &mut std::io::sink(),
        &Default::default(),
    )
    .unwrap();
    println!(
        "STL de {:.1} millions de triangles : {:.2} s",
        stl::triangle_count(&project.field, step) as f64 / 1e6,
        start.elapsed().as_secs_f64()
    );
}
