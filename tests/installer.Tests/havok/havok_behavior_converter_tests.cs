using AssetConverter.Havok;
using AssetConverter.Havok.Behavior;
using Xunit;

namespace InstallerTests.Havok
{
    // Whole-file conversion: document shape, node ids, opaque classes, error policy and the JSON text.
    public class HavokBehaviorConverterTests
    {
        private const string GoldenJson = """
            {
              "schema": 1,
              "file": "Behaviors/Test.hkx",
              "events": [
                "Go"
              ],
              "variables": [
                {
                  "name": "fSpeed",
                  "type": "real",
                  "initial": 1.5
                }
              ],
              "characterProperties": [],
              "nodes": [
                {
                  "id": 0,
                  "class": "hkbStateMachine",
                  "name": "Root",
                  "fields": {
                    "eventToSendWhenStateOrTransitionChanges": null,
                    "startStateIdSelector": null,
                    "startStateId": 0,
                    "returnToPreviousStateEventId": -1,
                    "randomTransitionEventId": -1,
                    "transitionToNextHigherStateEventId": -1,
                    "transitionToNextLowerStateEventId": -1,
                    "syncVariableIndex": -1,
                    "wrapAroundStateId": false,
                    "maxSimultaneousTransitions": 32,
                    "startStateMode": "default",
                    "selfTransitionMode": "noTransition",
                    "states": [
                      1
                    ],
                    "wildcardTransitions": [
                      {
                        "triggerInterval": null,
                        "initiateInterval": null,
                        "transition": 2,
                        "condition": null,
                        "eventId": 0,
                        "toStateId": 0,
                        "fromNestedStateId": 0,
                        "toNestedStateId": 0,
                        "priority": 0,
                        "flags": []
                      }
                    ]
                  },
                  "bindings": []
                },
                {
                  "id": 1,
                  "class": "hkbStateMachineStateInfo",
                  "name": "Idle",
                  "fields": {
                    "listeners": [],
                    "enterNotifyEvents": [],
                    "exitNotifyEvents": [],
                    "transitions": [],
                    "generator": 3,
                    "stateId": 0,
                    "probability": 1,
                    "enable": true
                  },
                  "bindings": []
                },
                {
                  "id": 2,
                  "class": "hkbBlendingTransitionEffect",
                  "name": "Blend",
                  "fields": {
                    "selfTransitionMode": "continueIfCyclicBlendIfAcyclic",
                    "eventMode": "default",
                    "duration": 0.2,
                    "toGeneratorStartTimeFraction": 0,
                    "flags": [],
                    "endMode": "none",
                    "blendCurve": "smooth",
                    "alignmentBone": null
                  },
                  "bindings": []
                },
                {
                  "id": 3,
                  "class": "hkbClipGenerator",
                  "name": "IdleClip",
                  "fields": {
                    "animationName": "Animations\\Idle.hkx",
                    "triggers": [
                      {
                        "localTime": 0.5,
                        "event": {
                          "id": 0,
                          "payload": "Foot"
                        },
                        "relativeToEndOfClip": false,
                        "acyclic": false,
                        "isAnnotation": false
                      }
                    ],
                    "cropStartAmountLocalTime": 0,
                    "cropEndAmountLocalTime": 0,
                    "startTime": 0,
                    "playbackSpeed": 1,
                    "enforcedDuration": 0,
                    "userControlledTimeFraction": 0,
                    "mode": "looping",
                    "flags": []
                  },
                  "bindings": [
                    {
                      "memberPath": "playbackSpeed",
                      "variableIndex": 0,
                      "bitIndex": -1,
                      "bindingType": "variable"
                    }
                  ]
                }
              ],
              "root": 0
            }
            """;

