using AssetConverter.Havok;
using AssetConverter.Havok.Behavior;
using Xunit;

namespace InstallerTests.Havok
{
    // Character and project files, and the bone index to bone name mapping every file kind relies on.
    public class HavokBehaviorCharacterTests
    {
        private static CharacterFileDocument Character(HkbBuilder b, out IReadOnlyList<string> warnings)
        {
            var conversion = HkbConvert.Run(b);
            warnings = conversion.Warnings;
            Assert.Equal(HavokBehaviorFileKind.Character, conversion.Kind);
            return Assert.IsType<CharacterFileDocument>(conversion.Document);
        }

        [Fact]
        public void Character_ReadsNamesPropertiesBoneArraysByBoneNameAndAnimations()
        {
            var b = new HkbBuilder();
            int weights = b.BoneWeights(0f, 1f, 1f);
            int indices = b.BoneIndices(1);
            b.Character(
                "TestCharacter", "Behaviors\\Root.hkx",
                [
                    new HkVariable("NoRootMask", HkbBuilder.TypePointer, 0),
                    new HkVariable("SpineOnly", HkbBuilder.TypePointer, 1),
                    new HkVariable("SameMask", HkbBuilder.TypePointer, 0),
                    new HkVariable("AimBone", 2, 2),
                ],
                [weights, indices],
                ["Animations\\A.hkt", "Animations\\Sub\\B.hkt"]);

            var document = Character(b, out var warnings);

            Assert.Equal(HkbConvert.File, document.File);
            Assert.Equal(("TestCharacter", "Rig\\test.hkt", "Behaviors\\Root.hkx"), (document.Name, document.Rig, document.Behavior));
            Assert.Equal(["pointer", "pointer", "pointer", "int16"], document.Variables.Select(v => v.Type));
            Assert.Equal(new object?[] { 0, 1, 0, 2 }, document.Variables.Select(v => v.Initial));
            var weightArray = Assert.Single(document.BoneWeightArrays);
            Assert.Equal(0, weightArray.Id);
            Assert.Equal(new Dictionary<string, float> { ["Root"] = 0f, ["Spine"] = 1f, ["Head"] = 1f }, weightArray.BoneWeights);
            var indexArray = Assert.Single(document.BoneIndexArrays);
            Assert.Equal(1, indexArray.Id);
            Assert.Equal(["Spine"], indexArray.Bones);
            Assert.Equal(["Animations\\A.hkt", "Animations\\Sub\\B.hkt"], document.Animations);
            Assert.Null(document.Mirroring);
            Assert.Empty(warnings);
        }

        [Fact]
        public void Character_WeightsForBonesBeyondTheSkeleton_AreDroppedWithAWarning()
        {
            var b = new HkbBuilder();
            b.Character("Test", "Behaviors\\Root.hkx", [new HkVariable("Mask", HkbBuilder.TypePointer, 0)], [b.BoneWeights(1f, 1f, 1f, 1f, 1f)], []);

            var document = Character(b, out var warnings);

            Assert.Equal(["Root", "Spine", "Head"], Assert.Single(document.BoneWeightArrays).BoneWeights.Keys);
            Assert.Single(warnings, w => w.Contains("2 weight(s) for bones beyond the 3-bone skeleton dropped", StringComparison.Ordinal));
        }

        [Fact]
        public void Character_PointerPropertyOfAnUnsupportedClass_HasNoInitialValueAndIsReportedAsDropped()
        {
            var b = new HkbBuilder();
            int other = b.Node("hkbSomethingElse", 0x40, null);
            b.Character("Test", "Behaviors\\Root.hkx", [new HkVariable("Other", HkbBuilder.TypePointer, 0)], [other], []);

            var document = Character(b, out var warnings);

            Assert.Null(Assert.Single(document.Variables).Initial);
            Assert.Empty(document.BoneWeightArrays);
            Assert.Equal(["Dropped class 'hkbSomethingElse': 1 object(s) not converted"], warnings);
        }

