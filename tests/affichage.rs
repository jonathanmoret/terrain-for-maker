//! Dessine un terrain sans fenêtre et vérifie l'image obtenue.
//!
//! Sans carte graphique, le test s'arrête sans échouer, sauf si la variable
//! `EXIGER_GPU` est définie.

use eframe::wgpu;
use glam::{Vec2, Vec3};
use std::sync::{Mutex, MutexGuard, OnceLock};
use terrain_for_maker::camera::Camera;
use terrain_for_maker::heightfield::Heightfield;
use terrain_for_maker::render::{Cursor, DEPTH_FORMAT, Palette, Scene, TerrainRenderer};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 480;

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

/// Une seule carte pour tous les tests, l'un après l'autre, comme dans
/// l'application. Le pilote logiciel de Windows s'arrête parfois brutalement
/// quand plusieurs s'ouvrent à la fois.
fn gpu() -> Option<MutexGuard<'static, Gpu>> {
    static GPU: OnceLock<Option<Mutex<Gpu>>> = OnceLock::new();
    let gpu = GPU.get_or_init(|| open_gpu().map(Mutex::new)).as_ref()?;
    // Un test qui échoue n'empêche pas les suivants.
    Some(gpu.lock().unwrap_or_else(|e| e.into_inner()))
}

fn open_gpu() -> Option<Gpu> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        flags: Default::default(),
        memory_budget_thresholds: Default::default(),
        backend_options: Default::default(),
        display: None,
    });
    let adapter = pollster::block_on(instance.request_adapter(&Default::default()));
    let Ok(adapter) = adapter else {
        assert!(
            std::env::var_os("EXIGER_GPU").is_none(),
            "aucune carte graphique"
        );
        eprintln!("test ignoré : aucune carte graphique");
        return None;
    };
    eprintln!("{:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    Some(Gpu { device, queue })
}

/// Dessine la scène et renvoie les pixels RVBA.
fn image(gpu: &Gpu, field: &Heightfield, scene: &Scene) -> Vec<[u8; 4]> {
    let Gpu { device, queue } = gpu;
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut renderer = TerrainRenderer::new(device, format, 4);
    renderer.load(device, queue, field);
    renderer.prepare(device, queue, scene);
    let texture = |format, samples, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: WIDTH,
                height: HEIGHT,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    };
    let attach = wgpu::TextureUsages::RENDER_ATTACHMENT;
    let output = texture(format, 1, attach | wgpu::TextureUsages::COPY_SRC);
    let color = texture(format, 4, attach).create_view(&Default::default());
    let depth = texture(DEPTH_FORMAT, 4, attach).create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &color,
                depth_slice: None,
                resolve_target: Some(&output.create_view(&Default::default())),
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        renderer.draw(&mut pass);
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (WIDTH * HEIGHT * 4) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        output.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(WIDTH * 4),
                rows_per_image: None,
            },
        },
        output.size(),
    );
    queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .unwrap();
    let view = buffer.get_mapped_range(..).unwrap();
    let pixels = view.as_chunks::<4>().0.to_vec();
    if let Some(dir) = std::env::var_os("DOSSIER_IMAGES") {
        let name = std::thread::current().name().unwrap_or("image").to_owned();
        let mut ppm = format!("P6 {WIDTH} {HEIGHT} 255\n").into_bytes();
        ppm.extend(pixels.iter().flat_map(|p| &p[..3]));
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.ppm")), ppm).unwrap();
    }
    pixels
}

fn scene(field: &Heightfield) -> Scene {
    Scene {
        camera: Camera::framing(field.width_mm(), field.depth_mm()),
        viewport_px: Vec2::new(WIDTH as f32, HEIGHT as f32),
        base_mm: 3.0,
        min_max: field.min_max(),
        cursor: None,
        palette: Palette::Plain,
        grid_mm: None,
    }
}

fn hills() -> Heightfield {
    let n = 1001;
    let data = (0..n * n)
        .map(|i| {
            let (x, y) = ((i % n) as f32 * 0.2, (i / n) as f32 * 0.2);
            let bump = (-((x - 120.0).powi(2) + (y - 90.0).powi(2)) / 900.0).exp();
            40.0 * bump + (x * 0.35).sin() * (y * 0.3).cos() * 1.5
        })
        .collect();
    Heightfield::from_data(n, n, 0.2, data)
}

fn is_background(p: &[u8; 4]) -> bool {
    p[..3] == [0, 0, 0]
}