        [Fact]
        public void ToJson_SmallGraph_MatchesTheGoldenDocument()
        {
            var b = new HkbBuilder();
            int graph = b.Graph(["Go"], [new HkVariable("fSpeed", HkbBuilder.TypeReal, BitConverter.SingleToInt32Bits(1.5f))]);
            int clip = b.Clip("IdleClip", "Animations\\Idle.hkx", mode: 1, triggers: [new HkTrigger(0.5f, 0, "Foot")]);
            b.Bindings(clip, new HkBinding("playbackSpeed", 0));
            int state = b.State("Idle", 0, clip);
            int sm = b.StateMachine("Root", 0, state);
            b.Raw.ObjectPtr(sm + 0xE0, b.TransitionArray(new HkTransition(EventId: 0, ToStateId: 0, Effect: b.BlendingEffect("Blend", 0.2f))));
            b.SetRoot(graph, sm);

            var conversion = HkbConvert.Run(b);

            Assert.Equal(HavokBehaviorFileKind.Behavior, conversion.Kind);
            Assert.Empty(conversion.Warnings);
            Assert.Equal(GoldenJson.ReplaceLineEndings("\n"), conversion.ToJson().ReplaceLineEndings("\n"));
        }

        [Fact]
        public void Convert_Graph_ReadsEventsVariablesWithInitialValuesAndCharacterProperties()
        {
            var b = new HkbBuilder();
            int weights = b.BoneWeights(1f, 0f, 0.5f);
            int graph = b.Graph(
                ["Start", "Stop"],
                [
                    new HkVariable("bFlag", HkbBuilder.TypeBool, 1),
                    new HkVariable("iCount", HkbBuilder.TypeInt32, -7),
                    new HkVariable("fRate", HkbBuilder.TypeReal, BitConverter.SingleToInt32Bits(0.25f)),
                    new HkVariable("vTarget", HkbBuilder.TypeVector4, 0),
                    new HkVariable("pWeights", HkbBuilder.TypePointer, 0),
                    new HkVariable("pNothing", HkbBuilder.TypePointer, 1),
                ],
                quads: [[1f, 2f, 3f, 4f]],
                variants: [weights, null],
                characterProperties: [("NoRootMask", HkbBuilder.TypePointer)]);
            b.SetRoot(graph, b.Clip("Clip", "Animations\\A.hkx"));

            var document = HkbConvert.Behavior(b);

            Assert.Equal(HkbConvert.File, document.File);
            Assert.Equal(["Start", "Stop"], document.Events);
            Assert.Equal(["bool", "int32", "real", "vector4", "pointer", "pointer"], document.Variables.Select(v => v.Type));
            Assert.True(Assert.IsType<bool>(document.Variables[0].Initial));
            Assert.Equal(-7, Assert.IsType<int>(document.Variables[1].Initial));
            Assert.Equal(0.25f, Assert.IsType<float>(document.Variables[2].Initial));
            Assert.Equal([1f, 2f, 3f, 4f], Assert.IsAssignableFrom<IReadOnlyList<float>>(document.Variables[3].Initial));
            var weightsNode = HkbConvert.NodeById(document, Assert.IsType<int>(document.Variables[4].Initial));
            Assert.Equal("hkbBoneWeightArray", weightsNode.ClassName);
            Assert.Null(document.Variables[5].Initial);
            Assert.Equal([new BehaviorCharacterProperty("NoRootMask", "pointer")], document.CharacterProperties);
        }

        [Fact]
        public void Convert_Graph_RootIsNodeZeroAndNodesAreOrderedByDiscovery()
        {
            var b = new HkbBuilder();
            int graph = b.Graph([], []);
            int second = b.Clip("Second", "Animations\\B.hkx");
            int first = b.Clip("First", "Animations\\A.hkx");
            int sm = b.StateMachine("Root", 0, b.State("A", 0, first), b.State("B", 1, second));
            b.SetRoot(graph, sm);

            var document = HkbConvert.Behavior(b);

            Assert.Equal(0, document.Root);
            Assert.Equal(Enumerable.Range(0, 5), document.Nodes.Select(n => n.Id));
            Assert.Equal(["Root", "A", "B", "First", "Second"], document.Nodes.Select(n => n.Name));
        }

