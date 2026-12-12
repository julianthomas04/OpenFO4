using AssetConverter.Havok;
using AssetConverter.Havok.Behavior;
using SharpBSABA2;
using SharpBSABA2.BA2Util;
using Xunit;

namespace InstallerTests.Havok
{
    /// <summary>
    /// Confirms the modifier layouts against every behavior graph of the Fallout 4 install named by <c>OPENFO4_FO4_PATH</c>, read
    /// straight from its archives (nothing written). Bones are not needed by these classes, so the graphs convert against an empty
    /// skeleton. Explicit: run with <c>-- xUnit.Explicit=only</c>.
    /// </summary>
    public sealed class HavokBehaviorAllGraphsRealInstallTests
    {
        private static readonly string[] Archives = ["Fallout4 - Animations.ba2", "Fallout4 - Meshes.ba2", "Fallout4 - MeshesExtra.ba2"];

        private static readonly Lazy<List<(string Path, BehaviorFileDocument Document)>> Graphs = new(() => ConvertAll<BehaviorFileDocument>(HavokBehaviorFileKind.Behavior));

        private static readonly Lazy<List<(string Path, ProjectFileDocument Document)>> Projects = new(() => ConvertAll<ProjectFileDocument>(HavokBehaviorFileKind.Project));

        private static List<(string Path, TDocument Document)> ConvertAll<TDocument>(HavokBehaviorFileKind kind)
            where TDocument : IBehaviorDocument
        {
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no Fallout 4 install.");
            var graphs = new List<(string, TDocument)>();
            foreach (string archive in Archives)
            {
                var ba2 = new BA2(Path.Combine(game!, "Data", archive));
                try
                {
                    foreach (ArchiveEntry entry in ba2.Files.Where(e => e.FullPath.EndsWith(".hkx", StringComparison.OrdinalIgnoreCase)))
                    {
                        using var stream = entry.GetDataStream();
                        var pack = HavokPackfile.Load(stream.ToArray());
                        if (HavokBehaviorConverter.DetectKind(pack) != kind) continue;
                        var conversion = HavokBehaviorConverter.Convert(pack, entry.FullPath, [], BehaviorDecoderRegistry.Default);
                        graphs.Add((entry.FullPath, Assert.IsType<TDocument>(conversion.Document)));
                    }
                }
                finally
                {
                    ba2.Close();
                }
            }
            return graphs;
        }

        private static List<(string Path, BehaviorFileDocument Document, BehaviorNode Node)> NodesOf(string className) =>
            Graphs.Value.SelectMany(g => g.Document.Nodes.Where(n => n.ClassName == className).Select(n => (g.Path, g.Document, n))).ToList();

        private static void AssertEventInRange(string where, BehaviorFileDocument document, BehaviorEvent? evt)
        {
            if (evt is null) return;
            Assert.True(evt.Id >= 0 && evt.Id < document.Events.Count, $"{where}: event id {evt.Id}");
        }

        [Fact(Explicit = true)]
        public void EvaluateExpressionModifiers_AreDecodedWithIndicesInRange()
        {
            var nodes = NodesOf("hkbEvaluateExpressionModifier");

            Assert.NotEmpty(nodes);
            foreach (var (path, document, node) in nodes)
            {
                var fields = Assert.IsType<EvaluateExpressionModifierFields>(node.Fields);
                Assert.NotEmpty(fields.Expressions);
                foreach (var data in fields.Expressions)
                {
                    Assert.False(string.IsNullOrWhiteSpace(data.Expression), path);
                    Assert.InRange(data.AssignmentVariableIndex, -1, document.Variables.Count - 1);
                    Assert.InRange(data.AssignmentEventIndex, -1, document.Events.Count - 1);
                }
            }
        }

        [Fact(Explicit = true)]
        public void HkbTimerModifiers_AreDecodedWithAnAlarmTimeUnlessBoundAndAnEventInRange()
        {
            var nodes = NodesOf("hkbTimerModifier");

            Assert.NotEmpty(nodes);
            foreach (var (path, document, node) in nodes)
            {
                var fields = Assert.IsType<HkbTimerModifierFields>(node.Fields);
                bool timeIsBound = node.Bindings.Any(b => b.MemberPath == "alarmTimeSeconds");
                Assert.True(fields.AlarmTimeSeconds > 0f || timeIsBound, $"{path}: alarm time {fields.AlarmTimeSeconds}");
                Assert.NotNull(fields.AlarmEvent);
                AssertEventInRange(path, document, fields.AlarmEvent);
            }
        }

