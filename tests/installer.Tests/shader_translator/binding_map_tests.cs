using AssetConverter.ShaderTranslation;
using AssetConverter.ShaderTranslation.Dxbc;
using AssetConverter.ShaderTranslation.Wgsl;
using InstallerTests.Support;
using Xunit;
using static InstallerTests.ShaderTranslation.WgslTestKit;
using static InstallerTests.Support.Sm5Assembler;

namespace InstallerTests.ShaderTranslation
{
    public class BindingMapTests
    {
        private const uint FloatReturn = 0x5555, UnormReturn = 0x1111, UintReturn = 0x4444, SintReturn = 0x3333;
        private const int Channel0 = 0b0001, Channels01 = 0b0011, Channels012 = 0b0111, Channel3 = 0b1000;

        private static Sm5Assembler TypedUav(uint returnToken) =>
            Compute().Declaration(Opcode.DclThreadGroup, 0, [8u], [8u], [1u])
                .Declaration(Opcode.DclUavTyped, (uint)ResourceDimension.Texture2D, [OperandToken(OperandType.UnorderedAccessView, 1, 0, 0, 0, [0]), 0u], [returnToken])
                .Temps(2);

        private static Sm5Assembler Load(Sm5Assembler asm, int destinationMask, uint[]? uavSwizzle = null) =>
            asm.Instruction(Opcode.LdUavTyped, 0, Temp(1, destinationMask), Reg(0), UavSource(0, uavSwizzle ?? AllComponents));

        private static Sm5Assembler Store(Sm5Assembler asm) =>
            asm.Instruction(Opcode.StoreUavTyped, 0, Uav(0, 0xF), Reg(0), Reg(1));

        private static ResourceBinding SequentialBinding(Sm5Assembler asm) =>
            ShaderBindingMap.Sequential(Sm5Decoder.Decode(asm.Instruction(Opcode.Ret, 0).BuildDxbc()), "cs").UnorderedAccess[0];

        private static ShaderBindingMap ManifestMap(string format)
        {
            var map = new ShaderBindingMap();
            map.UnorderedAccess[0] = new ResourceBinding("cs_u0", 0, 0, UavFormat: format);
            return map;
        }

        [Theory]
        [InlineData(FloatReturn, Channel0, "r32float")]
        [InlineData(UnormReturn, Channel0, "r32float")]
        [InlineData(UintReturn, Channel0, "r32uint")]
        [InlineData(SintReturn, Channel0, "r32sint")]
        [InlineData(UintReturn, Channels01, "rg32uint")]
        [InlineData(FloatReturn, Channels012, "rgba32float")]
        [InlineData(SintReturn, Channel3, "rgba32sint")]
        public void Sequential_LoadedTypedUav_DefaultsFromReturnTypeAndChannelsRead(uint returnToken, int loadMask, string expected)
        {
            var binding = SequentialBinding(Load(TypedUav(returnToken), loadMask));

            Assert.Equal(expected, binding.UavFormat);
            Assert.True(binding.DefaultedUavFormat);
        }

        [Fact]
        public void Sequential_LoadThroughSwizzle_CountsTheChannelOfTheUavNotOfTheDestination()
        {
            var binding = SequentialBinding(Load(TypedUav(FloatReturn), Channel0, Swz(Z, Z, Z, Z)));

            Assert.Equal("rgba32float", binding.UavFormat);
        }

        [Fact]
        public void Sequential_StoreOnlyTypedUav_KeepsAllFourChannels()
        {
            var binding = SequentialBinding(Store(TypedUav(UintReturn)));

            Assert.Equal("rgba32uint", binding.UavFormat);
        }

        [Fact]
        public void Sequential_TypedUavReadAndWrittenWithOneChannel_StaysReadWriteCapable()
        {
            var binding = SequentialBinding(Store(Load(TypedUav(UintReturn), Channel0)));

            Assert.Equal("r32uint", binding.UavFormat);
        }