        [Fact]
        public void Convert_NodeReferencedTwice_IsDecodedOnceAndSharesItsId()
        {
            var b = new HkbBuilder();
            int graph = b.Graph(["E"], []);
            int effect = b.BlendingEffect("Shared", 0.1f);
            int clip = b.Clip("Clip", "Animations\\A.hkx");
            int sm = b.StateMachine("Root", 0, b.State("A", 0, clip), b.State("B", 1, clip));
            b.Raw.ObjectPtr(sm + 0xE0, b.TransitionArray(new HkTransition(0, 0, Effect: effect), new HkTransition(0, 1, Effect: effect)));
            b.SetRoot(graph, sm);

            var document = HkbConvert.Behavior(b);

            var transitions = HkbConvert.Fields<StateMachineFields>(document, "hkbStateMachine").WildcardTransitions;
            Assert.Equal(transitions[0].Transition, transitions[1].Transition);
            Assert.Single(document.Nodes, n => n.ClassName == "hkbBlendingTransitionEffect");
            Assert.Single(document.Nodes, n => n.ClassName == "hkbClipGenerator");
        }

        [Fact]
        public void Convert_UnknownClass_BecomesAnOpaqueNodeWithNameAndBindingsAndIsSummarizedPerClass()
        {
            var b = new HkbBuilder();
            int graph = b.Graph([], [new HkVariable("bOn", HkbBuilder.TypeBool, 0)]);
            int named = b.Node("BSUnknownGenerator", 0x90, "Mystery");
            b.Bindings(named, new HkBinding("bSomething", 0));
            int unnamed = b.Node("BSUnknownGenerator", 0x90, null);
            int sm = b.StateMachine("Root", 0, b.State("A", 0, named), b.State("B", 1, unnamed));
            b.SetRoot(graph, sm);

            var conversion = HkbConvert.Run(b);

            var opaque = Assert.IsType<BehaviorFileDocument>(conversion.Document).Nodes.Where(n => n.ClassName == "BSUnknownGenerator").ToList();
            Assert.Equal(2, opaque.Count);
            Assert.All(opaque, node => Assert.Null(node.Fields));
            Assert.Equal("Mystery", opaque[0].Name);
            Assert.Equal([new BehaviorBinding("bSomething", 0, -1, "variable")], opaque[0].Bindings);
            Assert.Null(opaque[1].Name);
            Assert.Empty(opaque[1].Bindings);
            Assert.Equal(["Unsupported class 'BSUnknownGenerator': 2 object(s) kept opaque"], conversion.Warnings);
            Assert.Empty(conversion.DataWarnings);
        }

