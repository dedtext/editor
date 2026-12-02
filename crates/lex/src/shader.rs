//! GLSL, HLSL, the Metal Shading Language and WGSL.

use crate::clike::{Byte, CLike, Pending, Syntax};
use crate::{Carried, Lexer, Token, name_byte};

/// The shading language of a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    Glsl,
    Hlsl,
    Metal,
    Wgsl,
}

/// The coloring that the word just read gives the name after it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum After {
    #[default]
    Nothing,
    /// After a word that declares a type, such as `struct` or `cbuffer`.
    Type,
    /// After WGSL's `fn`.
    Func,
    /// After HLSL's lone `:`.
    Colon,
}

struct Shader {
    dialect: Dialect,
    pending: Pending<After>,
    /// Whether the cursor is inside Metal's `[[ ]]`.
    attribute: bool,
    /// Whether the cursor is inside the `<>` after WGSL's `var` or `ptr`.
    space: bool,
}

impl CLike<'_> for Shader {
    const SYNTAX: Syntax<'static> = Syntax {
        // A line comment may continue and a block comment nests only in WGSL, so [`CLike::extra`] reads both.
        line: b"",
        extra: b"/@[]:<>",
        ..Syntax::C
    };

    fn resume(&mut self, lexer: &mut Lexer<'_>, carried: Carried) -> Option<Carried> {
        match carried {
            Carried::Block { depth, .. } => lexer.shader_comment(self.dialect, 0, depth),
            Carried::LineContinued => Some(lexer.shader_line(0)),
            _ => {
                lexer.c_directive();
                None
            }
        }
    }

    fn extra(&mut self, lexer: &mut Lexer<'_>, b: u8, from: usize) -> Byte {
        let dialect = self.dialect;
        let next = lexer.peek(1);
        match b {
            b'/' if next == Some(b'/') && dialect == Dialect::Wgsl => {
                lexer.color_rest(from, Token::Comment);
            }
            b'/' if next == Some(b'/') => return Byte::Open(lexer.shader_line(from)),
            b'/' if next == Some(b'*') => {
                lexer.at += 2;
                if let Some(left) = lexer.shader_comment(dialect, from, 1) {
                    return Byte::Open(left);
                }
            }
            b'@' if dialect == Dialect::Wgsl && next.is_some_and(name_byte) => {
                lexer.at += 1;
                lexer.word();
                lexer.push(from, Token::Decorator);
            }
            b'[' if dialect == Dialect::Metal && next == Some(b'[') => {
                lexer.at += 2;
                self.attribute = true;
            }
            b']' if self.attribute && next == Some(b']') => {
                lexer.at += 2;
                self.attribute = false;
            }
            // An attribute such as `[unroll]` starts a line.
            b'[' if dialect == Dialect::Hlsl
                && lexer.text[..from].iter().all(|&b| b == b' ' || b == b'\t') =>
            {
                lexer.at += 1;
                let name = lexer.at;
                lexer.word();
                lexer.push(name, Token::Decorator);
            }
            // A `::` scopes a name rather than giving a semantic.
            b':' if dialect == Dialect::Hlsl
                && next != Some(b':')
                && lexer.text.get(from.wrapping_sub(1)) != Some(&b':') =>
            {
                lexer.at += 1;
                self.pending = Pending { after: After::Colon, end: lexer.at };
            }
            b'<' if self.space => lexer.at += 1,
            b'>' if self.space => {
                lexer.at += 1;
                self.space = false;
            }
            _ => return Byte::Shared,
        }
        Byte::Read
    }

    fn name(&mut self, lexer: &mut Lexer<'_>, from: usize) -> Option<Carried> {
        let (dialect, after) = (self.dialect, self.pending.at(lexer, from));
        let word = lexer.word();
        let rest = lexer.text.get(lexer.at..).unwrap_or_default().trim_ascii_start();
        let called = rest.first() == Some(&b'(');
        let token = match word {
            _ if self.attribute => Some(Token::Decorator),
            _ if after == After::Colon && semantic(word) => Some(Token::Decorator),
            _ if after == After::Type && !keyword(dialect, word) => Some(Token::Type),
            _ if after == After::Func => Some(Token::Function),
            _ if self.space && address(word) => Some(Token::Keyword),
            "true" | "false" => Some(Token::Keyword),
            word if keyword(dialect, word) => Some(Token::Keyword),
            word if kind(dialect, word) => Some(Token::Type),
            word if dialect == Dialect::Glsl && word.starts_with("gl_") => Some(Token::Builtin),
            word if called && builtin(dialect, word) => Some(Token::Builtin),
            _ if called => Some(Token::Function),
            _ => None,
        };
        if matches!(word, "var" | "ptr") && dialect == Dialect::Wgsl {
            self.space = rest.first() == Some(&b'<');
        }
        let after = match word {
            "struct" | "class" | "cbuffer" | "tbuffer" | "interface" | "alias" | "typedef"
            | "enum" => After::Type,
            "fn" if dialect == Dialect::Wgsl => After::Func,
            _ => After::Nothing,
        };
        self.pending = Pending { after, end: lexer.at };
        if let Some(token) = token {
            lexer.push(from, token);
        }
        None
    }

    /// Metal separates digits with `'`, though not in a number that starts with a `.`.
    fn number(&mut self, lexer: &mut Lexer<'_>) {
        let metal = self.dialect == Dialect::Metal && lexer.peek(0) != Some(b'.');
        lexer.number(if metal { b"'" } else { b"" });
    }

    /// A `'` opens a char only in Metal, and is plain in the other dialects.
    fn string(&mut self, lexer: &mut Lexer<'_>, from: usize, quote: u8) -> Option<Carried> {
        if quote == b'"' || self.dialect == Dialect::Metal {
            lexer.line_string(from, quote);
        }
        None
    }
}

