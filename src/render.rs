//! Affichage du terrain sur la carte graphique.
//!
//! Les hauteurs sont dans une texture ; la surface est découpée en morceaux
//! dont la finesse dépend de la distance. Le nombre de triangles reste ainsi
//! à peu près constant, quelle que soit la taille du terrain.

use crate::camera::Camera;
use crate::heightfield::{Heightfield, Rect};
use bytemuck::{Pod, Zeroable};
use eframe::wgpu;
use glam::{Mat4, Vec2, Vec3, Vec4};

/// Côté d'un morceau, en mailles. Doit correspondre à N dans shader.wgsl.
const CHUNK: u32 = 64;
/// Taille maximale visée pour une maille affichée, en pixels.
const CELL_PIXELS: f32 = 2.0;

pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: Mat4,
    eye: Vec4,
    cursor: Vec4,
    cursor_color: Vec4,
    heights: Vec4,
    spacing: Vec4,
    size: [u32; 4],
}

#[derive(Clone, Copy, Debug)]
pub struct Cursor {
    pub center_mm: Vec2,
    pub radius_mm: f32,
    pub square: bool,
    /// Couleur en lumière linéaire.
    pub color: Vec3,
}

/// Couleurs de la surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Palette {
    /// La même couleur partout.
    Plain = 0,
    /// Du vert en bas au blanc en haut.
    Heights = 1,
    /// Du noir en bas au blanc en haut, comme une heightmap.
    Gray = 4,
}

/// Tout ce qui décrit une image, hors contenu du terrain.
#[derive(Clone, Copy, Debug)]
pub struct Scene {
    pub camera: Camera,
    pub viewport_px: Vec2,
    pub base_mm: f32,
    pub min_max: (f32, f32),
    pub cursor: Option<Cursor>,
    pub palette: Palette,
    pub grid_mm: Option<f32>,
}

pub struct TerrainRenderer {
    layout: wgpu::BindGroupLayout,
    terrain: wgpu::RenderPipeline,
    wall: wgpu::RenderPipeline,
    bottom: wgpu::RenderPipeline,
    uniforms: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    instances: wgpu::Buffer,
    instance_count: u32,
    srgb_target: bool,
    loaded: Option<Loaded>,
}

struct Loaded {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    cols: u32,
    rows: u32,
    spacing: f32,
}