        [Fact]
        public void Convert_CyclicGraph_DecodesEachNodeOnceAndKeepsTheCycleInItsReferences()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int selector = b.Node("hkbManualSelectorGenerator", 0xC0, "Loop");
                int generators = b.Raw.Array(selector + 0x88, 8, 1);
                b.Raw.Ptr(generators, selector);
                return selector;
            });

            var document = Assert.IsType<BehaviorFileDocument>(conversion.Document);
            Assert.Equal(0, document.Root);
            var selector = Assert.IsType<ManualSelectorGeneratorFields>(Assert.Single(document.Nodes).Fields);
            Assert.Equal([0], selector.Generators);
        }

        [Fact]
        public void Convert_NullEntryInANodePointerArray_FailsTheFile()
        {
            Assert.Throws<HavokFormatException>(() => HkbConvert.WithRoot(b =>
            {
                int selector = b.Node("hkbManualSelectorGenerator", 0xC0, "Selector");
                int generators = b.Raw.Array(selector + 0x88, 8, 2);
                b.Raw.Ptr(generators, b.Clip("Clip", "Animations\\A.hkx"));
                return selector;
            }));
        }

        [Fact]
        public void Convert_VariableTypeOutsideTheEnum_FailsTheFile()
        {
            var b = new HkbBuilder();
            b.SetRoot(b.Graph([], [new HkVariable("odd", 42, 0)]), b.Node("BSBehaviorGraphSwapGenerator", 0xA0, "Swap"));

            Assert.Throws<HavokFormatException>(() => HkbConvert.Run(b));
        }

        [Fact]
        public void Convert_QuadIndexOutsideTheValueSet_FailsTheFile()
        {
            var b = new HkbBuilder();
            b.SetRoot(
                b.Graph([], [new HkVariable("vTarget", HkbBuilder.TypeVector4, 1)], quads: [[1f, 2f, 3f, 4f]]),
                b.Node("BSBehaviorGraphSwapGenerator", 0xA0, "Swap"));

            Assert.Throws<HavokFormatException>(() => HkbConvert.Run(b));
        }

        [Fact]
        public void Convert_VariantIndexOutsideTheValueSet_FailsTheFile()
        {
            var b = new HkbBuilder();
            b.SetRoot(
                b.Graph([], [new HkVariable("pTarget", HkbBuilder.TypePointer, 2)], variants: [null]),
                b.Node("BSBehaviorGraphSwapGenerator", 0xA0, "Swap"));

            Assert.Throws<HavokFormatException>(() => HkbConvert.Run(b));
        }

        [Fact]
        public void Convert_OpaqueNodeWithChildPointers_WarnsThatTheObjectsBelowItAreNotConverted()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int opaque = b.Node("BSUnknownGenerator", 0xB0, "Mystery");
                b.Raw.ObjectPtr(opaque + 0x90, b.Clip("Hidden", "Animations\\Hidden.hkx"));
                b.Raw.PointerArray(opaque + 0xA0, b.Node("BSUnknownChild", 0x40, null));
                return opaque;
            });

            var document = Assert.IsType<BehaviorFileDocument>(conversion.Document);
            Assert.Equal(["BSUnknownGenerator"], document.Nodes.Select(n => n.ClassName));
            Assert.Equal(
                ["BSUnknownGenerator node 0 is opaque: the objects below it are not converted (BSUnknownChild, hkbClipGenerator)"],
                conversion.DataWarnings);
        }

        [Fact]
        public void Convert_OpaquePointerArrayWithALeadingNull_StillWarnsAboutTheObjectsBelowIt()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int opaque = b.Node("BSUnknownGenerator", 0xB0, "Mystery");
                int children = b.Raw.Array(opaque + 0xA0, 8, 2);
                b.Raw.Ptr(children + 8, b.Node("BSUnknownChild", 0x40, null));
                return opaque;
            });

            Assert.Equal(
                ["BSUnknownGenerator node 0 is opaque: the objects below it are not converted (BSUnknownChild)"], conversion.DataWarnings);
        }

        [Fact]
        public void Convert_OpaqueNodeWithOnlyANameAndBindings_RaisesNoSubtreeWarning()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int opaque = b.Node("BSUnknownGenerator", 0x90, "Mystery");
                b.Bindings(opaque, new HkBinding("bSomething", 0));
                return opaque;
            });

            Assert.Empty(conversion.DataWarnings);
        }

        [Fact]
        public void Convert_InlineHelperOfAnotherClass_FailsBecauseTheContainerCannotBeDecoded()
        {
            var b = new HkbBuilder();
            int graph = b.Graph([], []);
            int sm = b.StateMachine("Root", 0);
            b.Raw.ObjectPtr(sm + 0xE0, b.Node("hkbSomethingElse", 0x28, null));
            b.SetRoot(graph, sm);

            var error = Assert.Throws<HavokUnsupportedClassException>(() => HkbConvert.Run(b));

            Assert.Equal("hkbSomethingElse", error.ClassName);
        }

        [Fact]
        public void Convert_EventWithUnsupportedPayloadClass_KeepsTheEventAndReportsThePayloadClass()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("BSEventOnDeactivateModifier", 0x70, "OnDeactivate");
                b.Raw.I32(modifier + 0x58, 1);
                b.Raw.ObjectPtr(modifier + 0x60, b.Node("hkbCustomPayload", 0x20, null));
                return modifier;
            });

            var fields = HkbConvert.Fields<EventOnDeactivateModifierFields>(conversion.Document, "BSEventOnDeactivateModifier");
            Assert.Equal(new BehaviorEvent(1, null), fields.Event);
            Assert.Equal(["Dropped class 'hkbCustomPayload': 1 object(s) not converted"], conversion.DataWarnings);
            Assert.Empty(conversion.UnsupportedClasses);
        }

        [Fact]
        public void Convert_UnknownFlagBit_IsKeptByBitNumberAndReported()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int blender = b.Node("hkbBlenderGenerator", 0xE0, "Blend");
                b.Raw.U16(blender + 0x9A, 0b11);
                return blender;
            });

            Assert.Equal(["sync", "bit1"], HkbConvert.Fields<BlenderGeneratorFields>(conversion.Document, "hkbBlenderGenerator").Flags);
            Assert.Single(conversion.Warnings, w => w.Contains("unknown flag bit 1", StringComparison.Ordinal));
        }

        [Fact]
        public void Convert_EnumValueOutsideItsTable_IsAFormatError()
        {
            Assert.Throws<HavokFormatException>(() => HkbConvert.WithRoot(b => b.Clip("Clip", "Animations\\A.hkx", mode: 4)));
        }

        [Fact]
        public void Convert_NonFiniteFloat_IsAFormatError()
        {
            Assert.Throws<HavokFormatException>(() => HkbConvert.WithRoot(b => b.Clip("Clip", "Animations\\A.hkx", playbackSpeed: float.NaN)));
        }

        [Fact]
        public void Convert_AnimationPackfile_IsNotABehaviorFile()
        {
            var bone = new HkBone("Root", -1, default, System.Numerics.Quaternion.Identity, System.Numerics.Vector3.One);
            byte[] animation = HkaFile.Build([("Root", new[] { bone })], []);

            Assert.Null(HavokBehaviorConverter.DetectKind(HavokPackfile.Load(animation)));
            Assert.Throws<HavokUnsupportedClassException>(() => HkbConvert.Convert(animation, HkbConvert.File, HkbConvert.Bones));
        }

        [Fact]
        public void DetectKind_NamesTheRootClassOfEachBehaviorFileKind()
        {
            var graph = new HkbBuilder();
            graph.SetRoot(graph.Graph([], []), graph.Clip("Clip", "Animations\\A.hkx"));
            var character = new HkbBuilder();
            character.Character("Test", "Behaviors\\Root.hkx", [], [], []);
            var project = new HkbBuilder();
            project.Project([], []);

            Assert.Equal(HavokBehaviorFileKind.Behavior, HavokBehaviorConverter.DetectKind(HavokPackfile.Load(graph.Build())));
            Assert.Equal(HavokBehaviorFileKind.Character, HavokBehaviorConverter.DetectKind(HavokPackfile.Load(character.Build())));
            Assert.Equal(HavokBehaviorFileKind.Project, HavokBehaviorConverter.DetectKind(HavokPackfile.Load(project.Build())));
        }

        [Fact]
        public void Registry_TwoDecodersForOneClass_AreRejected()
        {
            var decoders = new IBehaviorClassDecoder[]
            {
                new AssetConverter.Havok.Behavior.Decoders.ClipGeneratorDecoder(),
                new AssetConverter.Havok.Behavior.Decoders.ClipGeneratorDecoder(),
            };

            Assert.Throws<ArgumentException>(() => new BehaviorDecoderRegistry(decoders));
        }

        [Fact]
        public void Convert_WithARegistryLackingAClass_KeepsThatClassOpaque()
        {
            var b = new HkbBuilder();
            b.SetRoot(b.Graph([], []), b.Clip("Clip", "Animations\\A.hkx"));

            var conversion = HkbConvert.Convert(b.Build(), HkbConvert.File, HkbConvert.Bones, new BehaviorDecoderRegistry([]));

            var node = Assert.Single(Assert.IsType<BehaviorFileDocument>(conversion.Document).Nodes);
            Assert.Equal("Clip", node.Name);
            Assert.Null(node.Fields);
        }
    }
}
