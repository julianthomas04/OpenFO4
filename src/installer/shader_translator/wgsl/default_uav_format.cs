using AssetConverter.ShaderTranslation.Dxbc;

namespace AssetConverter.ShaderTranslation.Wgsl
{
    /// <summary>
    /// Stand-in L1: picks a WGSL storage texel format for a typed UAV whose binding gives none. The real texel format is in the game's
    /// D3D view of the texture, not in the DXBC, so the choice only follows what the shader can see: the scalar kind of the declared
    /// return type and how many channels it reads. It always has 32 bits per channel, so channel width and unorm, snorm or half
    /// quantisation can differ from the game's.
    /// </summary>
    internal static class DefaultUavFormat
    {
        private const int AllChannels = 4;

        public static string Choose(Sm5Program program, string shaderName, int register)
        {
            var declaration = program.Instructions.First(i => i.Opcode == Opcode.DclUavTyped && i.Operands[0].ImmediateIndex0 == register);
            var loaded = LoadedChannels(program, register);
            bool stored = program.Instructions.Any(i => i.Opcode == Opcode.StoreUavTyped && i.Operands[0].ImmediateIndex0 == register);
            int channels = loaded > 0 ? loaded : AllChannels;
            if (loaded > 0 && stored && channels > 1)
                throw new UnmappedResourceException(
                    $"{shaderName}: typed UAV u{register} is read and written with {channels} channels; WGSL only allows read_write storage textures of one 32-bit channel, so its format cannot be guessed and needs a uav_format in its binding.");
            return $"{ChannelPrefix(channels)}{ScalarSuffix(WgslEmitter.ElementKind(declaration.Data[0]))}";
        }

        /// <summary>The number of leading channels the loads of this UAV read, 0 when it is never loaded.</summary>
        private static int LoadedChannels(Sm5Program program, int register)
        {
            int highest = -1;
            foreach (var load in program.Instructions.Where(i => i.Opcode == Opcode.LdUavTyped && i.Operands[2].ImmediateIndex0 == register))
            {
                foreach (int slot in WgslEmitter.Slots(WgslEmitter.DestinationMask(load.Operands[0])))
                    highest = Math.Max(highest, load.Operands[2].SourceComponent(slot));
            }
            return highest + 1;
        }

        private static string ChannelPrefix(int channels) => channels switch
        {
            1 => "r32",
            2 => "rg32",
            _ => "rgba32",
        };

        private static string ScalarSuffix(Kind kind) => kind switch
        {
            Kind.U32 => "uint",
            Kind.I32 => "sint",
            _ => "float",
        };
    }
}
