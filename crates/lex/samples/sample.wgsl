// A lit, textured mesh and a compute pass that culls its instances.

enable f16;

struct Camera {
    view_proj: mat4x4<f32>,
    position: vec3<f32>,
    exposure: f32,
}

struct VertexInput {
    @location(0) position: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
}

struct VertexOutput {
    @builtin(position) clip: vec4f,
    @location(0) normal: vec3f,
    @location(1) uv: vec2f,
}

@group(0) @binding(0) var<uniform> camera: Camera;
@group(1) @binding(0) var albedo: texture_2d<f32>;
@group(1) @binding(1) var linear_clamp: sampler;
@group(2) @binding(0) var<storage, read> instances: array<mat4x4f>;
@group(2) @binding(1) var<storage, read_write> visible: array<atomic<u32>>;

const LIGHT = vec3f(0.3, 1.0, 0.2);
override WORKGROUP: u32 = 64u;

/* Block comments nest in WGSL,
   /* so this inner one closes */
   and the outer one closes after it. */

@vertex
fn vs_main(in: VertexInput, @builtin(instance_index) instance: u32) -> VertexOutput {
    var out: VertexOutput;
    let model = instances[instance];
    out.clip = camera.view_proj * model * vec4f(in.position, 1.0);
    out.normal = normalize((model * vec4f(in.normal, 0.0)).xyz);
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4f {
    let base = textureSample(albedo, linear_clamp, in.uv).rgb;
    let diffuse = max(dot(in.normal, normalize(LIGHT)), 0.0);
    let color = base * (diffuse + 0.05);
    return vec4f(1.0 - exp(-color * camera.exposure), 1.0);
}

@compute @workgroup_size(WORKGROUP)
fn cull(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= arrayLength(&instances) {
        return;
    }
    let center = instances[id.x][3].xyz;
    let half_size = 1.0h;
    if distance(center, camera.position) < 100.0 {
        atomicAdd(&visible[0], 1u);
    }
}
