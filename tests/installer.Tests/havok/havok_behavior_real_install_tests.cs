using AssetConverter.Havok;
using AssetConverter.Havok.Behavior;
using SharpBSABA2;
using SharpBSABA2.BA2Util;
using Xunit;

namespace InstallerTests.Havok
{
    /// <summary>
    /// Converts the first-person behavior, character and project files of the Fallout 4 install named by <c>OPENFO4_FO4_PATH</c>,
    /// read straight from its animations archive (no conversion run, nothing written). Explicit: run with <c>-- xUnit.Explicit=only</c>.
    /// </summary>
    public sealed class HavokBehaviorRealInstallTests
    {
        private const string Archive = "Fallout4 - Animations.ba2";
        private const string FirstPersonFolder = @"Meshes\Actors\Character\_1stPerson\";
        private const string SkeletonPath = FirstPersonFolder + @"CharacterAssets\skeleton.hkx";
        private const string PipboyGraphPath = FirstPersonFolder + @"Behaviors\Pipboy.hkx";
        private const string AnimationsFolder = FirstPersonFolder + @"Animations\";

        private static readonly Lazy<Dictionary<string, byte[]>> FirstPersonFiles = new(ReadFirstPersonFiles);

        private static Dictionary<string, byte[]> ReadFirstPersonFiles()
        {
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no Fallout 4 install.");
            var ba2 = new BA2(Path.Combine(game!, "Data", Archive));
            try
            {
                var files = new Dictionary<string, byte[]>(StringComparer.OrdinalIgnoreCase);
                foreach (ArchiveEntry entry in ba2.Files)
                {
                    string path = entry.FullPath.Replace('/', '\\');
                    if (!path.StartsWith(FirstPersonFolder, StringComparison.OrdinalIgnoreCase)
                        || path.StartsWith(AnimationsFolder, StringComparison.OrdinalIgnoreCase)
                        || !path.EndsWith(".hkx", StringComparison.OrdinalIgnoreCase))
                        continue;
                    using var data = entry.GetDataStream();
                    files.Add(path, data.ToArray());
                }
                return files;
            }
            finally
            {
                ba2.Close();
            }
        }

        private static IReadOnlyList<string> BoneNames() =>
            HavokAnimationFileReader.Read(HavokPackfile.Load(FirstPersonFiles.Value[SkeletonPath])).Skeletons[0].BoneNames;

        private static List<(string Path, HavokBehaviorConversion Conversion)> ConvertAll()
        {
            var bones = BoneNames();
            return FirstPersonFiles.Value
                .Where(file => HavokBehaviorConverter.DetectKind(HavokPackfile.Load(file.Value)) is not null)
                .Select(file => (file.Key, HavokBehaviorConverter.Convert(file.Value, file.Key[FirstPersonFolder.Length..].Replace('\\', '/'), bones)))
                .ToList();
        }

        [Fact(Explicit = true)]
        public void EveryFirstPersonBehaviorCharacterAndProjectFile_ConvertsAndSerializes()
        {
            var conversions = ConvertAll();

            Assert.Contains(conversions, c => c.Conversion.Kind == HavokBehaviorFileKind.Project);
            Assert.Contains(conversions, c => c.Conversion.Kind == HavokBehaviorFileKind.Character);
            Assert.Contains(conversions, c => c.Conversion.Kind == HavokBehaviorFileKind.Behavior);
            Assert.All(conversions, c => Assert.NotEmpty(c.Conversion.ToJson()));
        }

        [Fact(Explicit = true)]
        public void ThePipboyGraph_HasNoOpaqueNode()
        {
            var conversion = HavokBehaviorConverter.Convert(FirstPersonFiles.Value[PipboyGraphPath], "Behaviors/Pipboy.hkx", BoneNames());

            var document = Assert.IsType<BehaviorFileDocument>(conversion.Document);
            Assert.All(document.Nodes, node => Assert.NotNull(node.Fields));
            Assert.DoesNotContain(conversion.Warnings, w => w.StartsWith("Unsupported class", StringComparison.Ordinal));
            Assert.Equal("hkbStateMachine", document.Nodes[document.Root].ClassName);
        }

        [Fact(Explicit = true)]
        public void EveryFirstPersonGraph_HasNoOpaqueNode()
        {
            foreach (var (path, conversion) in ConvertAll().Where(c => c.Conversion.Kind == HavokBehaviorFileKind.Behavior))
                Assert.Empty(Assert.IsType<BehaviorFileDocument>(conversion.Document).Nodes.Where(node => node.Fields is null).Select(node => $"{path}: {node.ClassName}"));
        }

        [Fact(Explicit = true)]
        public void EveryGraph_HasDenseNodeIdsBindingsInRangeAndNamedClips()
        {
            foreach (var (path, conversion) in ConvertAll().Where(c => c.Conversion.Kind == HavokBehaviorFileKind.Behavior))
            {
                var document = Assert.IsType<BehaviorFileDocument>(conversion.Document);
                Assert.Equal(Enumerable.Range(0, document.Nodes.Count), document.Nodes.Select(n => n.Id));
                foreach (var binding in document.Nodes.SelectMany(n => n.Bindings))
                {
                    int count = binding.BindingType == "variable" ? document.Variables.Count : document.CharacterProperties.Count;
                    Assert.True(binding.VariableIndex >= 0 && binding.VariableIndex < count, $"{path}: binding '{binding.MemberPath}' index {binding.VariableIndex}");
                }
                Assert.All(document.Nodes.Select(n => n.Fields).OfType<ClipGeneratorFields>(), clip => Assert.False(string.IsNullOrEmpty(clip.AnimationName), path));
            }
        }

        [Fact(Explicit = true)]
        public void TheCharacter_NamesItsBehaviorAndItsPointerPropertiesNameItsBoneWeightArrays()
        {
            var characters = ConvertAll().Where(c => c.Conversion.Kind == HavokBehaviorFileKind.Character).ToList();

            Assert.NotEmpty(characters);
            foreach (var (path, conversion) in characters)
            {
                var character = Assert.IsType<CharacterFileDocument>(conversion.Document);
                Assert.True(FirstPersonFiles.Value.ContainsKey(FirstPersonFolder + character.Behavior), $"{path}: behavior '{character.Behavior}'");
                var arrayIds = character.BoneWeightArrays.Select(a => a.Id).Concat(character.BoneIndexArrays.Select(a => a.Id)).ToHashSet();
                Assert.All(character.Variables.Where(v => v.Type == "pointer" && v.Initial is not null),
                    v => Assert.Contains(Assert.IsType<int>(v.Initial), arrayIds));
                Assert.NotEmpty(character.BoneWeightArrays);
            }
        }

        [Fact(Explicit = true)]
        public void TheProject_NamesCharacterFilesThatExist()
        {
            var projects = ConvertAll().Where(c => c.Conversion.Kind == HavokBehaviorFileKind.Project).ToList();

            Assert.NotEmpty(projects);
            Assert.All(projects, p => Assert.All(Assert.IsType<ProjectFileDocument>(p.Conversion.Document).Characters,
                character => Assert.True(FirstPersonFiles.Value.ContainsKey(FirstPersonFolder + character), $"{p.Path}: character '{character}'")));
        }
    }
}
