#include <metal_stdlib>
#include <simd/simd.h>

using namespace metal;

/* A textured mesh with one light, drawn by a vertex and a fragment
   function, and a kernel that tone maps the frame that they draw. */

struct Uniforms {
    float4x4 modelViewProjection;
    float3x3 normalMatrix;
    float3 lightDirection;
    float exposure;
};

struct VertexIn {
    float3 position [[attribute(0)]];
    float3 normal [[attribute(1)]];
    float2 uv [[attribute(2)]];
};

struct VertexOut {
    float4 position [[position]];
    float3 normal;
    float2 uv;
};

constant float kAmbient = 0.05f;
constant uint kMask = 0xFF'FF;

vertex VertexOut vertex_main(VertexIn in [[stage_in]],
                             constant Uniforms &uniforms [[buffer(1)]],
                             uint id [[vertex_id]])
{
    VertexOut out;
    out.position = uniforms.modelViewProjection * float4(in.position, 1.0);
    out.normal = uniforms.normalMatrix * in.normal;
    out.uv = in.uv;
    return out;
}

fragment half4 fragment_main(VertexOut in [[stage_in]],
                             constant Uniforms &uniforms [[buffer(1)]],
                             texture2d<half, access::sample> albedo [[texture(0)]],
                             sampler linear [[sampler(0)]])
{
    half3 base = albedo.sample(linear, in.uv).rgb;
    float diffuse = max(dot(normalize(in.normal), -uniforms.lightDirection), 0.0f);
    half3 color = base * half(diffuse + kAmbient);
    if (color.r < 0.001h) {
        discard_fragment();
    }
    return half4(color, 1.0h);
}

kernel void tone_map(texture2d<float, access::read_write> frame [[texture(0)]],
                     constant Uniforms &uniforms [[buffer(0)]],
                     uint2 gid [[thread_position_in_grid]])
{
    if (gid.x >= frame.get_width() || gid.y >= frame.get_height()) {
        return;
    }
    float4 color = frame.read(gid);
    color.rgb = 1.0f - exp(-color.rgb * uniforms.exposure);
    threadgroup_barrier(mem_flags::mem_texture);
    frame.write(color, gid);
}