impl TerrainRenderer {
    pub fn new(device: &wgpu::Device, target: wgpu::TextureFormat, samples: u32) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });
        let both = wgpu::ShaderStages::VERTEX_FRAGMENT;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: both,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: both,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let chunk_layout = wgpu::VertexBufferLayout {
            array_stride: 16,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Uint32x4],
        };
        let pipeline = |entry: &str, buffers: &[Option<wgpu::VertexBufferLayout<'_>>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(target.into())],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let mesh = chunk_indices();
        let indices = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("indices"),
            size: (mesh.len() * 4) as u64,
            usage: wgpu::BufferUsages::INDEX,
            mapped_at_creation: true,
        });
        indices
            .get_mapped_range_mut(..)
            .expect("tampon tout juste créé")
            .copy_from_slice(bytemuck::cast_slice(&mesh));
        indices.unmap();

        Self {
            terrain: pipeline("vs_terrain", &[Some(chunk_layout)]),
            wall: pipeline("vs_wall", &[]),
            bottom: pipeline("vs_bottom", &[]),
            layout,
            uniforms: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("uniforms"),
                size: size_of::<Uniforms>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            indices,
            index_count: mesh.len() as u32,
            instances: instance_buffer(device, 256),
            instance_count: 0,
            srgb_target: target.is_srgb(),
            loaded: None,
        }
    }

    /// Charge un nouveau terrain.
    pub fn load(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, field: &Heightfield) {
        let (cols, rows) = (field.cols() as u32, field.rows() as u32);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hauteurs"),
            size: wgpu::Extent3d {
                width: cols,
                height: rows,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniforms.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &texture.create_view(&Default::default()),
                    ),
                },
            ],
        });
        self.loaded = Some(Loaded {
            texture,
            bind_group,
            cols,
            rows,
            spacing: field.spacing(),
        });
        self.update(queue, field, field.full_rect());
    }

    /// Envoie à la carte graphique la seule zone modifiée.
    pub fn update(&self, queue: &wgpu::Queue, field: &Heightfield, rect: Rect) {
        let Some(loaded) = &self.loaded else { return };
        let start = rect.y0 * field.cols() + rect.x0;
        let end = (rect.y1 - 1) * field.cols() + rect.x1;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &loaded.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: rect.x0 as u32,
                    y: rect.y0 as u32,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&field.data()[start..end]),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(field.cols() as u32 * 4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: rect.width() as u32,
                height: rect.height() as u32,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Prépare l'image : caméra, pinceau et choix des morceaux à dessiner.
    pub fn prepare(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, scene: &Scene) {
        let Some(loaded) = &self.loaded else { return };
        let aspect = scene.viewport_px.x / scene.viewport_px.y.max(1.0);
        let view_proj = scene.camera.view_proj(aspect);
        let (lo, hi) = scene.min_max;
        let floor = lo - scene.base_mm;
        let cursor = scene.cursor;
        let options = scene.palette as u32 | (self.srgb_target as u32) << 1;
        let uniforms = Uniforms {
            view_proj,
            eye: scene.camera.eye().extend(1.0),
            cursor: cursor.map_or(Vec4::ZERO, |c| {
                Vec4::new(
                    c.center_mm.x,
                    c.center_mm.y,
                    c.radius_mm,
                    c.square as u32 as f32,
                )
            }),
            cursor_color: cursor.map_or(Vec4::ZERO, |c| c.color.extend(1.0)),
            heights: Vec4::new(lo, hi, floor, scene.grid_mm.unwrap_or(0.0)),
            spacing: Vec4::new(loaded.spacing, 0.0, 0.0, 0.0),
            size: [loaded.cols, loaded.rows, options, 0],
        };
        queue.write_buffer(&self.uniforms, 0, bytemuck::bytes_of(&uniforms));

        let chunks = select_chunks(&Selection {
            cells: [loaded.cols - 1, loaded.rows - 1],
            spacing: loaded.spacing,
            z: (floor, hi),
            view_proj,
            camera: scene.camera,
            viewport_height: scene.viewport_px.y,
        });
        let bytes: &[u8] = bytemuck::cast_slice(&chunks);
        if bytes.len() as u64 > self.instances.size() {
            self.instances = instance_buffer(device, chunks.len().next_power_of_two());
        }
        queue.write_buffer(&self.instances, 0, bytes);
        self.instance_count = chunks.len() as u32;
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass<'_>) {
        let Some(loaded) = &self.loaded else { return };
        pass.set_bind_group(0, &loaded.bind_group, &[]);
        pass.set_pipeline(&self.terrain);
        pass.set_vertex_buffer(0, self.instances.slice(..));
        pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.index_count, 0, 0..self.instance_count);
        pass.set_pipeline(&self.wall);
        pass.draw(0..(loaded.cols - 1) * 6, 0..2);
        pass.draw(0..(loaded.rows - 1) * 6, 2..4);
        pass.set_pipeline(&self.bottom);
        pass.draw(0..6, 0..1);
    }

    /// Nombre de triangles de la dernière image, pour la surface.
    pub fn triangles(&self) -> u32 {
        self.instance_count * self.index_count / 3
    }
}

