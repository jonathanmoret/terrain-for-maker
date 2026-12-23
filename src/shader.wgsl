struct Uniforms {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    // Centre du pinceau en mm, rayon (0 : caché), 1 si la pointe est carrée.
    cursor: vec4<f32>,
    cursor_color: vec4<f32>,
    // Hauteur minimale, maximale, du dessous, puis pas de la grille en mm.
    heights: vec4<f32>,
    // Pas d'échantillonnage en mm, puis réserve.
    spacing: vec4<f32>,
    // Colonnes, lignes, options (1 : couleurs, 2 : sortie sRGB, 4 : gris), réserve.
    size: vec4<u32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var heights: texture_2d<f32>;

// Doit correspondre à CHUNK dans render.rs.
const N: u32 = 64u;
const SIDE: u32 = N + 1u;

struct Varying {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    // Normale d'un flanc, ou zéro pour la surface du relief.
    @location(1) @interpolate(flat) side: vec3<f32>,
};

fn height_at(p: vec2<i32>) -> f32 {
    let last = vec2<i32>(u.size.xy) - 1;
    return textureLoad(heights, clamp(p, vec2<i32>(0), last), 0).r;
}

fn height_smooth(p: vec2<f32>) -> f32 {
    let base = floor(p);
    let f = p - base;
    let i = vec2<i32>(base);
    let a = mix(height_at(i), height_at(i + vec2<i32>(1, 0)), f.x);
    let b = mix(height_at(i + vec2<i32>(0, 1)), height_at(i + vec2<i32>(1, 1)), f.x);
    return mix(a, b, f.y);
}

@vertex
fn vs_terrain(@builtin(vertex_index) id: u32, @location(0) chunk: vec4<u32>) -> Varying {
    var cell: vec2<u32>;
    var skirt = 0.0;
    if (id < SIDE * SIDE) {
        cell = vec2<u32>(id % SIDE, id / SIDE);
    } else {
        // La jupe descend sous le bord du morceau et cache les fentes entre
        // deux niveaux de détail.
        let k = id - SIDE * SIDE;
        let t = k % SIDE;
        switch (k / SIDE) {
            case 0u: { cell = vec2<u32>(t, 0u); }
            case 1u: { cell = vec2<u32>(t, N); }
            case 2u: { cell = vec2<u32>(0u, t); }
            default: { cell = vec2<u32>(N, t); }
        }
        skirt = f32(chunk.z) * u.spacing.x * 3.0;
    }
    let last = u.size.xy - 1u;
    let p = min(chunk.xy + cell * chunk.z, last);
    var z = height_at(vec2<i32>(p));
    // Pas de jupe au bord du terrain : le flanc du bloc s'y trouve déjà.
    var border = p.y == 0u || p.y == last.y;
    if (id >= SIDE * SIDE + 2u * SIDE) { border = p.x == 0u || p.x == last.x; }
    if (skirt > 0.0 && !border) {
        z = max(z - skirt, u.heights.z);
    }
    var out: Varying;
    out.world = vec3<f32>(vec2<f32>(p) * u.spacing.x, z);
    out.clip = u.view_proj * vec4<f32>(out.world, 1.0);
    out.side = vec3<f32>(0.0);
    return out;
}

@vertex
fn vs_wall(@builtin(vertex_index) id: u32, @builtin(instance_index) side: u32) -> Varying {
    // Deux triangles par segment.
    var corners = array<vec2<u32>, 6>(
        vec2<u32>(0u, 0u), vec2<u32>(1u, 0u), vec2<u32>(1u, 1u),
        vec2<u32>(0u, 0u), vec2<u32>(1u, 1u), vec2<u32>(0u, 1u),
    );
    let corner = corners[id % 6u];
    let along = id / 6u + corner.x;
    let last = u.size.xy - 1u;
    var p: vec2<u32>;
    var normal: vec3<f32>;
    switch (side) {
        case 0u: { p = vec2<u32>(along, 0u); normal = vec3<f32>(0.0, -1.0, 0.0); }
        case 1u: { p = vec2<u32>(along, last.y); normal = vec3<f32>(0.0, 1.0, 0.0); }
        case 2u: { p = vec2<u32>(0u, along); normal = vec3<f32>(-1.0, 0.0, 0.0); }
        default: { p = vec2<u32>(last.x, along); normal = vec3<f32>(1.0, 0.0, 0.0); }
    }
    p = min(p, last);
    var z = u.heights.z;
    if (corner.y == 1u) { z = height_at(vec2<i32>(p)); }
    var out: Varying;
    out.world = vec3<f32>(vec2<f32>(p) * u.spacing.x, z);
    out.clip = u.view_proj * vec4<f32>(out.world, 1.0);
    out.side = normal;
    return out;
}

@vertex
fn vs_bottom(@builtin(vertex_index) id: u32) -> Varying {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 0.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0), vec2<f32>(1.0, 1.0), vec2<f32>(0.0, 1.0),
    );
    let last = vec2<f32>(u.size.xy - 1u) * u.spacing.x;
    var out: Varying;
    out.world = vec3<f32>(corners[id] * last, u.heights.z);
    out.clip = u.view_proj * vec4<f32>(out.world, 1.0);
    out.side = vec3<f32>(0.0, 0.0, -1.0);
    return out;
}

