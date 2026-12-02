#include "common.hlsli"
#define TILE 8

// A deferred lighting pass: a vertex shader for a full-screen triangle,
// a pixel shader that resolves the G-buffer, and a compute shader that blurs.

cbuffer Frame : register(b0)
{
    float4x4 viewProj;
    float4x4 inverseViewProj;
    float3 cameraPosition;
    float exposure;
};

Texture2D<float4> albedo : register(t0);
Texture2D<float4> normals : register(t1);
Texture2D<float> depth : register(t2);
RWTexture2D<float4> output : register(u0);
SamplerState linearClamp : register(s0);
StructuredBuffer<uint> lightIndices : register(t3);

struct VSOutput
{
    float4 position : SV_Position;
    float2 uv : TEXCOORD0;
};

VSOutput vs_main(uint id : SV_VertexID)
{
    VSOutput o;
    o.uv = float2((id << 1) & 2, id & 2);
    o.position = float4(o.uv * float2(2.0f, -2.0f) + float2(-1.0f, 1.0f), 0.0f, 1.0f);
    return o;
}

float3 reconstruct(float2 uv, float z)
{
    float4 clip = float4(uv * 2.0f - 1.0f, z, 1.0f);
    float4 world = mul(inverseViewProj, clip);
    return world.xyz / world.w;
}

float4 ps_main(VSOutput input) : SV_Target
{
    float3 base = albedo.Sample(linearClamp, input.uv).rgb;
    float3 n = normalize(normals.Sample(linearClamp, input.uv).xyz * 2.0f - 1.0f);
    float3 p = reconstruct(input.uv, depth.Sample(linearClamp, input.uv));
    float3 l = normalize(float3(0.3f, 1.0f, 0.2f));
    float3 v = normalize(cameraPosition - p);
    float specular = pow(saturate(dot(n, normalize(l + v))), 64.0f);
    float3 color = base * saturate(dot(n, l)) + specular;
    return float4(1.0f - exp(-color * exposure), 1.0f);
}

groupshared float4 tile[TILE * TILE];

[numthreads(TILE, TILE, 1)]
void cs_blur(uint3 id : SV_DispatchThreadID, uint index : SV_GroupIndex)
{
    tile[index] = output[id.xy];
    GroupMemoryBarrierWithGroupSync();
    float4 sum = 0;
    [unroll]
    for (int i = 0; i < TILE; ++i)
    {
        sum += tile[(index + i) % (TILE * TILE)];
    }
    output[id.xy] = lerp(tile[index], sum / TILE, 0.5f);
}
