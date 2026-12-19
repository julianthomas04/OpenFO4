using AssetConverter.ShaderTranslation.Dxbc;
using AssetConverter.ShaderTranslation.Wgsl;
using InstallerTests.Support;
using Xunit;
using static InstallerTests.ShaderTranslation.WgslTestKit;
using static InstallerTests.Support.Sm5Assembler;

namespace InstallerTests.ShaderTranslation
{
    /// <summary>
    /// Full-text expectations of manifest-bound translations. They were captured from the translator before the stand-ins (L1, L2)
    /// existed, so they pin that a shader with every binding supplied is emitted exactly as it was.
    /// </summary>
    public class WgslGoldenTests
    {
        internal static Sm5Assembler ComputeShader() =>
            Compute().Declaration(Opcode.DclThreadGroup, 0, [8u], [8u], [1u])
                .Declaration(Opcode.DclUavTyped, (uint)ResourceDimension.Texture2D, [OperandToken(OperandType.UnorderedAccessView, 1, 0, 0, 0, [0]), 0u], [0x5555u])
                .Temps(2)
                .Instruction(Opcode.LdUavTyped, 0, Temp(1, 0b0001), Reg(0), UavSource(0, AllComponents))
                .Instruction(Opcode.Add, 0, Temp(1, 0b0001), Reg(1, Swz(X, X, X, X)), Imm(1f, 1f, 1f, 1f))
                .Instruction(Opcode.StoreUavTyped, 0, Uav(0, 0xF), Reg(0), Reg(1))
                .Instruction(Opcode.Ret, 0);

        internal static ShaderBindingMap ComputeBindings()
        {
            var map = new ShaderBindingMap();
            map.UnorderedAccess[0] = new ResourceBinding("gold_cs_u0", 0, 0, UavFormat: "r32float");
            return map;
        }

        internal static Sm5Assembler PixelShader() =>
            Pixel().ConstantBufferDeclaration(0, 2).SamplerDeclaration(0).ResourceDeclaration(0, ResourceDimension.Texture2D)
                .InputDeclaration(0, 0b0011, Opcode.DclInputPs, 1).OutputDeclaration(0, 0xF).Temps(1)
                .Instruction(Opcode.Sample, 0, Temp(0), Src(OperandType.Input, 0, Swz(X, Y, X, X)), Resource(0, AllComponents), Sampler(0))
                .Instruction(Opcode.Mul, 0, Dst(OperandType.Output, 0, 0xF), Reg(0), ConstantBuffer(0, 1, AllComponents))
                .Instruction(Opcode.Ret, 0);

        internal static ShaderBindingMap PixelBindings()
        {
            var map = new ShaderBindingMap();
            map.ConstantBuffers[0] = new ResourceBinding("gold_ps_cb0", 0, 0);
            map.Samplers[0] = new ResourceBinding("gold_ps_s0", 0, 1);
            map.Resources[0] = new ResourceBinding("gold_ps_t0", 0, 2);
            return map;
        }

        private const string ExpectedCompute =
            """
            struct gold_cs_in {
                unused: u32,
            }
            struct gold_cs_out {
                unused: u32,
            }
            const gold_cs_workgroup_size_x: u32 = 8u;
            const gold_cs_workgroup_size_y: u32 = 8u;
            const gold_cs_workgroup_size_z: u32 = 1u;
            @group(0) @binding(0) var gold_cs_u0: texture_storage_2d<r32float, read_write>;
            fn gold_cs(i: gold_cs_in) -> gold_cs_out {
                var o: gold_cs_out;
                var r0: vec4<f32>;
                var r1: vec4<f32>;
                let tmp0 = textureLoad(gold_cs_u0, bitcast<vec2<u32>>(r0.xy));
                r1.x = tmp0.x;
                r1.x = (r1.x + 1.0);
                textureStore(gold_cs_u0, bitcast<vec2<u32>>(r0.xy), r1.xyzw);
                return o;
            }
            """ + "\n";

        private const string ExpectedPixel =
            """
            struct gold_ps_in {
                v0: vec4<f32>, // mask=0x3
            }
            struct gold_ps_out {
                o0: vec4<f32>, // mask=0xf
            }
            @group(0) @binding(0) var<uniform> gold_ps_cb0: array<vec4<f32>, 2>;
            @group(0) @binding(1) var gold_ps_s0: sampler;
            @group(0) @binding(2) var gold_ps_t0: texture_2d<f32>;
            fn gold_ps(i: gold_ps_in) -> gold_ps_out {
                var o: gold_ps_out;
                var r0: vec4<f32>;
                let tmp0 = textureSample(gold_ps_t0, gold_ps_s0, i.v0.xy);
                r0 = tmp0.xyzw;
                o.o0 = (r0.xyzw * gold_ps_cb0[1].xyzw);
                return o;
            }
            """ + "\n";

        /// <summary>The emitter ends every line with <c>\n</c>; a checkout with <c>core.autocrlf</c> turns the lines of the literals into <c>\r\n</c>.</summary>
        private static string WithEmitterLineEndings(string expected) => expected.ReplaceLineEndings("\n");

        [Fact]
        public void Emit_ManifestBoundComputeShader_MatchesTheCapturedTranslation()
        {
            Assert.Equal(WithEmitterLineEndings(ExpectedCompute), Emit(ComputeShader(), ComputeBindings(), name: "gold_cs").Wgsl);
        }

        [Fact]
        public void Emit_ManifestBoundPixelShader_MatchesTheCapturedTranslation()
        {
            Assert.Equal(WithEmitterLineEndings(ExpectedPixel), Emit(PixelShader(), PixelBindings(), name: "gold_ps").Wgsl);
        }
    }
}