fn instance_buffer(device: &wgpu::Device, count: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("morceaux"),
        size: (count * 16) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Une grille de 64 x 64 mailles, bordée de quatre jupes.
fn chunk_indices() -> Vec<u32> {
    let side = CHUNK + 1;
    let mut v = Vec::with_capacity((CHUNK * (CHUNK + 4) * 6) as usize);
    let mut quad = |a: u32, b: u32, c: u32, d: u32| v.extend([a, b, c, a, c, d]);
    for y in 0..CHUNK {
        for x in 0..CHUNK {
            let a = y * side + x;
            quad(a, a + 1, a + side + 1, a + side);
        }
    }
    for edge in 0..4 {
        for t in 0..CHUNK {
            let top = |t: u32| match edge {
                0 => t,
                1 => CHUNK * side + t,
                2 => t * side,
                _ => t * side + CHUNK,
            };
            let skirt = side * side + edge * side + t;
            quad(top(t), top(t + 1), skirt + 1, skirt);
        }
    }
    v
}

struct Selection {
    cells: [u32; 2],
    spacing: f32,
    z: (f32, f32),
    view_proj: Mat4,
    camera: Camera,
    viewport_height: f32,
}

/// Morceaux visibles : origine, pas entre deux points, réserve.
fn select_chunks(s: &Selection) -> Vec<[u32; 4]> {
    let mut step = 1;
    while CHUNK * step < s.cells[0].max(s.cells[1]) {
        step *= 2;
    }
    let mut out = Vec::new();
    visit(s, [0, 0], step, &mut out);
    out
}

fn visit(s: &Selection, origin: [u32; 2], step: u32, out: &mut Vec<[u32; 4]>) {
    if origin[0] >= s.cells[0] || origin[1] >= s.cells[1] {
        return;
    }
    let far = [0, 1].map(|k| (origin[k] + CHUNK * step).min(s.cells[k]) as f32 * s.spacing);
    let min = Vec3::new(
        origin[0] as f32 * s.spacing,
        origin[1] as f32 * s.spacing,
        s.z.0,
    );
    let max = Vec3::new(far[0], far[1], s.z.1);
    if outside(&s.view_proj, min, max) {
        return;
    }
    let eye = s.camera.eye();
    let distance = eye.distance(eye.clamp(min, max)).max(1e-3);
    let scale = s.camera.pixels_per_mm(s.viewport_height, distance);
    if step > 1 && s.spacing * step as f32 * scale > CELL_PIXELS {
        let half = CHUNK * step / 2;
        for (dx, dy) in [(0, 0), (half, 0), (0, half), (half, half)] {
            visit(s, [origin[0] + dx, origin[1] + dy], step / 2, out);
        }
    } else {
        out.push([origin[0], origin[1], step, 0]);
    }
}

/// Vrai si la boîte est entièrement hors du champ de la caméra.
fn outside(view_proj: &Mat4, min: Vec3, max: Vec3) -> bool {
    let corners: [Vec4; 8] = std::array::from_fn(|i| {
        let pick = |bit: usize, k: usize| if i & bit == 0 { min[k] } else { max[k] };
        *view_proj * Vec4::new(pick(1, 0), pick(2, 1), pick(4, 2), 1.0)
    });
    let all = |f: fn(&Vec4) -> bool| corners.iter().all(f);
    all(|c| c.x < -c.w)
        || all(|c| c.x > c.w)
        || all(|c| c.y < -c.w)
        || all(|c| c.y > c.w)
        || all(|c| c.z < 0.0)
        || all(|c| c.z > c.w)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection(camera: &Camera, cells: [u32; 2], spacing: f32) -> Selection {
        Selection {
            cells,
            spacing,
            z: (-3.0, 30.0),
            view_proj: camera.view_proj(1.5),
            camera: *camera,
            viewport_height: 1000.0,
        }
    }

    #[test]
    fn chunks_cover_the_terrain_exactly_once() {
        let mut camera = Camera::framing(200.0, 200.0);
        camera.pitch = 1.5;
        let cells = [1000, 700];
        let chunks = select_chunks(&selection(&camera, cells, 0.2));
        let mut covered = vec![0u8; (cells[0] * cells[1]) as usize];
        for [x, y, step, _] in chunks {
            for j in y..(y + CHUNK * step).min(cells[1]) {
                for i in x..(x + CHUNK * step).min(cells[0]) {
                    covered[(j * cells[0] + i) as usize] += 1;
                }
            }
        }
        assert!(covered.iter().all(|&c| c == 1));
    }

    #[test]
    fn the_largest_terrain_stays_affordable_at_every_distance() {
        let mut worst = 0;
        for distance in [5.0, 20.0, 60.0, 150.0, 400.0, 1100.0] {
            for pitch in [0.05, 0.4, 1.0, 1.5] {
                let mut camera = Camera::framing(500.0, 500.0);
                camera.distance = distance;
                camera.pitch = pitch;
                let n = select_chunks(&selection(&camera, [5000, 5000], 0.1)).len();
                assert!(n > 0);
                worst = worst.max(n);
            }
        }
        let triangles = worst * (CHUNK * (CHUNK + 4) * 2) as usize;
        println!("au pire {worst} morceaux, {triangles} triangles");
        assert!(triangles < 12_000_000, "{triangles}");
    }
}