        [Fact]
        public void Sequential_TypedUavReadAndWrittenWithSeveralChannels_IsRejected()
        {
            var asm = Store(Load(TypedUav(FloatReturn), Channels01));

            var ex = Assert.Throws<UnmappedResourceException>(() => SequentialBinding(asm));

            Assert.Contains("u0", ex.Message);
            Assert.Contains("uav_format", ex.Message);
        }

        [Fact]
        public void Sequential_BufferUav_HasNoFormat()
        {
            var asm = Compute().Declaration(Opcode.DclUavRaw, 0, [OperandToken(OperandType.UnorderedAccessView, 1, 0, 0, 0, [0]), 0u]);

            var binding = SequentialBinding(asm);

            Assert.Null(binding.UavFormat);
            Assert.False(binding.DefaultedUavFormat);
        }

        [Theory]
        [InlineData(FloatReturn, "rgba32float")]
        [InlineData(UintReturn, "rgba32uint")]
        public void Sequential_TypedUavNeverAccessed_KeepsAllFourChannels(uint returnToken, string expected)
        {
            Assert.Equal(expected, SequentialBinding(TypedUav(returnToken)).UavFormat);
        }

        [Fact]
        public void Emit_TypedUavNeverAccessed_DeclaresAWriteTextureInTheDefaultFormat()
        {
            string wgsl = Emit(TypedUav(FloatReturn).Instruction(Opcode.Ret, 0)).Wgsl;

            Assert.Contains("var blob_u0: texture_storage_2d<rgba32float, write>;", wgsl);
        }

        [Fact]
        public void Emit_TypedUavTouchedOnlyByAnAtomic_IsStillRejectedAsNotABuffer()
        {
            var asm = TypedUav(UintReturn).Instruction(Opcode.AtomicIadd, 0, Uav(0, 0xF), Reg(0), Reg(1)).Instruction(Opcode.Ret, 0);

            Assert.Equal("rgba32uint", SequentialBinding(asm).UavFormat);
            var ex = Assert.Throws<WgslUnsupportedException>(() => Emit(asm));
            Assert.Contains("not a raw or structured buffer", ex.Message);
        }

        [Fact]
        public void Emit_WithoutBindingMap_DeclaresTheDefaultFormatAndMarksTheStandIn()
        {
            string wgsl = Emit(Store(Load(TypedUav(UintReturn), Channel0)).Instruction(Opcode.Ret, 0)).Wgsl;

            Assert.Contains("// Stand-in L1: r32uint is a default for blob_u0", wgsl);
            Assert.Contains("var blob_u0: texture_storage_2d<r32uint, read_write>;", wgsl);
        }

        [Fact]
        public void Emit_ManifestFormat_IsUsedAndNotMarkedAsAStandIn()
        {
            var asm = Store(Load(TypedUav(UintReturn), Channel0)).Instruction(Opcode.Ret, 0);

            string wgsl = Emit(asm, ManifestMap("r32sint"), name: "cs").Wgsl;

            Assert.Contains("var cs_u0: texture_storage_2d<r32sint, read_write>;", wgsl);
            Assert.DoesNotContain("Stand-in L1", wgsl);
        }

        [Fact]
        public void Emit_ManifestFormat_AllowsWhatTheDefaultWouldReject()
        {
            var asm = Store(Load(TypedUav(FloatReturn), Channels01)).Instruction(Opcode.Ret, 0);

            Assert.Contains("rgba16float", Emit(asm, ManifestMap("rgba16float"), name: "cs").Wgsl);
        }

        [Fact]
        public void Emit_ManifestWithoutFormat_StillThrows()
        {
            var asm = Store(TypedUav(FloatReturn)).Instruction(Opcode.Ret, 0);
            var map = new ShaderBindingMap();
            map.UnorderedAccess[0] = new ResourceBinding("cs_u0", 0, 0);

            Assert.Throws<UnmappedResourceException>(() => Emit(asm, map, name: "cs"));
        }
    }
}
