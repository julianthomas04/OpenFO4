using AssetConverter.Havok;
using AssetConverter.Havok.Behavior;
using Xunit;

namespace InstallerTests.Havok
{
    // One test per node class decoder, on synthetic objects at the Fallout 4 member offsets.
    public class HavokBehaviorDecoderTests
    {
        private const ushort UseTriggerInterval = 1;
        private const ushort IsLocalWildcard = 1 << 11;

        [Fact]
        public void StateMachine_ReadsStatesStartStateAndWildcardTransitionsWithIntervalsAndConditions()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int clip = b.Clip("Clip", "Animations\\A.hkx");
                int sm = b.StateMachine("Root", 7, b.State("A", 3, clip), b.State("B", 7, clip));
                int condition = b.Raw.NewObject("hkbExpressionCondition", 0x20);
                b.Raw.StringField(condition + 0x10, "(fSpeed > 1) && bRun");
                b.Raw.ObjectPtr(sm + 0xE0, b.TransitionArray(new HkTransition(
                    EventId: 1, ToStateId: 3, Condition: condition, Flags: UseTriggerInterval | IsLocalWildcard,
                    TriggerInterval: new HkInterval(0, 1, 0.25f, 0.75f))));
                b.Raw.I8(sm + 0xC6, 2);
                b.Raw.I8(sm + 0xC7, 1);
                return sm;
            });

            var sm = HkbConvert.Fields<StateMachineFields>(conversion.Document, "hkbStateMachine");
            Assert.Equal(7, sm.StartStateId);
            Assert.Equal("random", sm.StartStateMode);
            Assert.Equal("transitionToStartState", sm.SelfTransitionMode);
            Assert.Equal([3, 7], sm.States.Select(id => HkbConvert.NodeById(conversion.Document, id))
                .Select(state => Assert.IsType<StateMachineStateInfoFields>(state.Fields).StateId));
            var transition = Assert.Single(sm.WildcardTransitions);
            Assert.Equal(new BehaviorTimeInterval(0, 1, 0.25f, 0.75f), transition.TriggerInterval);
            Assert.Null(transition.InitiateInterval);
            Assert.Equal((1, 3), (transition.EventId, transition.ToStateId));
            Assert.Equal(["useTriggerInterval", "isLocalWildcard"], transition.Flags);
            var condition = HkbConvert.NodeById(conversion.Document, transition.Condition);
            Assert.Equal(new ExpressionConditionFields("(fSpeed > 1) && bRun"), condition.Fields);
            Assert.Null(condition.Name);
        }

        [Fact]
        public void StateInfo_ReadsNameIdProbabilityGeneratorTransitionsAndNotifyEvents()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int clip = b.Clip("Clip", "Animations\\A.hkx");
                int state = b.State("Walk", 4, clip, b.TransitionArray(new HkTransition(EventId: 0, ToStateId: 5)));
                int enter = b.Raw.NewObject("hkbStateMachineEventPropertyArray", 0x20);
                int events = b.Raw.Array(enter + 0x10, 0x10, 2);
                b.Event(events, 1, "Sound.Step");
                b.Event(events + 0x10, -1);
                b.Raw.ObjectPtr(state + 0x40, enter);
                return b.StateMachine("Root", 4, state);
            });

            var node = HkbConvert.Node(conversion.Document, "hkbStateMachineStateInfo");
            var state = Assert.IsType<StateMachineStateInfoFields>(node.Fields);
            Assert.Equal("Walk", node.Name);
            Assert.Equal((4, 1f, true), (state.StateId, state.Probability, state.Enable));
            Assert.Equal("hkbClipGenerator", HkbConvert.NodeById(conversion.Document, state.Generator).ClassName);
            Assert.Equal([new BehaviorEvent(1, "Sound.Step"), new BehaviorEvent(-1, null)], state.EnterNotifyEvents);
            Assert.Empty(state.ExitNotifyEvents);
            Assert.Equal(5, Assert.Single(state.Transitions).ToStateId);
        }

        [Fact]
        public void ClipGenerator_KeepsTheRawAnimationNameAndReadsModeSpeedCropFlagsAndTriggers()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int clip = b.Clip("Fire", "Animations\\Pistol\\Fire.hkx", mode: 2, playbackSpeed: 1.25f,
                    triggers: [new HkTrigger(0.1f, 1, "Foot"), new HkTrigger(0.2f, 0, RelativeToEnd: true)]);
                b.Raw.F32(clip + 0xA4, 0.05f);
                b.Raw.F32(clip + 0xA8, 0.15f);
                b.Raw.U8(clip + 0xBF, 4);
                return clip;
            });

            var clip = HkbConvert.Fields<ClipGeneratorFields>(conversion.Document, "hkbClipGenerator");
            Assert.Equal("Animations\\Pistol\\Fire.hkx", clip.AnimationName);
            Assert.Equal(("userControlled", 1.25f), (clip.Mode, clip.PlaybackSpeed));
            Assert.Equal((0.05f, 0.15f), (clip.CropStartAmountLocalTime, clip.CropEndAmountLocalTime));
            Assert.Equal(["mirror"], clip.Flags);
            Assert.Equal(
                [new ClipTrigger(0.1f, new BehaviorEvent(1, "Foot"), false, false, false), new ClipTrigger(0.2f, new BehaviorEvent(0, null), true, false, false)],
                clip.Triggers);
        }

        [Fact]
        public void BlenderGenerator_ReadsParametersFlagsAndChildrenWithBoneWeightsByBoneName()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int blender = b.Node("hkbBlenderGenerator", 0xE0, "Blend");
                b.Raw.F32(blender + 0x8C, 0.5f);
                b.Raw.I16(blender + 0x98, -1);
                b.Raw.U16(blender + 0x9A, 1 | 16);
                int child = b.Raw.NewObject("hkbBlenderGeneratorChild", 0x50);
                b.Raw.ObjectPtr(child + 0x30, b.Clip("Clip", "Animations\\A.hkx"));
                b.Raw.ObjectPtr(child + 0x38, b.BoneWeights(0f, 1f, 0.5f));
                b.Raw.F32(child + 0x40, 0.75f);
                b.Raw.F32(child + 0x44, 1f);
                b.Bindings(child, new HkBinding("weight", 0));
                b.Raw.PointerArray(blender + 0xA0, child);
                return blender;
            });

            var blender = HkbConvert.Fields<BlenderGeneratorFields>(conversion.Document, "hkbBlenderGenerator");
            Assert.Equal((0.5f, -1), (blender.BlendParameter, blender.IndexOfSyncMasterChild));
            Assert.Equal(["sync", "parametricBlend"], blender.Flags);
            var childNode = HkbConvert.NodeById(conversion.Document, Assert.Single(blender.Children));
            var child = Assert.IsType<BlenderGeneratorChildFields>(childNode.Fields);
            Assert.Equal((0.75f, 1f), (child.Weight, child.WorldFromModelWeight));
            Assert.Equal([new BehaviorBinding("weight", 0, -1, "variable")], childNode.Bindings);
            var weights = Assert.IsType<BoneWeightArrayFields>(HkbConvert.NodeById(conversion.Document, child.BoneWeights).Fields);
            Assert.Equal(new Dictionary<string, float> { ["Root"] = 0f, ["Spine"] = 1f, ["Head"] = 0.5f }, weights.BoneWeights);
        }

        [Fact]
        public void BoneIndexArray_ReadsBoneNames()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int blender = b.Node("hkbBlenderGenerator", 0xE0, "Blend");
                int child = b.Raw.NewObject("hkbBlenderGeneratorChild", 0x50);
                b.Raw.ObjectPtr(child + 0x38, b.BoneIndices(2, 0));
                b.Raw.PointerArray(blender + 0xA0, child);
                return blender;
            });

            Assert.Equal(["Head", "Root"], HkbConvert.Fields<BoneIndexArrayFields>(conversion.Document, "hkbBoneIndexArray").Bones);
        }

        [Fact]
        public void ManualSelector_ReadsGeneratorsSelectionAndChangeEffect()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int selector = b.Node("hkbManualSelectorGenerator", 0xD0, "Selector");
                b.Raw.PointerArray(selector + 0x88, b.Clip("A", "Animations\\A.hkx"), b.Clip("B", "Animations\\B.hkx"));
                b.Raw.I16(selector + 0x98, 1);
                b.Raw.U8(selector + 0xA8, 1);
                b.Raw.ObjectPtr(selector + 0xB0, b.BlendingEffect("Blend", 0.3f));
                b.Bindings(selector, new HkBinding("selectedGeneratorIndex", 0));
                return selector;
            });

            var node = HkbConvert.Node(conversion.Document, "hkbManualSelectorGenerator");
            var selector = Assert.IsType<ManualSelectorGeneratorFields>(node.Fields);
            Assert.Equal(["A", "B"], selector.Generators.Select(id => HkbConvert.NodeById(conversion.Document, id).Name));
            Assert.Equal((1, true), (selector.SelectedGeneratorIndex, selector.SelectedIndexCanChangeAfterActivate));
            Assert.Equal("Blend", HkbConvert.NodeById(conversion.Document, selector.GeneratorChangedTransitionEffect).Name);
            Assert.Equal("selectedGeneratorIndex", Assert.Single(node.Bindings).MemberPath);
        }

        [Fact]
        public void ModifierGeneratorAndModifierList_ReferenceTheirModifiersAndGenerator()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int list = b.Modifier("hkbModifierList", 0x68, "List", enable: false);
                b.Raw.PointerArray(list + 0x58, b.Modifier("BSIsActiveModifier", 0x70, "IsActive"));
                int generator = b.Node("hkbModifierGenerator", 0x98, "Wrap");
                b.Raw.ObjectPtr(generator + 0x88, list);
                b.Raw.ObjectPtr(generator + 0x90, b.Clip("Clip", "Animations\\A.hkx"));
                return generator;
            });

            var wrap = HkbConvert.Fields<ModifierGeneratorFields>(conversion.Document, "hkbModifierGenerator");
            var list = Assert.IsType<ModifierListFields>(HkbConvert.NodeById(conversion.Document, wrap.Modifier).Fields);
            Assert.False(list.Enable);
            Assert.Equal("IsActive", HkbConvert.NodeById(conversion.Document, Assert.Single(list.Modifiers)).Name);
            Assert.Equal("Clip", HkbConvert.NodeById(conversion.Document, wrap.Generator).Name);
        }

        [Fact]
        public void BlendingTransitionEffect_ReadsModesFlagsAndTheAlignmentBoneName()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int effect = b.BlendingEffect("Blend", 0.4f, alignmentBone: 2);
                b.Raw.I8(effect + 0x88, 3);
                b.Raw.I8(effect + 0x89, 1);
                b.Raw.F32(effect + 0xAC, 0.5f);
                b.Raw.U16(effect + 0xB0, 2);
                b.Raw.I8(effect + 0xB2, 1);
                b.Raw.I8(effect + 0xB3, 1);
                return effect;
            });

            var effect = HkbConvert.Fields<BlendingTransitionEffectFields>(conversion.Document, "hkbBlendingTransitionEffect");
            Assert.Equal(("blend", "processAll"), (effect.SelfTransitionMode, effect.EventMode));
            Assert.Equal((0.4f, 0.5f), (effect.Duration, effect.ToGeneratorStartTimeFraction));
            Assert.Equal(["sync"], effect.Flags);
            Assert.Equal(("transitionUntilEndOfFromGenerator", "linear"), (effect.EndMode, effect.BlendCurve));
            Assert.Equal("Head", effect.AlignmentBone);
        }

        [Fact]
        public void EventDrivenModifier_ReadsItsModifierEventsAndDefault()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("hkbEventDrivenModifier", 0x70, "Driven");
                b.Raw.ObjectPtr(modifier + 0x58, b.Modifier("BSIsActiveModifier", 0x70, "Inner"));
                b.Raw.I32(modifier + 0x60, 0);
                b.Raw.I32(modifier + 0x64, 1);
                b.Raw.U8(modifier + 0x68, 1);
                return modifier;
            });

            var driven = HkbConvert.Fields<EventDrivenModifierFields>(conversion.Document, "hkbEventDrivenModifier");
            Assert.Equal((true, 0, 1, true), (driven.Enable, driven.ActivateEventId, driven.DeactivateEventId, driven.ActiveByDefault));
            Assert.Equal("Inner", HkbConvert.NodeById(conversion.Document, driven.Modifier).Name);
        }

        [Fact]
        public void EventsFromRangeModifier_ReadsInputBoundsAndRanges()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("hkbEventsFromRangeModifier", 0x78, "Ranges");
                b.Raw.F32(modifier + 0x58, 0.5f);
                b.Raw.F32(modifier + 0x5C, -1f);
                int ranges = b.Raw.NewObject("hkbEventRangeDataArray", 0x20);
                int data = b.Raw.Array(ranges + 0x10, 0x20, 1);
                b.Raw.F32(data, 2f);
                b.Event(data + 0x08, 1);
                b.Raw.I8(data + 0x18, 1);
                b.Raw.ObjectPtr(modifier + 0x60, ranges);
                return modifier;
            });

            var fields = HkbConvert.Fields<EventsFromRangeModifierFields>(conversion.Document, "hkbEventsFromRangeModifier");
            Assert.Equal((0.5f, -1f), (fields.InputValue, fields.LowerBound));
            Assert.Equal(new EventRange(2f, new BehaviorEvent(1, null), "sendWhenInRange"), Assert.Single(fields.EventRanges));
        }

        [Fact]
        public void EvaluateExpressionModifier_ReadsEachExpressionWithItsAssignmentsAndEventMode()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("hkbEvaluateExpressionModifier", 0x78, "Expr");
                int array = b.Raw.NewObject("hkbExpressionDataArray", 0x20);
                int data = b.Raw.Array(array + 0x10, 0x18, 2);
                b.Raw.StringField(data, "fSum = ( A + 1 ) / 2");
                b.Raw.I32(data + 0x08, 3);
                b.Raw.I32(data + 0x0C, -1);
                b.Raw.StringField(data + 0x18, "stop if ( Speed < 1 )");
                b.Raw.I32(data + 0x18 + 0x08, -1);
                b.Raw.I32(data + 0x18 + 0x0C, 2);
                b.Raw.I8(data + 0x18 + 0x10, 2);
                b.Raw.ObjectPtr(modifier + 0x58, array);
                return modifier;
            });

            var fields = HkbConvert.Fields<EvaluateExpressionModifierFields>(conversion.Document, "hkbEvaluateExpressionModifier");
            Assert.True(fields.Enable);
            Assert.Equal(
                [new ExpressionData("fSum = ( A + 1 ) / 2", 3, -1, "sendOnce"), new ExpressionData("stop if ( Speed < 1 )", -1, 2, "sendOnFalseToTrue")],
                fields.Expressions);
        }

        [Fact]
        public void EvaluateExpressionModifier_WithoutAnExpressionArray_HasNoExpressions()
        {
            var conversion = HkbConvert.WithRoot(b => b.Modifier("hkbEvaluateExpressionModifier", 0x78, "Expr"));

            Assert.Empty(HkbConvert.Fields<EvaluateExpressionModifierFields>(conversion.Document, "hkbEvaluateExpressionModifier").Expressions);
        }

        [Fact]
        public void EvaluateExpressionModifier_ExpressionWithoutText_FailsTheFile()
        {
            var builder = new HkbBuilder();
            int graph = builder.Graph(["E0"], []);
            int modifier = builder.Modifier("hkbEvaluateExpressionModifier", 0x78, "Expr");
            int array = builder.Raw.NewObject("hkbExpressionDataArray", 0x20);
            builder.Raw.Array(array + 0x10, 0x18, 1);
            builder.Raw.ObjectPtr(modifier + 0x58, array);
            builder.SetRoot(graph, modifier);

            Assert.Throws<HavokFormatException>(() => HkbConvert.Run(builder));
        }

        [Fact]
        public void EvaluateExpressionModifier_EventModeOutsideTheEnum_FailsTheFile()
        {
            var builder = new HkbBuilder();
            int graph = builder.Graph(["E0"], []);
            int modifier = builder.Modifier("hkbEvaluateExpressionModifier", 0x78, "Expr");
            int array = builder.Raw.NewObject("hkbExpressionDataArray", 0x20);
            int data = builder.Raw.Array(array + 0x10, 0x18, 1);
            builder.Raw.StringField(data, "x = 1");
            builder.Raw.I8(data + 0x10, 4);
            builder.Raw.ObjectPtr(modifier + 0x58, array);
            builder.SetRoot(graph, modifier);

            Assert.Throws<HavokFormatException>(() => HkbConvert.Run(builder));
        }

        [Fact]
        public void HkbTimerModifier_ReadsAlarmTimeAndEvent()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("hkbTimerModifier", 0x78, "Timer");
                b.Raw.F32(modifier + 0x58, 0.2f);
                b.Event(modifier + 0x60, 1, "Alarm");
                return modifier;
            });

            Assert.Equal(
                new HkbTimerModifierFields(true, 0.2f, new BehaviorEvent(1, "Alarm")),
                HkbConvert.Fields<HkbTimerModifierFields>(conversion.Document, "hkbTimerModifier"));
        }

        [Fact]
        public void HkbTimerModifier_WithoutAnAlarmEvent_HasNullEvent()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("hkbTimerModifier", 0x78, "Timer");
                b.Raw.I32(modifier + 0x60, -1);
                return modifier;
            });

            Assert.Null(HkbConvert.Fields<HkbTimerModifierFields>(conversion.Document, "hkbTimerModifier").AlarmEvent);
        }

        [Fact]
        public void EventOnFalseToTrueModifier_ReadsTheThreeSlots()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("BSEventOnFalseToTrueModifier", 0xA8, "FalseToTrue");
                b.Raw.U8(modifier + 0x58, 1);
                b.Event(modifier + 0x60, 0, "First");
                b.Raw.U8(modifier + 0x70, 1);
                b.Raw.U8(modifier + 0x71, 1);
                b.Event(modifier + 0x78, 1);
                b.Event(modifier + 0x90, -1);
                b.Bindings(modifier, new HkBinding("bVariableToTest1", 0));
                return modifier;
            });

            var node = HkbConvert.Node(conversion.Document, "BSEventOnFalseToTrueModifier");
            Assert.Equal(
                new EventOnFalseToTrueModifierFields(
                    true, true, false, new BehaviorEvent(0, "First"), true, true, new BehaviorEvent(1, null), false, false, null),
                node.Fields);
            Assert.Equal("bVariableToTest1", Assert.Single(node.Bindings).MemberPath);
        }

        [Fact]
        public void InterpValueModifier_ReadsSourceTargetResultAndGain()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("BSInterpValueModifier", 0x70, "Interp");
                b.Raw.F32(modifier + 0x58, 0.25f);
                b.Raw.F32(modifier + 0x5C, 1f);
                b.Raw.F32(modifier + 0x60, 0.5f);
                b.Raw.F32(modifier + 0x64, 0.2f);
                return modifier;
            });

            Assert.Equal(
                new InterpValueModifierFields(true, 0.25f, 1f, 0.5f, 0.2f),
                HkbConvert.Fields<InterpValueModifierFields>(conversion.Document, "BSInterpValueModifier"));
        }

        [Fact]
        public void GetHandleOnBoneModifier_MapsTheAnimationBoneAndKeepsTheRagdollIndex()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("hkbGetHandleOnBoneModifier", 0x70, "Handle");
                b.Raw.I16(modifier + 0x68, -1);
                b.Raw.I16(modifier + 0x6A, 1);
                return modifier;
            });

            Assert.Equal(
                new GetHandleOnBoneModifierFields(true, null, -1, "Spine"),
                HkbConvert.Fields<GetHandleOnBoneModifierFields>(conversion.Document, "hkbGetHandleOnBoneModifier"));
        }

        [Fact]
        public void HandIkControlsModifier_ReadsEachHandsControlData()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("hkbHandIkControlsModifier", 0x68, "HandIk");
                int hand = b.Raw.Array(modifier + 0x58, 0x70, 1);
                for (int c = 0; c < 4; c++) b.Raw.F32(hand + c * 4, c + 1);
                b.Raw.F32(hand + 0x1C, 1f);
                b.Raw.F32(hand + 0x40, 0.3f);
                b.Raw.I8(hand + 0x50, 1);
                b.Raw.U8(hand + 0x51, 1);
                b.Raw.I32(hand + 0x60, 1);
                b.Raw.U8(hand + 0x64, 1);
                b.Bindings(modifier, new HkBinding("hands:0/controlData/targetPosition", 0));
                return modifier;
            });

            var node = HkbConvert.Node(conversion.Document, "hkbHandIkControlsModifier");
            var hand = Assert.Single(Assert.IsType<HandIkControlsModifierFields>(node.Fields).Hands);
            Assert.Equal([1f, 2f, 3f, 4f], hand.ControlData.TargetPosition);
            Assert.Equal([0f, 0f, 0f, 1f], hand.ControlData.TargetRotation);
            Assert.Equal((0.3f, "constantVelocity", true), (hand.ControlData.FadeInDuration, hand.ControlData.HandleChangeMode, hand.ControlData.FixUp));
            Assert.Equal((1, true), (hand.HandIndex, hand.Enable));
            Assert.Equal("hands:0/controlData/targetPosition", Assert.Single(node.Bindings).MemberPath);
        }

        [Fact]
        public void IsActiveModifier_ReadsTheBoolPairsInterleaved()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("BSIsActiveModifier", 0x70, "IsActive");
                b.Raw.U8(modifier + 0x59, 1);
                b.Raw.U8(modifier + 0x5C, 1);
                b.Raw.U8(modifier + 0x61, 1);
                b.Bindings(modifier, new HkBinding("bIsActive0", 0, Type: 1));
                return modifier;
            });

            var node = HkbConvert.Node(conversion.Document, "BSIsActiveModifier");
            Assert.Equal(new IsActiveModifierFields(true, false, true, false, false, true, false, false, false, false, true), node.Fields);
            Assert.Equal([new BehaviorBinding("bIsActive0", 0, -1, "characterProperty")], node.Bindings);
        }

        [Fact]
        public void TimerModifier_ReadsAlarmTimeEventAndReset()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("BSTimerModifier", 0x80, "Timer");
                b.Raw.F32(modifier + 0x58, 1.5f);
                b.Event(modifier + 0x60, 1, "Alarm");
                b.Raw.U8(modifier + 0x70, 1);
                return modifier;
            });

            Assert.Equal(
                new TimerModifierFields(true, 1.5f, new BehaviorEvent(1, "Alarm"), true),
                HkbConvert.Fields<TimerModifierFields>(conversion.Document, "BSTimerModifier"));
        }

        [Fact]
        public void EventOnDeactivateModifier_ReadsItsEvent()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("BSEventOnDeactivateModifier", 0x70, "OnDeactivate");
                b.Event(modifier + 0x58, 0);
                return modifier;
            });

            Assert.Equal(
                new EventOnDeactivateModifierFields(true, new BehaviorEvent(0, null)),
                HkbConvert.Fields<EventOnDeactivateModifierFields>(conversion.Document, "BSEventOnDeactivateModifier"));
        }

        [Fact]
        public void ModifyOnceModifier_ReferencesItsActivateAndDeactivateModifiers()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("BSModifyOnceModifier", 0x80, "Once");
                b.Raw.ObjectPtr(modifier + 0x70, b.Modifier("BSAssignVariablesModifier", 0x120, "Undo"));
                return modifier;
            });

            var once = HkbConvert.Fields<ModifyOnceModifierFields>(conversion.Document, "BSModifyOnceModifier");
            Assert.Null(once.OnActivateModifier);
            Assert.Equal("Undo", HkbConvert.NodeById(conversion.Document, once.OnDeactivateModifier).Name);
        }

        [Fact]
        public void EventEveryNEventsModifier_ReadsBothEventsAndTheCounts()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("BSEventEveryNEventsModifier", 0x90, "EveryN");
                b.Event(modifier + 0x58, 0);
                b.Event(modifier + 0x68, 1, "Sound");
                b.Raw.I8(modifier + 0x78, 3);
                b.Raw.I8(modifier + 0x79, 1);
                b.Raw.U8(modifier + 0x7A, 1);
                return modifier;
            });

            Assert.Equal(
                new EventEveryNEventsModifierFields(true, new BehaviorEvent(0, null), new BehaviorEvent(1, "Sound"), 3, 1, true),
                HkbConvert.Fields<EventEveryNEventsModifierFields>(conversion.Document, "BSEventEveryNEventsModifier"));
        }

        [Fact]
        public void AssignVariablesModifier_ReadsTheValueOfEachSlot()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("BSAssignVariablesModifier", 0x120, "Assign");
                b.Raw.F32(modifier + 0x5C, 0.5f);
                b.Raw.F32(modifier + 0x74, 4f);
                b.Raw.I32(modifier + 0xFC, 1);
                b.Raw.I32(modifier + 0x114, -4);
                b.Bindings(modifier, new HkBinding("intVariable1", 0));
                return modifier;
            });

            var node = HkbConvert.Node(conversion.Document, "BSAssignVariablesModifier");
            Assert.Equal(new AssignVariablesModifierFields(true, 0.5f, 0f, 0f, 4f, 1, 0, 0, -4), node.Fields);
            Assert.Equal("intVariable1", Assert.Single(node.Bindings).MemberPath);
            Assert.Empty(conversion.Warnings);
        }

        [Fact]
        public void AssignVariablesModifier_DataBetweenTheSlotGroups_IsReported()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int modifier = b.Modifier("BSAssignVariablesModifier", 0x120, "Assign");
                b.Raw.U8(modifier + 0x80, 1);
                return modifier;
            });

            Assert.Single(conversion.Warnings, w => w.Contains("BSAssignVariablesModifier", StringComparison.Ordinal));
        }

        [Fact]
        public void DynamicAnimationTaggingGenerator_ReferencesItsClip()
        {
            var conversion = HkbConvert.WithRoot(b =>
            {
                int generator = b.Node("DynamicAnimationTaggingGenerator", 0xA0, "Tagging");
                b.Raw.ObjectPtr(generator + 0x90, b.Clip("Clip", "Animations\\A.hkx"));
                return generator;
            });

            var tagging = HkbConvert.Fields<DynamicAnimationTaggingGeneratorFields>(conversion.Document, "DynamicAnimationTaggingGenerator");
            Assert.Equal("Clip", HkbConvert.NodeById(conversion.Document, tagging.Generator).Name);
        }

        [Fact]
        public void DefaultRegistry_DecodesEveryClassOfTheFirstPersonPipboyGraph()
        {
            string[] pipboyClasses =
            [
                "BSAssignVariablesModifier", "BSEventEveryNEventsModifier", "BSEventOnDeactivateModifier", "BSIsActiveModifier",
                "BSModifyOnceModifier", "BSTimerModifier", "DynamicAnimationTaggingGenerator", "hkbBlenderGenerator", "hkbBlenderGeneratorChild",
                "hkbBlendingTransitionEffect", "hkbClipGenerator", "hkbEventDrivenModifier", "hkbEventsFromRangeModifier",
                "hkbExpressionCondition", "hkbGetHandleOnBoneModifier", "hkbHandIkControlsModifier", "hkbManualSelectorGenerator",
                "hkbModifierGenerator", "hkbModifierList", "hkbStateMachine", "hkbStateMachineStateInfo",
            ];

            Assert.All(pipboyClasses, name => Assert.NotNull(BehaviorDecoderRegistry.Default.Find(name)));
        }
    }
}
