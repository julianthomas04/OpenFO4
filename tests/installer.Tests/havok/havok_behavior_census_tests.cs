using AssetConverter.Havok;
using AssetConverter.Havok.Behavior;
using SharpBSABA2;
using SharpBSABA2.BA2Util;
using Xunit;

namespace InstallerTests.Havok
{
    public sealed class HavokBehaviorCensusTests
    {
        private const string Archive = "Fallout4 - Animations.ba2";
        private const string OutputVariable = "OPENFO4_BEHAVIOR_CENSUS";
        private static readonly string[] FirstPersonUnits =
        [
            @"Meshes\Actors\Character\_1stPerson\",
            @"Meshes\Actors\PowerArmor\_1stPerson\",
        ];

        [Fact]
        public void Render_ListsEventsVariablesStateMachinesClipsAndOpaqueClassesOfAGraph()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int idle = b.Clip("IdleClip", "Animations\\Pistol\\Idle.hkx", triggers: [new HkTrigger(0.5f, 1)]);
                int fire = b.Clip("FireClip", "Animations\\Pistol\\Fire.hkx");
                int sm = b.StateMachine("Gun", 0, b.State("Idle", 0, idle, b.TransitionArray(new HkTransition(EventId: 1, ToStateId: 1))), b.State("Fire", 1, fire));
                b.Raw.ObjectPtr(sm + 0xE0, b.TransitionArray(new HkTransition(EventId: 0, ToStateId: 0, Flags: 1 << 11)));
                int blender = b.Node("hkbBlenderGenerator", 0xE0, "Blend");
                int child = b.Raw.NewObject("hkbBlenderGeneratorChild", 0x50);
                b.Raw.ObjectPtr(child + 0x30, sm);
                b.Raw.ObjectPtr(child + 0x38, b.Raw.NewObject("hkbMadeUpArray", 0x20));
                b.Raw.PointerArray(blender + 0xA0, child);
                return blender;
            });

            string text = BehaviorCensus.Render([("Behaviors/Gun.hkx", Assert.IsType<BehaviorFileDocument>(conversion.Document))]);

            Assert.Contains("## Behaviors/Gun.hkx", text, StringComparison.Ordinal);
            Assert.Contains("- hkbClipGenerator: 2", text, StringComparison.Ordinal);
            Assert.Contains("0: E0", text, StringComparison.Ordinal);
            Assert.Contains("#### Gun (node ", text, StringComparison.Ordinal);
            Assert.Contains("- state 0 Idle\n  - E1 -> 1 Fire", text, StringComparison.Ordinal);
            Assert.Contains("- wildcard E0 -> 0 Idle", text, StringComparison.Ordinal);
            Assert.Contains("- IdleClip: Animations\\Pistol\\Idle.hkx [singlePlay] triggers: E1@0.5", text, StringComparison.Ordinal);
            Assert.Contains("### Opaque classes\n\n- hkbMadeUpArray: 1", text, StringComparison.Ordinal);
        }

        /// <summary>
        /// Converts every first-person graph of the install named by OPENFO4_FO4_PATH (read from its animations archive) and writes the
        /// markdown census to the path in OPENFO4_BEHAVIOR_CENSUS. Explicit: run with <c>-- xUnit.Explicit=only</c>.
        /// </summary>
        [Fact(Explicit = true)]
        public void FirstPersonGraphs_WriteTheCensusToTheConfiguredPath()
        {
            string? output = Environment.GetEnvironmentVariable(OutputVariable);
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(output), $"{OutputVariable} names no census file.");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no Fallout 4 install.");

            var files = ReadFirstPersonFiles(Path.Combine(game!, "Data", Archive));
            var graphs = new List<(string, BehaviorFileDocument)>();
            foreach (string unit in FirstPersonUnits)
            {
                var bones = BoneNames(files, unit);
                foreach (var (path, data) in files.Where(f => f.Key.StartsWith(unit + "Behaviors\\", StringComparison.OrdinalIgnoreCase)).OrderBy(f => f.Key, StringComparer.Ordinal))
                {
                    string relative = path[unit.Length..].Replace('\\', '/');
                    var conversion = HavokBehaviorConverter.Convert(data, relative, bones);
                    graphs.Add((unit.Replace(@"Meshes\Actors\", "").TrimEnd('\\') + "/" + relative, Assert.IsType<BehaviorFileDocument>(conversion.Document)));
                }
            }

            File.WriteAllText(output!, BehaviorCensus.Render(graphs));
        }

        private static IReadOnlyList<string> BoneNames(Dictionary<string, byte[]> files, string unit) =>
            HavokAnimationFileReader.Read(HavokPackfile.Load(files[unit + @"CharacterAssets\skeleton.hkx"])).Skeletons[0].BoneNames;

        private static Dictionary<string, byte[]> ReadFirstPersonFiles(string archivePath)
        {
            var ba2 = new BA2(archivePath);
            try
            {
                var files = new Dictionary<string, byte[]>(StringComparer.OrdinalIgnoreCase);
                foreach (ArchiveEntry entry in ba2.Files)
                {
                    string path = entry.FullPath.Replace('/', '\\');
                    if (!FirstPersonUnits.Any(unit => path.StartsWith(unit, StringComparison.OrdinalIgnoreCase))
                        || path.Contains(@"\Animations\", StringComparison.OrdinalIgnoreCase)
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
    }
}
