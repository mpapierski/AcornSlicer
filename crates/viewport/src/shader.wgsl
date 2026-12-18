struct Frame {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    // xyz: direction *towards* the key light, world space.
    light_dir: vec4<f32>,
};

struct Object {
    // xyz: translation applied to the mesh.
    offset: vec4<f32>,
    color: vec4<f32>,
    // x: 1.0 when selected.
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> object: Object;

struct MeshOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
};

@vertex
fn vs_mesh(@location(0) position: vec3<f32>, @location(1) normal: vec3<f32>) -> MeshOut {
    var out: MeshOut;
    let world = position + object.offset.xyz;
    out.clip = frame.view_proj * vec4<f32>(world, 1.0);
    out.world = world;
    out.normal = normal;
    return out;
}

@fragment
fn fs_mesh(in: MeshOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    var n = normalize(in.normal);
    let v = normalize(frame.eye.xyz - in.world);
    var base = object.color.rgb;
    if (!front) {
        // Inside of an open mesh: flip and darken so holes are visible.
        n = -n;
        base = base * 0.45;
    }
    let l = normalize(frame.light_dir.xyz);
    let key = max(dot(n, l), 0.0);
    // Soft fill from the opposite side and a sky/ground hemisphere term.
    let fill = max(dot(n, -l), 0.0) * 0.18;
    let hemi = mix(0.22, 0.38, n.z * 0.5 + 0.5);
    let h = normalize(l + v);
    let spec = pow(max(dot(n, h), 0.0), 48.0) * 0.25;
    var rgb = base * (hemi + key * 0.75 + fill) + vec3<f32>(spec);

    if (object.params.x > 0.5) {
        let rim = pow(1.0 - max(dot(n, v), 0.0), 2.0);
        rgb = mix(rgb, vec3<f32>(1.0, 0.62, 0.15), 0.4 + 0.5 * rim);
    }
    return vec4<f32>(rgb, 1.0);
}

struct LayerOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
    // 0 at the layer's bottom edge, 1 at its top.
    @location(3) v: f32,
};

@vertex
fn vs_layer(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec4<f32>,
    @location(2) color: vec4<f32>,
) -> LayerOut {
    var out: LayerOut;
    out.clip = frame.view_proj * vec4<f32>(position, 1.0);
    out.world = position;
    out.normal = normal.xyz;
    out.color = color.rgb;
    out.v = normal.w;
    return out;
}

@fragment
fn fs_layer(in: LayerOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    var n = normalize(in.normal);
    if (!front) {
        n = -n;
    }
    let v = normalize(frame.eye.xyz - in.world);
    var base = in.color;
    if (object.params.y > 0.5) {
        base = object.color.rgb;
    }
    let l = normalize(frame.light_dir.xyz);
    let key = max(dot(n, l), 0.0);
    let fill = max(dot(n, -l), 0.0) * 0.18;
    let h = normalize(l + v);
    let spec = pow(max(dot(n, h), 0.0), 32.0) * 0.18;
    // Rounded-bead look: darker towards each layer's top and bottom edge.
    // Fade the bead out when a layer is only a few pixels tall, or the
    // stripes alias into moire.
    let ridge = 0.7 + 0.3 * sin(3.14159265 * clamp(in.v, 0.0, 1.0));
    let detail = clamp(1.0 - (fwidth(in.v) - 0.15) * 3.0, 0.0, 1.0);
    let bead = mix(0.89, ridge, detail);
    let rgb = base * (0.3 + key * 0.7 + fill) * bead + vec3<f32>(spec * bead);
    return vec4<f32>(rgb, 1.0);
}

struct LineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_flat(@location(0) position: vec3<f32>, @location(1) color: vec4<f32>) -> LineOut {
    var out: LineOut;
    out.clip = frame.view_proj * vec4<f32>(position, 1.0);
    out.color = color;
    return out;
}

@fragment
fn fs_flat(in: LineOut) -> @location(0) vec4<f32> {
    return in.color;
}

