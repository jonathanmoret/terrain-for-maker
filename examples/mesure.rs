//! Mesure le coût des opérations sur le plus grand terrain.
//! `cargo run --release --example mesure`

use glam::Vec2;
use std::time::Instant;
use terrain_for_maker::bezier::{Bezier, Node};
use terrain_for_maker::brush::{Brush, Tool};
use terrain_for_maker::elements::{Bump, Effect, Element, Origin, Wave};
use terrain_for_maker::heightmap::Heightmap;
use terrain_for_maker::project::Project;
use terrain_for_maker::relief::{Erosion, ErosionKind, Generator, Progress, terraces};
use terrain_for_maker::stl::Solid;
use terrain_for_maker::surface::Surface;
use terrain_for_maker::{hatch, layers};

fn timed<T>(name: &str, work: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = work();
    println!("{name} : {:.3} s", start.elapsed().as_secs_f64());
    result
}

fn main() {
    let mut project = Project::new(500.0, 500.0, 0.1);
    let terrain = &mut project.terrain;
    let (cols, rows) = (terrain.field().cols(), terrain.field().rows());
    println!("{cols} x {rows} points");
    for (tool, name) in [
        (Tool::Raise, "élever"),
        (Tool::Smooth, "lisser"),
        (Tool::Flatten, "aplanir"),
        (Tool::Noise, "bruit"),
        (Tool::Terrace, "terrasses"),
    ] {
        for radius_mm in [15.0, 50.0, 250.0] {
            let brush = Brush {
                radius_mm,
                ..Default::default()
            };
            let center = Vec2::splat(250.0);
            let mut stroke = terrain.begin_stroke(center);
            // La première image copie la zone pour l'annulation.
            terrain.advance(&mut stroke, &brush, tool, center, 0.016);
            let start = Instant::now();
            for i in 0..20 {
                let to = Vec2::splat(250.0 + i as f32 * radius_mm * 0.01);
                terrain.advance(&mut stroke, &brush, tool, to, 0.016);
            }
            let ms = start.elapsed().as_secs_f64() * 1000.0 / 20.0;
            println!("{name:9} rayon {radius_mm:5} mm : {ms:6.2} ms par image");
            terrain.commit();
        }
    }

    let line = Origin::line(Vec2::new(100.0, 100.0), Vec2::new(300.0, 250.0));
    // Une courbe de dix points qui serpente sur tout le terrain.
    let mut bezier = Bezier {
        nodes: (0..10)
            .map(|i| Vec2::new(50.0 + 40.0 * i as f32, 150.0 + (i % 2) as f32 * 200.0))
            .map(Node::corner)
            .collect(),
        closed: false,
    };
    bezier.smooth_all();
    let curve = Origin::Bezier(bezier);
    let bump = Effect::Bump(Bump::default());
    let wave = Effect::Wave(Wave::default());
    for (name, origin, effect) in [
        ("droite", &line, bump),
        ("onde", &line, wave),
        ("courbe", &curve, bump),
        ("onde en courbe", &curve, wave),
    ] {
        terrain.edit_layer(|l| {
            l.elements.push(Element {
                origin: origin.clone(),
                effect,
            })
        });
        timed(&format!("déplacer une {name}"), || {
            terrain.edit_layer(|l| {
                l.elements
                    .last_mut()
                    .unwrap()
                    .origin
                    .translate(Vec2::splat(1.0))
            })
        });
        terrain.commit();
    }

    let progress = Progress::default();
    let heights = timed("générer", || {
        Generator::default().run(cols, rows, 0.1, &progress)
    });
    timed("remplacer", || {
        terrain.replace_sculpt(heights.unwrap(), false)
    });
    for (name, kind) in [
        ("pluie", ErosionKind::Rain),
        ("éboulement", ErosionKind::Landslide),
    ] {
        let erosion = Erosion {
            kind,
            ..Default::default()
        };
        let start = timed("préparer", || erosion.prepare(terrain.field()));
        let result = timed(name, || erosion.run(start, &progress)).unwrap();
        timed("appliquer", || terrain.edit_all(|f| result.apply(f)));
    }
    timed("terrasses", || terrain.edit_all(|f| terraces(f, 3.0, 0.8)));
    timed("annuler", || terrain.undo());

    let path = std::env::temp_dir().join("mesure.terrain");
    timed("enregistrer", || project.save(&path)).unwrap();
    let project = timed("ouvrir", || Project::load(&path)).unwrap();
    std::fs::remove_file(&path).unwrap();

    let field = project.terrain.field();
    let solid = timed("STL, préparer", || Solid::new(field, 0.2, 3.0));
    for tolerance in [0.0, 0.02, 0.05] {
        let count = solid.triangle_count(tolerance);
        println!("  écart de {tolerance} mm : {count} triangles");
    }
    timed("STL, écrire", || {
        solid.write(0.02, &mut std::io::sink(), &Default::default())
    })
    .unwrap();
    let surface = timed("surface", || Surface::new(field));
    timed("couches", || {
        layers::stack(surface.clone(), &Default::default())
    });
    for height_scale in [1.0, 10.0, 100.0] {
        let settings = hatch::Settings {
            height_scale,
            ..Default::default()
        };
        let drawing = timed("lignes", || hatch::lines(surface.clone(), &settings));
        let points = drawing.map(|d| d.paths.iter().map(|p| p.1.points.len()).sum::<usize>());
        println!("  hauteurs x{height_scale} : {points:?} points");
    }
    timed("heightmap", || {
        Heightmap::new(field, &Default::default()).write_png(std::io::sink())
    })
    .unwrap();
}