        [Fact(Explicit = true)]
        public void EventOnFalseToTrueModifiers_AreDecodedAndTheirBindingsNameTheDecodedMembers()
        {
            var nodes = NodesOf("BSEventOnFalseToTrueModifier");

            Assert.NotEmpty(nodes);
            string[] members = ["bVariableToTest1", "bVariableToTest2", "bVariableToTest3"];
            foreach (var (path, document, node) in nodes)
            {
                var fields = Assert.IsType<EventOnFalseToTrueModifierFields>(node.Fields);
                (bool Enabled, BehaviorEvent? Event)[] slots =
                    [(fields.BEnableEvent1, fields.EventToSend1), (fields.BEnableEvent2, fields.EventToSend2), (fields.BEnableEvent3, fields.EventToSend3)];
                for (int i = 0; i < slots.Length; i++)
                {
                    AssertEventInRange(path, document, slots[i].Event);
                    Assert.True(!slots[i].Enabled || slots[i].Event is not null, $"{path}: slot {i + 1} enabled without an event");
                }
                Assert.All(node.Bindings, binding => Assert.Contains(binding.MemberPath, members));
                Assert.NotEmpty(node.Bindings);
                foreach (string bound in node.Bindings.Select(b => b.MemberPath))
                    Assert.True(slots[bound[^1] - '1'].Enabled, $"{path}: {bound} is bound but its slot is not enabled");
            }
        }

        [Fact(Explicit = true)]
        public void InterpValueModifiers_AreDecodedAndTheirBindingsNameTheDecodedMembers()
        {
            var nodes = NodesOf("BSInterpValueModifier");

            Assert.NotEmpty(nodes);
            string[] members = ["source", "target", "result", "gain"];
            foreach (var (path, _, node) in nodes)
            {
                var fields = Assert.IsType<InterpValueModifierFields>(node.Fields);
                Assert.True(fields.Gain > 0f && fields.Gain <= 1f || node.Bindings.Any(b => b.MemberPath == "gain"), $"{path}: gain {fields.Gain}");
                Assert.All(node.Bindings, binding => Assert.Contains(binding.MemberPath, members));
            }
            Assert.Contains(nodes.SelectMany(n => n.Node.Bindings), b => b.MemberPath == "source");
            Assert.Contains(nodes.SelectMany(n => n.Node.Bindings), b => b.MemberPath == "target");
            Assert.Contains(nodes.SelectMany(n => n.Node.Bindings), b => b.MemberPath == "result");
        }

        /// <summary>Binding targets that name no JSON field: members that are only written (outputs) or that replace a decoded reference.</summary>
        private static readonly Dictionary<string, string[]> OutputOnlyBindingTargets = new(StringComparer.Ordinal)
        {
            ["hkbStateMachine"] = ["currentStateId", "isActive"],
            ["hkbDampingModifier"] = ["dampedValue"],
            ["hkbGetHandleOnBoneModifier"] = ["handleOut"],
            ["BSAssignVariablesModifier"] = ["floatVariable1", "floatVariable2", "floatVariable3", "floatVariable4", "intVariable1", "intVariable2", "intVariable3", "intVariable4"],
            ["BSBoneSwitchGeneratorBoneData"] = ["spBoneWeight"],
        };

        [Fact(Explicit = true)]
        public void EveryBinding_NamesAFieldOfItsNodeOrIsAnOutputOnlyTarget()
        {
            Assert.NotEmpty(Graphs.Value);
            var unresolved = new SortedSet<string>(StringComparer.Ordinal);
            foreach (var (_, document) in Graphs.Value)
            {
                using var json = System.Text.Json.JsonDocument.Parse(BehaviorJson.Serialize(document));
                foreach (var node in json.RootElement.GetProperty("nodes").EnumerateArray())
                {
                    var bindings = node.GetProperty("bindings");
                    if (node.GetProperty("fields").ValueKind != System.Text.Json.JsonValueKind.Object || bindings.GetArrayLength() == 0) continue;

                    string className = node.GetProperty("class").GetString()!;
                    var fieldNames = node.GetProperty("fields").EnumerateObject().Select(f => f.Name).ToHashSet(StringComparer.Ordinal);
                    var outputs = OutputOnlyBindingTargets.GetValueOrDefault(className, []);
                    foreach (var binding in bindings.EnumerateArray())
                    {
                        string member = binding.GetProperty("memberPath").GetString()!.Split(':', '/')[0];
                        if (!fieldNames.Contains(member) && !outputs.Contains(member))
                            unresolved.Add($"{className}.{member}");
                    }
                }
            }

            Assert.Empty(unresolved);
        }

        [Fact(Explicit = true)]
        public void EveryProject_DefaultsToIgnoringEventsFromTheFromGenerator()
        {
            Assert.NotEmpty(Projects.Value);

            var distribution = Projects.Value.GroupBy(p => p.Document.DefaultEventMode).OrderBy(g => g.Key, StringComparer.Ordinal)
                .ToDictionary(g => g.Key, g => g.Count());

            Assert.Equal(["ignoreFromGenerator"], distribution.Keys);
        }

        [Fact(Explicit = true)]
        public void NoGraph_KeepsAnyOfTheDecodedModifierClassesOpaque()
        {
            string[] decoded = ["hkbEvaluateExpressionModifier", "hkbTimerModifier", "BSEventOnFalseToTrueModifier", "BSInterpValueModifier"];

            Assert.Empty(Graphs.Value.SelectMany(g => g.Document.Nodes.Where(n => n.Fields is null && decoded.Contains(n.ClassName)).Select(n => $"{g.Path}: {n.ClassName}")));
        }
    }
}