// Linear ramp from zero to the plate-wide maximum for each metric.
// The preview legend uses the same five stops.
fn metric_color(t: f32) -> vec3<f32> {
    let stops = array<vec3<f32>, 5>(
        vec3<f32>(70., 94., 240.), vec3<f32>(29., 197., 238.),
        vec3<f32>(69., 222., 148.), vec3<f32>(255., 217., 77.),
        vec3<f32>(255., 89., 66.)
    );
    let x = t * 4.0;
    let i = min(u32(x), 3u);
    return mix(stops[i], stops[i + 1u], x - f32(i)) / 255.0;
}

// One instance per path segment. Top and both sides of the bead are enough
// for the layer preview. Extend the square ends slightly to join wall corners.
@vertex
fn vs_path(
    @builtin(vertex_index) vertex: u32,
    @location(0) ends: vec4<f32>,
    @location(1) info: vec4<f32>,
    @location(2) color: vec4<f32>,
) -> LayerOut {
    return stroke(vertex, ends, info, color, vec4<f32>(0.0));
}

@vertex
fn vs_motion(
    @builtin(vertex_index) vertex: u32,
    @location(0) ends: vec4<f32>,
    @location(1) info: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) metrics: vec4<f32>,
) -> LayerOut {
    return stroke(vertex, ends, info, color, metrics);
}

fn stroke(vertex: u32, ends: vec4<f32>, info: vec4<f32>, color: vec4<f32>, metrics: vec4<f32>) -> LayerOut {
    let dir = (ends.zw - ends.xy) / max(length(ends.zw - ends.xy), 0.000001);
    let cross_dir = vec2<f32>(dir.y, -dir.x);
    let quad = vertex / 6u;
    let index = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u)[vertex % 6u];
    let last = (index == 1u || index == 2u) != (quad == 2u);
    let upper = index >= 2u;
    let is_top = quad == 0u;
    let side = select(-1.0, 1.0, select(quad == 1u, !upper, is_top));
    let end = select(ends.xy, ends.zw, last);
    let radius = abs(info.z) * 0.5;
    let travel = info.z < 0.0;
    // Stroke profile in alpha: open line, solid fill, or closed loop.
    let solid = color.a > 0.25 && color.a < 0.75;
    let extension = select(0.0, radius, color.a > 0.75);
    let xy = end + cross_dir * (side * radius) + dir * select(-extension, extension, last);
    let z = select(info.x, info.y, is_top || upper);
    var out: LayerOut;
    out.world = vec3<f32>(xy + object.offset.xy, z);
    if (travel) {
        // Lift and descent are vertical. Give them two crossed faces.
        // Horizontal connectors sit just above the layer to avoid Z fighting.
        if (info.x != info.y) {
            let axis = select(vec2<f32>(0., 1.), vec2<f32>(1., 0.), quad == 0u);
            out.world = vec3<f32>(end + axis * select(-radius, radius, upper), select(info.x, info.y, last));
        } else {
            out.world.z += select(-radius, radius, is_top || upper);
        }
    }
    out.clip = frame.view_proj * vec4<f32>(out.world, 1.0);
    out.normal = select(vec3<f32>(side * cross_dir, 0.0), vec3<f32>(0.0, 0.0, 1.0), is_top);
    if (travel) {
        out.normal = vec3<f32>(0., 0., 1.);
        if (object.params.w < 0.5) {
            out.clip = vec4<f32>(2., 2., 2., 1.);
        }
    }
    if (object.params.w < 0.0 && info.w > object.params.z) {
        out.clip = vec4<f32>(2., 2., 2., 1.);
    }
    let channel = u32(object.params.x);
    var base = color.rgb;
    if (channel != 0u) {
        // Channel 4 (requested speed) uses the first of four packed bytes.
        base = metric_color(metrics[channel % 4u]);
    }
    out.color = base * select(0.55, 1.0, info.w == object.params.z);
    // Reuse the antialiased bead shading across adjacent solid strokes.
    let across = select(0.5, 0.5 + 0.5 * side, solid);
    out.v = select(select(0.0, 1.0, upper), across, is_top);
    return out;
}