#[test]
fn le_terrain_est_dessine_sans_trou() {
    let Some(gpu) = gpu() else { return };
    let field = hills();
    let pixels = image(&gpu, &field, &scene(&field));
    let covered = pixels.iter().filter(|p| !is_background(p)).count();
    assert!(covered > 60_000, "{covered}");
    // Un plan vertical coupe le bloc en une forme d'un seul tenant : sur chaque
    // colonne de l'image, un trou serait donc une fente entre deux morceaux.
    for x in 0..WIDTH as usize {
        let column: Vec<bool> = (0..HEIGHT as usize)
            .map(|y| !is_background(&pixels[y * WIDTH as usize + x]))
            .collect();
        if let (Some(a), Some(b)) = (
            column.iter().position(|&p| p),
            column.iter().rposition(|&p| p),
        ) {
            assert!(column[a..=b].iter().all(|&p| p), "fente à la colonne {x}");
        }
    }
    // Le relief crée des ombres.
    let light: Vec<u8> = pixels
        .iter()
        .filter(|p| !is_background(p))
        .map(|p| p[1])
        .collect();
    let (lo, hi) = (light.iter().min().unwrap(), light.iter().max().unwrap());
    assert!(hi - lo > 80, "{lo} {hi}");
}

#[test]
fn le_curseur_apparait_la_ou_la_souris_vise() {
    let Some(gpu) = gpu() else { return };
    let field = hills();
    let mut s = scene(&field);
    let ndc = Vec2::new(0.1, -0.1);
    let (origin, dir) = s.camera.ray(ndc, WIDTH as f32 / HEIGHT as f32);
    let hit = field.raycast(origin, dir).expect("terrain visé");
    s.cursor = Some(Cursor {
        center_mm: hit.truncate(),
        radius_mm: 1.5,
        square: false,
        color: Vec3::new(1.0, 0.0, 0.0),
    });
    let pixels = image(&gpu, &field, &s);
    let red: Vec<Vec2> = pixels
        .iter()
        .enumerate()
        .filter(|(_, p)| p[0] as i32 - p[1] as i32 > 90)
        .map(|(i, _)| Vec2::new((i as u32 % WIDTH) as f32, (i as u32 / WIDTH) as f32))
        .collect();
    assert!(!red.is_empty());
    let middle = red.iter().sum::<Vec2>() / red.len() as f32;
    let expected = Vec2::new(
        (ndc.x + 1.0) * 0.5 * WIDTH as f32,
        (1.0 - ndc.y) * 0.5 * HEIGHT as f32,
    );
    assert!(middle.distance(expected) < 4.0, "{middle} {expected}");
}

#[test]
fn une_vue_rapprochee_du_plus_grand_terrain_reste_pleine() {
    let Some(gpu) = gpu() else { return };
    let field = Heightfield::flat(500.0, 500.0, 0.1);
    let mut s = scene(&field);
    s.camera.distance = 20.0;
    s.camera.pitch = 1.2;
    s.palette = Palette::Heights;
    s.grid_mm = Some(10.0);
    let pixels = image(&gpu, &field, &s);
    assert!(pixels.iter().all(|p| !is_background(p)));
}

#[test]
fn les_niveaux_de_gris_vont_du_sombre_au_clair() {
    let Some(gpu) = gpu() else { return };
    // Deux plateaux : le gauche en bas, le droit en haut.
    let data = (0..101 * 101)
        .map(|i| if i % 101 < 50 { 0.0 } else { 20.0 })
        .collect();
    let field = Heightfield::from_data(101, 101, 1.0, data);
    let mut s = scene(&field);
    s.camera = Camera::plan(100.0, 100.0, WIDTH as f32 / HEIGHT as f32);
    s.palette = Palette::Gray;
    let pixels = image(&gpu, &field, &s);
    let at = |x: u32| pixels[(HEIGHT / 2 * WIDTH + x) as usize];
    let (low, high) = (at(WIDTH / 2 - 30), at(WIDTH / 2 + 30));
    for p in [low, high] {
        assert!(
            p[0].abs_diff(p[1]) <= 1 && p[1].abs_diff(p[2]) <= 1,
            "{p:?}"
        );
    }
    assert!(low[0] < 60 && high[0] > 200, "{low:?} {high:?}");
}

#[test]
fn la_vue_de_dessus_montre_tout_le_terrain_a_l_echelle() {
    let Some(gpu) = gpu() else { return };
    let field = hills();
    let aspect = WIDTH as f32 / HEIGHT as f32;
    let mut s = scene(&field);
    s.camera = Camera::plan(field.width_mm(), field.depth_mm(), aspect);
    let pixels = image(&gpu, &field, &s);
    // Le terrain forme un rectangle plein, sans perspective.
    let corner = |x: f32, y: f32| {
        let p = s
            .camera
            .view_proj(aspect)
            .project_point3(Vec3::new(x, y, 0.0));
        Vec2::new(
            (p.x + 1.0) * 0.5 * WIDTH as f32,
            (1.0 - p.y) * 0.5 * HEIGHT as f32,
        )
    };
    let (a, b) = (corner(0.0, field.depth_mm()), corner(field.width_mm(), 0.0));
    for (i, p) in pixels.iter().enumerate() {
        let at = Vec2::new((i as u32 % WIDTH) as f32, (i as u32 / WIDTH) as f32) + 0.5;
        let inside = (at - a).min(b - at).min_element();
        if inside.abs() > 1.5 {
            assert_eq!(!is_background(p), inside > 0.0, "{at}");
        }
    }
}
