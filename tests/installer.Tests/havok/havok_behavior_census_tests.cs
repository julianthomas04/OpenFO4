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
        private const string DumpVariable = "OPENFO4_BEHAVIOR_DUMP";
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

            var sections = Sections(text);
            Assert.Equal(["Behaviors/Gun.hkx"], sections.Keys.Where(heading => heading.StartsWith("## ", StringComparison.Ordinal)).Select(h => h[3..]));
            Assert.Contains("- hkbClipGenerator: 2", sections["### Classes"]);
            Assert.Equal(["0: E0", "1: E1"], sections["### Events"]);
            var machine = Assert.Single(sections, section => section.Key.StartsWith("#### Gun (node ", StringComparison.Ordinal)).Value;
            Assert.Equal(["- state 0 Idle", "  - E1 -> 1 Fire", "- state 1 Fire", "- wildcard E0 -> 0 Idle"], machine);
            Assert.Equal(
                ["- IdleClip: Animations\\Pistol\\Idle.hkx [singlePlay] triggers: E1@0.5", "- FireClip: Animations\\Pistol\\Fire.hkx [singlePlay]"],
                sections["### Clip generators"]);
            Assert.Equal(["- hkbMadeUpArray: 1"], sections["### Opaque classes"]);
        }

        /// <summary>The non-blank lines under each markdown heading, keyed by the heading line.</summary>
        private static Dictionary<string, List<string>> Sections(string markdown)
        {
            var sections = new Dictionary<string, List<string>>(StringComparer.Ordinal);
            List<string>? current = null;
            foreach (string line in markdown.Split('\n'))
            {
                if (line.StartsWith('#')) sections[line] = current = [];
                else if (line.Length > 0 && current is not null) current.Add(line);
            }
            return sections;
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

            var graphs = ConvertFirstPersonFiles(game!)
                .Where(f => f.Relative.StartsWith("Behaviors/", StringComparison.Ordinal))
                .Select(f => (f.Name, Assert.IsType<BehaviorFileDocument>(f.Conversion.Document)))
                .ToList();

            File.WriteAllText(output!, BehaviorCensus.Render(graphs));

            Assert.NotEmpty(graphs);
            Assert.True(new FileInfo(output!).Length > 0, $"{output} is empty");
        }

        /// <summary>
        /// Converts every first-person graph, character and project file of the install named by OPENFO4_FO4_PATH (read from its
        /// animations archive) and writes each document as the stage would, under the unit's folder in OPENFO4_BEHAVIOR_DUMP. Explicit:
        /// run with <c>-- xUnit.Explicit=only</c>.
        /// </summary>
        [Fact(Explicit = true)]
        public void FirstPersonGraphs_WriteTheConvertedJsonToTheConfiguredDirectory()
        {
            string? dump = Environment.GetEnvironmentVariable(DumpVariable);
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(dump), $"{DumpVariable} names no directory.");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no Fallout 4 install.");

            var written = new List<string>();
            foreach (var (name, _, conversion) in ConvertFirstPersonFiles(game!))
            {
                string target = Path.Combine(dump!, Path.ChangeExtension(name, null) + SuffixOf(conversion.Kind));
                Directory.CreateDirectory(Path.GetDirectoryName(target)!);
                File.WriteAllText(target, conversion.ToJson());
                written.Add(target);
            }

            Assert.NotEmpty(written);
            Assert.All(written, target => Assert.True(new FileInfo(target).Length > 0, $"{target} is empty"));
        }

        /// <summary>Converts the files the stage converts in each first-person unit, named by unit folder and source path.</summary>
        private static List<(string Name, string Relative, HavokBehaviorConversion Conversion)> ConvertFirstPersonFiles(string game)
        {
            var files = ReadFirstPersonFiles(Path.Combine(game, "Data", Archive));
            var converted = new List<(string, string, HavokBehaviorConversion)>();
            foreach (string unit in FirstPersonUnits)
            {
                var bones = BoneNames(files, unit);
                string label = unit.Replace(@"Meshes\Actors\", "").TrimEnd('\\');
                foreach (var (path, data) in files.Where(f => f.Key.StartsWith(unit, StringComparison.OrdinalIgnoreCase)).OrderBy(f => f.Key, StringComparer.Ordinal))
                {
                    string relative = path[unit.Length..].Replace('\\', '/');
                    if (!IsStageSource(relative)) continue;

                    var pack = HavokPackfile.Load(data);
                    if (HavokBehaviorConverter.DetectKind(pack) is null) continue;
                    converted.Add((label + "/" + relative, relative, HavokBehaviorConverter.Convert(pack, relative, bones, BehaviorDecoderRegistry.Default)));
                }
            }
            return converted;
        }

        /// <summary>The unit's Behaviors and Characters folders and the files beside them, as <see cref="HavokBehaviorUnitConverter"/> enumerates them.</summary>
        private static bool IsStageSource(string relative) =>
            relative.StartsWith(HavokBehaviorUnitConverter.BehaviorsFolder + "/", StringComparison.Ordinal)
            || relative.StartsWith(HavokBehaviorUnitConverter.CharactersFolder + "/", StringComparison.Ordinal)
            || !relative.Contains('/');

        private static string SuffixOf(HavokBehaviorFileKind kind) => kind switch
        {
            HavokBehaviorFileKind.Behavior => HavokBehaviorUnitConverter.BehaviorSuffix,
            HavokBehaviorFileKind.Character => HavokBehaviorUnitConverter.CharacterSuffix,
            HavokBehaviorFileKind.Project => HavokBehaviorUnitConverter.ProjectSuffix,
            _ => throw new ArgumentOutOfRangeException(nameof(kind), kind, null),
        };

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