fn ramp(t: f32) -> vec3<f32> {
    let low = vec3<f32>(0.20, 0.33, 0.22);
    let mid = vec3<f32>(0.50, 0.42, 0.27);
    let high = vec3<f32>(0.86, 0.85, 0.82);
    if (t < 0.5) { return mix(low, mid, t * 2.0); }
    return mix(mid, high, t * 2.0 - 1.0);
}

@fragment
fn fs_main(in: Varying) -> @location(0) vec4<f32> {
    // Les dérivées se calculent avant tout embranchement.
    let texel = in.world.xy / u.spacing.x;
    let footprint = max(length(fwidth(texel)) * 0.5, 1.0);
    let grid_uv = in.world.xy / max(u.heights.w, 0.001);
    let grid_width = max(fwidth(grid_uv), vec2<f32>(1e-6));
    let offset = in.world.xy - u.cursor.xy;
    var ring = length(offset);
    if (u.cursor.w > 0.5) { ring = max(abs(offset.x), abs(offset.y)); }
    let ring_width = max(fwidth(ring), 1e-6);

    let surface = dot(in.side, in.side) < 0.5;
    var normal = in.side;
    var albedo = vec3<f32>(0.42, 0.40, 0.37);
    if (surface) {
        // Normale lue dans les hauteurs complètes : le détail reste visible
        // même quand la géométrie affichée est simplifiée.
        let dx = height_smooth(texel + vec2<f32>(footprint, 0.0))
               - height_smooth(texel - vec2<f32>(footprint, 0.0));
        let dy = height_smooth(texel + vec2<f32>(0.0, footprint))
               - height_smooth(texel - vec2<f32>(0.0, footprint));
        normal = normalize(vec3<f32>(-dx, -dy, 2.0 * footprint * u.spacing.x));
        albedo = vec3<f32>(0.62, 0.59, 0.54);
        let range = max(u.heights.y - u.heights.x, 1.0);
        let t = clamp((in.world.z - u.heights.x) / range, 0.0, 1.0);
        if ((u.size.z & 1u) != 0u) {
            albedo = ramp(t);
        } else if ((u.size.z & 4u) != 0u) {
            // Régulier pour l'œil. Le noir pur cacherait les formes.
            albedo = vec3<f32>(pow(mix(0.10, 0.97, t), 2.2));
        }
    }

    let sun = normalize(vec3<f32>(-0.55, 0.45, 0.70));
    let sky = 0.5 + 0.5 * normal.z;
    let light = 0.16 + 0.24 * sky + 0.85 * max(dot(normal, sun), 0.0);
    var color = albedo * light;

    if (surface) {
        if (u.heights.w > 0.0) {
            let d = abs(fract(grid_uv - 0.5) - 0.5) / grid_width;
            let line = 1.0 - clamp(min(d.x, d.y), 0.0, 1.0);
            // La grille s'efface au loin, avant de former des moirures.
            let fade = 1.0 - smoothstep(0.1, 0.4, max(grid_width.x, grid_width.y));
            color = mix(color, color * 0.55, line * fade);
        }
        if (u.cursor.z > 0.0) {
            let edge = 1.0 - clamp(abs(ring - u.cursor.z) / ring_width - 0.5, 0.0, 1.0);
            let inside = select(0.0, 0.10, ring < u.cursor.z);
            color = mix(color, u.cursor_color.rgb, max(edge, inside));
        }
    }
    if ((u.size.z & 2u) == 0u) {
        color = pow(color, vec3<f32>(1.0 / 2.2));
    }
    return vec4<f32>(color, 1.0);
}
