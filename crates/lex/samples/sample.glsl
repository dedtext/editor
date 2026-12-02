#version 450 core
#extension GL_GOOGLE_include_directive : require
#include "lighting.glsl"

/* A physically based forward pass, lit by one directional light
   and an image of the sky that is sampled for its ambient light. */

layout(location = 0) in vec3 inPosition;
layout(location = 1) in vec3 inNormal;
layout(location = 2) in vec2 inUv;

layout(location = 0) out vec4 outColor;

layout(set = 0, binding = 0) uniform Frame {
    mat4 viewProj;
    vec3 cameraPosition;
    float exposure;
} frame;

layout(set = 1, binding = 0) uniform sampler2D albedoMap;
layout(set = 1, binding = 1) uniform samplerCube skyMap;
layout(set = 1, binding = 2, rgba16f) uniform writeonly image2D debugImage;

const float PI = 3.14159265359;

struct Surface {
    vec3 albedo;
    float roughness;
    float metallic;
};

float distribution(vec3 n, vec3 h, float roughness) {
    float a = roughness * roughness;
    float a2 = a * a;
    float d = max(dot(n, h), 0.0);
    float denominator = d * d * (a2 - 1.0) + 1.0;
    return a2 / (PI * denominator * denominator);
}

vec3 fresnel(float cosTheta, vec3 f0) {
    return f0 + (1.0 - f0) * pow(clamp(1.0 - cosTheta, 0.0, 1.0), 5.0);
}

void main() {
    Surface surface;
    surface.albedo = texture(albedoMap, inUv).rgb;
    surface.roughness = 0.5;
    surface.metallic = 0.0;

    vec3 n = normalize(inNormal);
    vec3 v = normalize(frame.cameraPosition - inPosition);
    vec3 l = normalize(vec3(0.3, 1.0, 0.2));
    vec3 h = normalize(v + l);

    vec3 f0 = mix(vec3(0.04), surface.albedo, surface.metallic);
    vec3 f = fresnel(max(dot(h, v), 0.0), f0);
    float d = distribution(n, h, surface.roughness);
    vec3 ambient = textureLod(skyMap, reflect(-v, n), 4.0).rgb * 0.03;
    vec3 color = ambient + (surface.albedo / PI + f * d) * max(dot(n, l), 0.0);

    if (gl_FragCoord.x < 1.0) {
        imageStore(debugImage, ivec2(gl_FragCoord.xy), vec4(color, 1.0));
    }
    outColor = vec4(vec3(1.0) - exp(-color * frame.exposure), 1.0);
}
