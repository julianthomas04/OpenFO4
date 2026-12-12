using AssetConverter.Havok;
using AssetConverter.Havok.Behavior;
using Xunit;

namespace InstallerTests.Havok
{
    // One test per decoder of the classes the first-person graphs add: references, swap points, bone switches, tagging, pose refinement.
    public class HavokBehaviorFirstPersonDecoderTests
    {
        [Fact]
        public void BehaviorReferenceGenerator_KeepsTheRawBehaviorFileName()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int reference = b.Node("hkbBehaviorReferenceGenerator", 0xA0, "Gun_BFR");
                b.Raw.StringField(reference + 0x88, "Behaviors\\GunBehavior.hkx");
                return reference;
            });

            Assert.Equal(
                new BehaviorReferenceGeneratorFields("Behaviors\\GunBehavior.hkx"),
                HkbConvert.Fields<BehaviorReferenceGeneratorFields>(conversion.Document, "hkbBehaviorReferenceGenerator"));
            Assert.Empty(conversion.Warnings);
        }

        [Fact]
        public void ReferencePoseGenerator_IsDecodedWithoutFieldsAndRaisesNoOpaqueWarning()
        {
            var conversion = HkbConvert.WithRoot(b => b.Node("hkbReferencePoseGenerator", 0x90, "Pose"));

            var node = HkbConvert.Node(conversion.Document, "hkbReferencePoseGenerator");
            Assert.IsType<ReferencePoseGeneratorFields>(node.Fields);
            Assert.Equal("Pose", node.Name);
            Assert.Empty(conversion.Warnings);
        }

        [Fact]
        public void BehaviorGraphSwapGenerator_IsAMemberlessSwapPoint()
        {
            var conversion = HkbConvert.WithRoot(b => b.Node("BSBehaviorGraphSwapGenerator", 0xA0, "Swap"));

            Assert.IsType<BehaviorGraphSwapGeneratorFields>(HkbConvert.Node(conversion.Document, "BSBehaviorGraphSwapGenerator").Fields);
            Assert.Empty(conversion.Warnings);
        }

        [Fact]
        public void BehaviorGraphSwapGenerator_DataInItsMemberBytes_IsReported()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int swap = b.Node("BSBehaviorGraphSwapGenerator", 0xA0, "Swap");
                b.Raw.U8(swap + 0x90, 1);
                return swap;
            });

            Assert.Single(conversion.Warnings, w => w.Contains("BSBehaviorGraphSwapGenerator", StringComparison.Ordinal));
        }

        [Fact]
        public void BoneSwitchGenerator_ReadsTheDefaultGeneratorAndEachBoneDataWithItsWeightsAndBinding()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int bone = b.Node("BSBoneSwitchGenerator", 0xB0, "Switch");
                b.Raw.ObjectPtr(bone + 0x90, b.Clip("Default", "Animations\\Default.hkx"));
                int data = b.Raw.NewObject("BSBoneSwitchGeneratorBoneData", 0x40);
                b.Raw.ObjectPtr(data + 0x30, b.Clip("Left", "Animations\\Left.hkx"));
                b.Raw.ObjectPtr(data + 0x38, b.BoneWeights(0f, 1f, 0.5f));
                b.Bindings(data, new HkBinding("spBoneWeight", 0, Type: 1));
                b.Raw.PointerArray(bone + 0x98, data);
                return bone;
            });

            var bone = HkbConvert.Fields<BoneSwitchGeneratorFields>(conversion.Document, "BSBoneSwitchGenerator");
            Assert.Equal("Default", HkbConvert.NodeById(conversion.Document, bone.DefaultGenerator).Name);
            var dataNode = HkbConvert.NodeById(conversion.Document, Assert.Single(bone.Children));
            var data = Assert.IsType<BoneSwitchGeneratorBoneDataFields>(dataNode.Fields);
            Assert.Equal("Left", HkbConvert.NodeById(conversion.Document, data.Generator).Name);
            var weights = Assert.IsType<BoneWeightArrayFields>(HkbConvert.NodeById(conversion.Document, data.BoneWeights).Fields);
            Assert.Equal(1f, weights.BoneWeights["Spine"]);
            Assert.Equal([new BehaviorBinding("spBoneWeight", 0, -1, "characterProperty")], dataNode.Bindings);
            Assert.Null(dataNode.Name);
            Assert.Empty(conversion.Warnings);
        }

        [Fact]
        public void BoneSwitchGenerator_DataBeforeTheDefaultGenerator_IsReported()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int bone = b.Node("BSBoneSwitchGenerator", 0xB0, "Switch");
                b.Raw.U8(bone + 0x88, 1);
                return bone;
            });

            Assert.Single(conversion.Warnings, w => w.Contains("BSBoneSwitchGenerator", StringComparison.Ordinal));
        }

        [Fact]
        public void StateTaggingGenerator_ReadsTheWrappedGeneratorStateAndPriority()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int tagging = b.Node("BSiStateTaggingGenerator", 0xA0, "Tag");
                b.Raw.ObjectPtr(tagging + 0x90, b.Clip("Clip", "Animations\\A.hkx"));
                b.Raw.I32(tagging + 0x98, 4);
                b.Raw.I32(tagging + 0x9C, 2);
                b.Bindings(tagging, new HkBinding("iStateToSetAs", 0));
                return tagging;
            });

            var node = HkbConvert.Node(conversion.Document, "BSiStateTaggingGenerator");
            var tagging = Assert.IsType<StateTaggingGeneratorFields>(node.Fields);
            Assert.Equal((4, 2), (tagging.IStateToSetAs, tagging.IPriorityToSetAs));
            Assert.Equal("Clip", HkbConvert.NodeById(conversion.Document, tagging.DefaultGenerator).Name);
            Assert.Equal("iStateToSetAs", Assert.Single(node.Bindings).MemberPath);
        }

        [Fact]
        public void GamebryoSequenceGenerator_ReadsSequenceNameBlendModeAndTheBindableMembers()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int sequence = b.Node("BGSGamebryoSequenceGenerator", 0xC0, "Sequence");
                b.Raw.StringField(sequence + 0x88, "Open");
                b.Raw.I32(sequence + 0x90, 2);
                b.Raw.F32(sequence + 0x94, 0.75f);
                b.Raw.U8(sequence + 0x98, 1);
                return sequence;
            });

            Assert.Equal(
                new GamebryoSequenceGeneratorFields("Open", 2, 0.75f, true),
                HkbConvert.Fields<GamebryoSequenceGeneratorFields>(conversion.Document, "BGSGamebryoSequenceGenerator"));
        }

        [Fact]
        public void GamebryoSequenceGenerator_SerializesTheBindableMembersUnderTheirHavokNames()
        {
            var conversion = HkbConvert.WithRoot(b => b.Node("BGSGamebryoSequenceGenerator", 0xC0, "Sequence"));

            using var json = System.Text.Json.JsonDocument.Parse(BehaviorJson.Serialize(conversion.Document));
            var node = json.RootElement.GetProperty("nodes").EnumerateArray()
                .Single(candidate => candidate.GetProperty("class").GetString() == "BGSGamebryoSequenceGenerator");
            var names = node.GetProperty("fields").EnumerateObject().Select(property => property.Name);

            Assert.Equal(["sequenceName", "blendModeFunction", "fPercent", "fTimePercent"], names);
        }

        [Fact]
        public void DampingModifier_ReadsTheControllerGainsFlagsAndRawInputs()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("hkbDampingModifier", 0xC0, "Damp");
                b.Raw.F32(modifier + 0x58, 0.1f);
                b.Raw.F32(modifier + 0x5C, 0.005f);
                b.Raw.F32(modifier + 0x60, -0.01f);
                b.Raw.U8(modifier + 0x64, 1);
                b.Raw.F32(modifier + 0x68, 2f);
                b.Raw.F32(modifier + 0x74, 3f);
                b.Bindings(modifier, new HkBinding("rawValue", 0), new HkBinding("dampedValue", 1));
                return modifier;
            });

            var node = HkbConvert.Node(conversion.Document, "hkbDampingModifier");
            var damping = Assert.IsType<DampingModifierFields>(node.Fields);
            Assert.Equal((true, 0.1f, 0.005f, -0.01f), (damping.Enable, damping.KP, damping.KI, damping.KD));
            Assert.Equal((true, false, 2f), (damping.EnableScalarDamping, damping.EnableVectorDamping, damping.RawValue));
            Assert.Equal([0f, 3f, 0f, 0f], damping.RawVector);
            Assert.Equal(["rawValue", "dampedValue"], node.Bindings.Select(binding => binding.MemberPath));
        }

        [Fact]
        public void DampingModifier_SerializesTheGainsUnderTheirHavokMemberNames()
        {
            var conversion = HkbConvert.WithRoot(b => b.Modifier("hkbDampingModifier", 0xC0, "Damp"));

            using var json = System.Text.Json.JsonDocument.Parse(BehaviorJson.Serialize(conversion.Document));
            var node = json.RootElement.GetProperty("nodes").EnumerateArray()
                .Single(candidate => candidate.GetProperty("class").GetString() == "hkbDampingModifier");
            var names = node.GetProperty("fields").EnumerateObject().Select(property => property.Name);

            Assert.Equal(
                ["enable", "kP", "kI", "kD", "enableScalarDamping", "enableVectorDamping", "rawValue", "rawVector"], names);
        }

        [Fact]
        public void JigglerModifier_ReadsItsGroupsWithBoneIndicesMappedToNames()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("hkbJigglerModifier", 0xA0, "Jiggler");
                b.Raw.I8(modifier + 0x68, 1);
                int group = b.Raw.NewObject("hkbJigglerGroup", 0x60);
                b.Raw.ObjectPtr(group + 0x30, b.BoneIndices(2, 1));
                b.Raw.F32(group + 0x38, 1f);
                b.Raw.F32(group + 0x3C, 150f);
                b.Raw.F32(group + 0x40, 1.2f);
                b.Raw.F32(group + 0x44, 1f);
                b.Raw.F32(group + 0x48, 0.5f);
                b.Raw.U8(group + 0x4C, 1);
                b.Raw.U8(group + 0x4E, 1);
                b.Raw.PointerArray(modifier + 0x58, group);
                return modifier;
            });

            var jiggler = HkbConvert.Fields<JigglerModifierFields>(conversion.Document, "hkbJigglerModifier");
            Assert.Equal("model", jiggler.JiggleCoordinates);
            var group = Assert.IsType<JigglerGroupFields>(HkbConvert.NodeById(conversion.Document, Assert.Single(jiggler.JigglerGroups)).Fields);
            Assert.Equal((1f, 150f, 1.2f, 1f, 0.5f), (group.Mass, group.Stiffness, group.Damping, group.MaxElongation, group.MaxCompression));
            Assert.Equal((true, false, true), (group.PropagateToChildren, group.AffectSiblings, group.RotateBonesForSkinning));
            var bones = Assert.IsType<BoneIndexArrayFields>(HkbConvert.NodeById(conversion.Document, group.BoneIndices).Fields);
            Assert.Equal(["Head", "Spine"], bones.Bones);
        }

        [Fact]
        public void JigglerModifier_WithAnUnknownCoordinateValue_FailsTheFile()
        {
            var builder = new HkbBuilder();
            int graph = builder.Graph(["E0"], []);
            int modifier = builder.Modifier("hkbJigglerModifier", 0xA0, "Jiggler");
            builder.Raw.I8(modifier + 0x68, 5);
            builder.SetRoot(graph, modifier);

            Assert.Throws<HavokFormatException>(() => HkbConvert.Run(builder));
        }

        [Fact]
        public void DefaultRegistry_DecodesEveryClassOfTheFirstPersonGraphs()
        {
            string[] firstPersonClasses =
            [
                "BGSGamebryoSequenceGenerator", "BSBehaviorGraphSwapGenerator", "BSBoneSwitchGenerator", "BSBoneSwitchGeneratorBoneData",
                "BSiStateTaggingGenerator", "hkbBehaviorReferenceGenerator", "hkbDampingModifier", "hkbJigglerGroup", "hkbJigglerModifier",
                "hkbReferencePoseGenerator",
            ];

            Assert.All(firstPersonClasses, name => Assert.NotNull(BehaviorDecoderRegistry.Default.Find(name)));
        }
    }
}