impl Lexer<'_> {
    pub(crate) fn shader(&mut self, dialect: Dialect, carried: Carried) -> Carried {
        let lexer = Shader { dialect, pending: Pending::default(), attribute: false, space: false };
        self.scan(lexer, carried)
    }

    /// Colors a `//` comment from `from` to the end of the line.
    fn shader_line(&mut self, from: usize) -> Carried {
        let open = self.comment_continues(from);
        if open { Carried::LineContinued } else { Carried::Code }
    }

    /// Reads block comments `depth` deep to their last `*/`.
    fn shader_comment(&mut self, dialect: Dialect, from: usize, depth: u32) -> Option<Carried> {
        let depth = match dialect {
            Dialect::Wgsl => self.nested(from, b"/*", b"*/", depth, Token::Comment),
            _ => u32::from(!self.closes(from, b"*/", Token::Comment)),
        };
        (depth > 0).then_some(Carried::Block { depth, doc: false })
    }
}

/// Whether `word` after HLSL's `:` is a semantic, which is upper case, as in `POSITION`, `TEXCOORD0` or `SV_Target`.
fn semantic(word: &str) -> bool {
    word.starts_with("SV_")
        || word.starts_with(|c: char| c.is_ascii_uppercase())
            && word.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// Whether `word` in the `<>` after WGSL's `var` or `ptr` is an address space or an access mode.
fn address(word: &str) -> bool {
    words! {word; "function" "private" "workgroup" "uniform" "storage" "read" "write" "read_write"}
}

fn keyword(dialect: Dialect, word: &str) -> bool {
    match dialect {
        Dialect::Glsl => words! {word;
            "attribute" "const" "uniform" "varying" "buffer" "shared" "coherent" "volatile" "restrict" "readonly"
            "writeonly" "layout" "centroid" "flat" "smooth" "noperspective" "patch" "sample" "invariant" "precise"
            "break" "continue" "do" "for" "while" "switch" "case" "default" "if" "else" "subroutine" "in" "out" "inout"
            "discard" "return" "lowp" "mediump" "highp" "precision" "struct" "demote" "terminateInvocation"
            "rayPayloadEXT" "rayPayloadInEXT" "hitAttributeEXT" "callableDataEXT" "callableDataInEXT" "shaderRecordEXT"
            "taskPayloadSharedEXT" "perprimitiveEXT"
        },
        Dialect::Hlsl => {
            (words! {word;
                "break" "continue" "discard" "do" "for" "if" "else" "switch" "case" "default" "while" "return" "struct"
                "class" "interface" "namespace" "typedef" "enum" "cbuffer" "tbuffer" "register" "packoffset" "static"
                "const" "uniform" "extern" "volatile" "shared" "groupshared" "inline" "in" "out" "inout" "precise"
                "nointerpolation" "linear" "centroid" "noperspective" "sample" "row_major" "column_major" "snorm"
                "unorm" "export" "template" "typename" "using" "sizeof" "technique" "technique10" "technique11" "pass"
                "compile" "point" "line" "triangle" "lineadj" "triangleadj" "vertices" "primitives" "indices" "payload"
            }) || shaderlab(word)
        }
        // Metal is C++, with its address spaces and the qualifiers of its entry points.
        Dialect::Metal => {
            crate::c::token(word) == Some(Token::Keyword)
                || words! {word;
                    "kernel" "vertex" "fragment" "device" "constant" "thread" "threadgroup" "threadgroup_imageblock"
                    "ray_data" "object_data" "visible" "stitchable" "mesh" "object"
                }
        }
        Dialect::Wgsl => words! {word;
            "alias" "break" "case" "const" "const_assert" "continue" "continuing" "default" "diagnostic" "discard"
            "else" "enable" "fn" "for" "if" "let" "loop" "override" "requires" "return" "struct" "switch" "var" "while"
        },
    }
}

/// Whether `word` is a block or a render state of Unity's ShaderLab.
///
/// Each is capitalized, so it does not collide with a name that HLSL code writes.
fn shaderlab(word: &str) -> bool {
    words! {word;
        "Shader" "Properties" "SubShader" "Pass" "UsePass" "GrabPass" "Tags" "LOD" "Fallback" "FallBack" "CustomEditor"
        "Category" "CGPROGRAM" "CGINCLUDE" "ENDCG" "HLSLPROGRAM" "HLSLINCLUDE" "ENDHLSL" "Cull" "ZWrite" "ZTest" "ZClip"
        "Blend" "BlendOp" "ColorMask" "AlphaToMask" "Stencil"
    }
}

/// Whether `word` is a built-in type of `dialect`, such as `vec3`, `float4x4`, `texture2d` or `vec4f`.
#[rustfmt::skip]
fn kind(dialect: Dialect, word: &str) -> bool {
    match dialect {
        Dialect::Glsl => {
            (words! {word;
                "void" "bool" "int" "uint" "float" "double" "atomic_uint" "sampler" "samplerShadow"
                "accelerationStructureEXT" "rayQueryEXT"
            }) || shaped(word.strip_prefix(['b', 'i', 'u', 'd']).unwrap_or(word), &["vec"], false)
                || shaped(word.strip_prefix('d').unwrap_or(word), &["mat"], true)
                || opaque(word.strip_prefix(['i', 'u']).unwrap_or(word))
        }
        Dialect::Hlsl => {
            (words! {word;
                "void" "string" "vector" "matrix" "sampler" "sampler1D" "sampler2D" "sampler3D" "samplerCUBE" "texture"
                "Buffer" "RWBuffer" "ByteAddressBuffer" "RWByteAddressBuffer" "StructuredBuffer" "RWStructuredBuffer"
                "AppendStructuredBuffer" "ConsumeStructuredBuffer" "ConstantBuffer" "SamplerState"
                "SamplerComparisonState" "RaytracingAccelerationStructure" "RayDesc" "RayQuery"
                "BuiltInTriangleIntersectionAttributes" "InputPatch" "OutputPatch" "PointStream" "LineStream"
                "TriangleStream"
            }) || shaped(
                word,
                &[
                    "bool", "int", "uint", "dword", "half", "float", "double", "min16float",
                    "min10float", "min16int", "min12int", "min16uint", "int16_t", "uint16_t",
                    "int32_t", "uint32_t", "int64_t", "uint64_t", "float16_t", "float32_t",
                    "float64_t",
                ],
                true,
            ) || ["Texture", "RWTexture", "RasterizerOrderedTexture", "FeedbackTexture"]
                .iter()
                .any(|prefix| word.strip_prefix(prefix).is_some_and(|rest| rest.starts_with(['1', '2', '3', 'C'])))
        }
        Dialect::Metal => {
            crate::c::token(word) == Some(Token::Type)
                || words! {word;
                    "uchar" "ushort" "ulong" "half" "bfloat" "sampler" "array" "vec" "matrix" "atomic_int" "atomic_uint"
                    "atomic_bool" "atomic_float" "texture_buffer" "acceleration_structure"
                    "primitive_acceleration_structure" "instance_acceleration_structure" "intersection_function_table"
                    "visible_function_table" "imageblock"
                }
                || shaped(
                    word.strip_prefix("packed_").unwrap_or(word),
                    &["bool", "char", "uchar", "short", "ushort", "int", "uint", "long", "ulong", "half", "float", "bfloat"],
                    true,
                )
                || ["texture1d", "texture2d", "texture3d", "texturecube", "depth2d", "depthcube"]
                    .iter()
                    .any(|prefix| word.starts_with(prefix))
        }
        Dialect::Wgsl => {
            (words! {word;
                "bool" "f16" "f32" "i32" "u32" "array" "atomic" "ptr" "sampler" "sampler_comparison"
            }) || [word, word.strip_suffix(['f', 'h', 'i', 'u']).unwrap_or(word)]
                .iter()
                .any(|stem| shaped(stem, &["vec"], false) || shaped(stem, &["mat"], true))
                || word.starts_with("texture_")
        }
    }
}

/// Whether `word` is one of `bases` with an optional size.
///
/// A vector of GLSL or WGSL always has a size, so a base of `vec` must have one.
fn shaped(word: &str, bases: &[&str], matrix: bool) -> bool {
    let size = |b: &u8| (b'1'..=b'4').contains(b);
    bases.iter().any(|base| match word.strip_prefix(base).map(str::as_bytes) {
        Some([]) => *base != "vec" && *base != "mat",
        Some([n]) => size(n) && (*base != "mat" || *n != b'1'),
        Some([n, b'x', m]) => matrix && size(n) && size(m),
        _ => false,
    })
}

/// Whether `word` is an opaque GLSL type such as `sampler2DShadow`, `image3D` or `subpassInputMS`.
fn opaque(word: &str) -> bool {
    ["sampler", "image", "texture", "subpassInput"].iter().any(|prefix| {
        word.strip_prefix(prefix).is_some_and(|rest| {
            rest.starts_with(|c: char| c.is_ascii_digit() || c.is_ascii_uppercase())
        })
    })
}

/// Whether `word` called is a built-in function of `dialect`, such as `normalize`, `saturate` or `texture`.
fn builtin(dialect: Dialect, word: &str) -> bool {
    let math = words! {word;
        "abs" "acos" "acosh" "all" "any" "asin" "asinh" "atan" "atan2" "atanh" "ceil" "clamp" "cos" "cosh" "cross"
        "degrees" "determinant" "distance" "dot" "exp" "exp2" "faceforward" "floor" "fma" "fract" "frexp" "ldexp"
        "length" "log" "log2" "max" "min" "mix" "modf" "normalize" "pow" "radians" "reflect" "refract" "round" "rsqrt"
        "saturate" "sign" "sin" "sinh" "smoothstep" "sqrt" "step" "tan" "tanh" "transpose" "trunc"
    };
    math || match dialect {
        Dialect::Glsl => words! {word;
            "inversesqrt" "mod" "roundEven" "isnan" "isinf" "inverse" "outerProduct" "matrixCompMult" "lessThan"
            "lessThanEqual" "greaterThan" "greaterThanEqual" "equal" "notEqual" "not" "texture" "textureLod"
            "textureProj" "textureGrad" "textureOffset" "textureLodOffset" "texelFetch" "texelFetchOffset" "textureSize"
            "textureQueryLod" "textureQueryLevels" "textureGather" "textureGatherOffset" "imageLoad" "imageStore"
            "imageSize" "imageAtomicAdd" "atomicAdd" "atomicMin" "atomicMax" "atomicAnd" "atomicOr" "atomicXor"
            "atomicExchange" "atomicCompSwap" "atomicCounter" "atomicCounterIncrement" "dFdx" "dFdy" "fwidth" "barrier"
            "memoryBarrier" "memoryBarrierShared" "groupMemoryBarrier" "EmitVertex" "EndPrimitive" "floatBitsToInt"
            "floatBitsToUint" "intBitsToFloat" "uintBitsToFloat" "packUnorm4x8" "unpackUnorm4x8" "packHalf2x16"
            "unpackHalf2x16" "bitfieldExtract" "bitfieldInsert" "bitCount" "findLSB" "findMSB" "traceRayEXT"
            "executeCallableEXT" "reportIntersectionEXT" "SetMeshOutputsEXT" "EmitMeshTasksEXT"
        },
        Dialect::Hlsl => words! {word;
            "lerp" "frac" "fmod" "mul" "rcp" "ddx" "ddy" "ddx_fine" "ddy_fine" "fwidth" "clip" "isnan" "isinf"
            "isfinite" "asfloat" "asint" "asuint" "asdouble" "f16tof32" "f32tof16" "countbits" "firstbithigh"
            "firstbitlow" "reversebits" "mad" "sincos" "log10" "noise" "lit" "dst" "tex2D" "tex2Dlod" "tex2Dbias"
            "tex2Dgrad" "tex2Dproj" "tex3D" "texCUBE" "texCUBElod" "GroupMemoryBarrier"
            "GroupMemoryBarrierWithGroupSync" "DeviceMemoryBarrier" "DeviceMemoryBarrierWithGroupSync"
            "AllMemoryBarrier" "AllMemoryBarrierWithGroupSync" "InterlockedAdd" "InterlockedMin" "InterlockedMax"
            "InterlockedAnd" "InterlockedOr" "InterlockedXor" "InterlockedExchange" "InterlockedCompareExchange"
            "WaveActiveSum" "WaveActiveMax" "WaveActiveMin" "WaveReadLaneFirst" "WaveGetLaneIndex" "WaveIsFirstLane"
            "TraceRay" "ReportHit" "CallShader" "DispatchRaysIndex" "DispatchRaysDimensions" "SetMeshOutputCounts"
            "DispatchMesh" "NonUniformResourceIndex"
        },
        Dialect::Metal => words! {word;
            "mix" "fmod" "fmin" "fmax" "fabs" "precise" "fast" "dfdx" "dfdy" "fwidth" "discard_fragment" "isnan" "isinf"
            "select" "as_type" "threadgroup_barrier" "simdgroup_barrier" "atomic_load_explicit" "atomic_store_explicit"
            "atomic_fetch_add_explicit" "atomic_fetch_sub_explicit" "atomic_fetch_min_explicit"
            "atomic_fetch_max_explicit" "atomic_exchange_explicit" "simd_sum" "simd_max" "simd_min" "simd_broadcast"
            "simd_shuffle" "pack_float_to_unorm4x8" "unpack_unorm4x8_to_float"
        },
        Dialect::Wgsl => words! {word;
            "arrayLength" "bitcast" "countLeadingZeros" "countOneBits" "countTrailingZeros" "dpdx" "dpdxCoarse"
            "dpdxFine" "dpdy" "dpdyCoarse" "dpdyFine" "fwidth" "extractBits" "insertBits" "firstLeadingBit"
            "firstTrailingBit" "inverseSqrt" "quantizeToF16" "reverseBits" "select" "textureDimensions" "textureGather"
            "textureGatherCompare" "textureLoad" "textureNumLayers" "textureNumLevels" "textureNumSamples"
            "textureSample" "textureSampleBias" "textureSampleCompare" "textureSampleCompareLevel" "textureSampleGrad"
            "textureSampleLevel" "textureSampleBaseClampToEdge" "textureStore" "atomicLoad" "atomicStore" "atomicAdd"
            "atomicSub" "atomicMax" "atomicMin" "atomicAnd" "atomicOr" "atomicXor" "atomicExchange"
            "atomicCompareExchangeWeak" "pack4x8snorm" "pack4x8unorm" "pack2x16float" "unpack4x8snorm" "unpack4x8unorm"
            "unpack2x16float" "storageBarrier" "workgroupBarrier" "textureBarrier" "workgroupUniformLoad"
        },
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::cases;

    cases! {
        #![lang(Hlsl)]

        #[lang(Glsl)]
        fn glsl_colors_its_qualifiers_types_builtins_and_called_names() {
            "layout(location = 0) out vec4 fragColor;" => [
                Keyword("layout"), Number("0"), Keyword("out"), Type("vec4"),
            ],
            "uniform sampler2DShadow shadow; uniform usampler3D ids; dmat4x3 m;" => [
                Keyword("uniform"), Type("sampler2DShadow"), Keyword("uniform"), Type("usampler3D"), Type("dmat4x3"),
            ],
            "gl_Position = proj * vec4(normalize(n), 1.0) + shade(x);" => [
                Builtin("gl_Position"), Type("vec4"), Builtin("normalize"), Number("1.0"), Function("shade"),
            ],
            "vector vec vec5 mat1" => [],
        }

        #[lang(Glsl)]
        fn a_directive_is_a_keyword_and_its_header_a_string() {
            "#version 450 core" => [Keyword("#version"), Number("450")],
            #[lang(Hlsl)] r#"  #include "common.hlsli""# => [Keyword("#include"), String(r#""common.hlsli""#)],
            #[lang(Metal)] "#include <metal_stdlib>" => [Keyword("#include"), String("<metal_stdlib>")],
            #[lang(Wgsl)] "#import bevy_pbr::forward_io" => [Keyword("#import")],
        }

        fn hlsl_colors_semantics_registers_and_attributes() {
            "float4 main(float2 uv : TEXCOORD0) : SV_Target" => [
                Type("float4"), Function("main"), Type("float2"), Decorator("TEXCOORD0"), Decorator("SV_Target"),
            ],
            "Texture2D<float4> albedo : register(t0);" => [Type("Texture2D"), Type("float4"), Keyword("register")],
            "[numthreads(8, 8, 1)]" => [Decorator("numthreads"), Number("8"), Number("8"), Number("1")],
            "x = a ? b : c;" => [],
            "float a[4];" => [Type("float"), Number("4")],
            "cbuffer Frame : register(b0) { float4x4 viewProj; min16float h; }" => [
                Keyword("cbuffer"), Type("Frame"), Keyword("register"), Type("float4x4"), Type("min16float"),
            ],
            "return saturate(lerp(a, b, t)) * mul(m, v);" => [
                Keyword("return"), Builtin("saturate"), Builtin("lerp"), Builtin("mul"),
            ],
        }

        #[lang(Metal)]
        fn metal_colors_its_address_spaces_attributes_and_vectors() {
            "vertex VertexOut vertex_main(const device packed_float3* p [[buffer(0)]], uint id [[vertex_id]])" => [
                Keyword("vertex"), Function("vertex_main"), Keyword("const"), Keyword("device"), Type("packed_float3"),
                Decorator("buffer"), Number("0"), Type("uint"), Decorator("vertex_id"),
            ],
            "texture2d<half, access::read> t; float4x4 m; half3 c = 1'000;" => [
                Type("texture2d"), Type("half"), Type("float4x4"), Type("half3"), Number("1'000"),
            ],
            "auto a = b[c[0]];" => [Type("auto"), Number("0")],
        }

        #[lang(Wgsl)]
        fn wgsl_colors_attributes_address_spaces_and_typed_vectors() {
            "@group(0) @binding(1) var<storage, read_write> data: array<f32>;" => [
                Decorator("@group"), Number("0"), Decorator("@binding"), Number("1"), Keyword("var"),
                Keyword("storage"), Keyword("read_write"), Type("array"), Type("f32"),
            ],
            "@fragment fn fs_main(in: VertexOutput) -> @location(0) vec4f {" => [
                Decorator("@fragment"), Keyword("fn"), Function("fs_main"), Decorator("@location"), Number("0"),
                Type("vec4f"),
            ],
            "let c = textureSample(t, s, uv) * mat3x3<f32>(); let storage = 1u;" => [
                Keyword("let"), Builtin("textureSample"), Type("mat3x3"), Type("f32"), Keyword("let"), Number("1u"),
            ],
            "struct Light { color: vec3<f32>, }" => [Keyword("struct"), Type("Light"), Type("vec3"), Type("f32")],
        }

        #[lang(Glsl)]
        fn numbers_keep_their_suffixes_and_exponents() {
            "1.0 2.5e-3 .5 0x1Fu 3lf" => [
                Number("1.0"), Number("2.5e-3"), Number(".5"), Number("0x1Fu"), Number("3lf"),
            ],
            #[lang(Wgsl)] "1.0h 2i 0x1p4f true" => [Number("1.0h"), Number("2i"), Number("0x1p4f"), Keyword("true")],
        }

        #[lang(Wgsl)]
        fn only_a_wgsl_block_comment_nests() {
            "/* a /* b */ c" => ([Comment("/* a /* b */ c")], Block { depth: 1, doc: false }),
            "d */ fn" => [Comment("d */"), Keyword("fn")],
            #[lang(Glsl)] "/* a /* b */ float" => [Comment("/* a /* b */"), Type("float")],
        }

        fn a_backslash_continues_a_line_comment_except_in_wgsl() {
            r"int a; // one \" => ([Type("int"), Comment(r"// one \")], LineContinued),
            "two" => [Comment("two")],
            #[lang(Wgsl)] r"// one \" => [Comment(r"// one \")],
        }

        fn hlsl_colors_the_blocks_and_property_attributes_of_a_unity_shaderlab_file() {
            r#"Shader "Custom/Lit" {"# => [Keyword("Shader"), String(r#""Custom/Lit""#)],
            r#"    [HDR] _Color ("Color", Color) = (1, 1, 1, 1)"# => [
                Decorator("HDR"), Function("_Color"), String(r#""Color""#), Number("1"), Number("1"), Number("1"),
                Number("1"),
            ],
            r#"Tags { "RenderType" = "Opaque" } LOD 100"# => [
                Keyword("Tags"), String(r#""RenderType""#), String(r#""Opaque""#), Keyword("LOD"), Number("100"),
            ],
            "Cull Off ZWrite On" => [Keyword("Cull"), Keyword("ZWrite")],
            "HLSLPROGRAM" => [Keyword("HLSLPROGRAM")],
            "#pragma vertex vert" => [Keyword("#pragma")],
        }
    }
}