        [Fact]
        public void Character_MirroringMapsBonePairsByName()
        {
            var b = new HkbBuilder();
            int character = b.Character("Test", "Behaviors\\Root.hkx", [], [], []);
            b.Mirroring(character, [1f, 0f, 0f, 0f], [0, 2, 1]);

            var mirroring = Character(b, out _).Mirroring;

            Assert.NotNull(mirroring);
            Assert.Equal([1f, 0f, 0f, 0f], mirroring.MirrorAxis);
            Assert.Equal(new Dictionary<string, string> { ["Root"] = "Root", ["Spine"] = "Head", ["Head"] = "Spine" }, mirroring.BonePairs);
        }

        [Fact]
        public void Character_HandIkDriverInfo_IsReportedAsDropped()
        {
            var b = new HkbBuilder();
            int character = b.Character("Test", "Behaviors\\Root.hkx", [], [], []);
            b.Raw.ObjectPtr(character + 0xA0, b.Raw.NewObject("hkbHandIkDriverInfo", 0x28));

            Character(b, out var warnings);

            Assert.Equal(["Dropped class 'hkbHandIkDriverInfo': 1 object(s) not converted"], warnings);
        }

        [Fact]
        public void Project_ListsItsCharacterAndBehaviorFiles()
        {
            var b = new HkbBuilder();
            b.Project(["Characters\\Test.hkx"], ["Behaviors\\Extra.hkx"]);

            var conversion = HkbConvert.Run(b);

            Assert.Equal(HavokBehaviorFileKind.Project, conversion.Kind);
            var project = Assert.IsType<ProjectFileDocument>(conversion.Document);
            Assert.Equal(["Characters\\Test.hkx"], project.Characters);
            Assert.Equal(["Behaviors\\Extra.hkx"], project.Behaviors);
        }

        [Fact]
        public void Project_ReadsTheDefaultEventModeByName()
        {
            var b = new HkbBuilder();
            b.Project([], [], defaultEventMode: 2);

            var project = Assert.IsType<ProjectFileDocument>(HkbConvert.Run(b).Document);

            Assert.Equal("ignoreFromGenerator", project.DefaultEventMode);
        }

        [Fact]
        public void Project_DefaultEventModeOutsideTheEnum_FailsTheFile()
        {
            var b = new HkbBuilder();
            b.Project([], [], defaultEventMode: 9);

            Assert.Throws<HavokFormatException>(() => HkbConvert.Run(b));
        }

        [Fact]
        public void BoneNameMap_MinusOneMeansNoBoneAndAnIndexPastTheSkeletonIsDroppedWithAWarning()
        {
            var diagnostics = new BehaviorDiagnostics();
            var bones = new BoneNameMap(HkbConvert.Bones, diagnostics);

            Assert.Equal("Head", bones.Name(2, "test"));
            Assert.Null(bones.Name(-1, "test"));
            Assert.Empty(diagnostics.Summary());
            Assert.Null(bones.Name(3, "test"));
            Assert.Equal(["test: bone index 3 outside the 3-bone skeleton dropped"], diagnostics.Summary());
        }

        [Fact]
        public void BoneNameMap_DuplicateBoneNames_AreRejected()
        {
            Assert.Throws<HavokDuplicateBoneNameException>(() => new BoneNameMap(["Root", "Root"], new BehaviorDiagnostics()));
        }

        [Fact]
        public void BehaviorDiagnostics_CountsRepeatedWarningsOnce()
        {
            var diagnostics = new BehaviorDiagnostics();

            diagnostics.Warn("same");
            diagnostics.Warn("same");
            diagnostics.Warn("other");

            Assert.Equal(["same (x2)", "other"], diagnostics.Summary());
        }

        [Fact]
        public void BehaviorDiagnostics_KeepsOpaqueClassesApartFromDroppedObjectsAndDataWarnings()
        {
            var diagnostics = new BehaviorDiagnostics();

            diagnostics.Warn("a data warning");
            diagnostics.Dropped("hkbDropped");
            diagnostics.Unsupported("hkbOpaque");

            Assert.Equal(
                ["Unsupported class 'hkbOpaque': 1 object(s) kept opaque", "Dropped class 'hkbDropped': 1 object(s) not converted", "a data warning"],
                diagnostics.Summary());
            Assert.Equal(["Dropped class 'hkbDropped': 1 object(s) not converted", "a data warning"], diagnostics.DataWarnings());
            Assert.Equal(1, diagnostics.UnsupportedClasses["hkbOpaque"]);
        }
    }
}
