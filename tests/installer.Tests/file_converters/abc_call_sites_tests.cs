using AssetConverter.Abc;
using Xunit;

namespace InstallerTests
{
    public sealed class AbcCallSitesTests
    {
        private const string Method = "Pkg.Widget.onPress";
        private const byte IfNotEqual = 0x14;

        private static IReadOnlyList<AbcCallSite> Sites(Func<AbcBuilder, AbcCode, AbcCode> body, int parameters = 1)
        {
            var abc = new AbcBuilder();
            int method = abc.Function(body(abc, new AbcCode().GetLocal0().PushScope()).ReturnVoid().ToArray(), parameters, localCount: parameters + 2);
            abc.Class("Pkg", "Widget", 0, abc.Method(), abc.Method(), [new AbcMethodTraitSpec(abc.Name("onPress"), method, 1)], null);
            return AbcConstantExtractor.Extract([("block", AbcReader.Read(abc.Build()))], "Test").CallSites[Method];
        }

        private static AbcCode ExternalCall(AbcBuilder a, AbcCode c, params Func<AbcCode, AbcCode>[] arguments)
        {
            c.GetLex(a.Name("Ext"));
            foreach (var argument in arguments)
                argument(c);
            return c.CallPropVoid(a.Name("call"), arguments.Length);
        }

        private static Func<AbcCode, AbcCode> Text(AbcBuilder a, string value) => c => c.PushString(a.String(value));

        private static AbcCode Parameter(AbcCode c) => c.GetLocal(1);

        [Fact]
        public void CallSites_CallOutsideAnyBranch_HasItsCalleeArgumentsAndNoGuard()
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c, Text(a, "SoundA"), Parameter, x => x.GetLocal0().GetProperty(a.Name("mode")))));

            Assert.Equal("Ext.call", site.Callee);
            Assert.Empty(site.Guards);
            Assert.Equal(new AbcSiteValue(AbcSiteValueKind.Literal, "\"SoundA\"", "SoundA"), site.Arguments[0].Value);
            Assert.Equal(new AbcSiteValue(AbcSiteValueKind.Parameter, "$1"), site.Arguments[1].Value);
            Assert.Equal(new AbcSiteValue(AbcSiteValueKind.Property, "mode"), site.Arguments[2].Value);
            Assert.All(site.Arguments, argument => Assert.Empty(argument.Choices));
        }

        [Fact]
        public void CallSites_ResultOfACall_IsRecordedWithItsCalleeAsSource()
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c, x => x.GetLocal0().CallProperty(a.Name("pick"), 0))));

            Assert.Equal(new AbcSiteValue(AbcSiteValueKind.CallResult, "pick()"), site.Arguments[0].Value);
        }

        [Theory]
        [InlineData("undefined")]
        [InlineData("NaN")]
        [InlineData("Infinity")]
        public void CallSites_GlobalValueLookedUpAsArgument_IsAConstant(string global)
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c, x => x.GetLex(a.Name(global)))));

            Assert.Equal(new AbcSiteValue(AbcSiteValueKind.Constant, global), site.Arguments[0].Value);
        }

        [Fact]
        public void CallSites_ClosureAsArgument_IsAConstant()
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c, x => x.NewFunction(a.Function(new AbcCode().ReturnVoid().ToArray())))));

            Assert.Equal(new AbcSiteValue(AbcSiteValueKind.Constant, "function"), site.Arguments[0].Value);
        }

        [Fact]
        public void CallSites_NamespaceAsArgument_IsAConstant()
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c, x => x.Op(0x31, a.Namespace("Pkg")))));

            Assert.Equal(new AbcSiteValue(AbcSiteValueKind.Constant, "namespace"), site.Arguments[0].Value);
        }

        [Fact]
        public void CallSites_PropertyWithARuntimeNameAsArgument_IsAProperty()
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c, x => x.GetLocal0().GetLocal(1).GetProperty(a.RuntimeName()))));

            Assert.Equal(AbcSiteValueKind.Property, site.Arguments[0].Value.Kind);
        }

        [Fact]
        public void CallSites_VectorLiteralOfNamesAsArgument_IsComputed()
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c, x => x.NewVector(a, 1).VectorElement(a, 0, e => e.GetLex(a.Name("takeButton"))))),
                s => s.Callee == "Ext.call");

            Assert.Equal(AbcSiteValueKind.Computed, site.Arguments[0].Value.Kind);
        }

        [Fact]
        public void CallSites_VectorLiteralWithAComputedElementAsArgument_IsComputed()
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c, x => x.NewVector(a, 1).VectorElement(a, 0, e => e.GetLocal(1).PushByte(1).Add()))),
                s => s.Callee == "Ext.call");

            Assert.Equal(AbcSiteValueKind.Computed, site.Arguments[0].Value.Kind);
        }

        [Fact]
        public void CallSites_CallsOnEachEdgeOfAComparison_PairTheirArgumentWithTheEdge()
        {
            var sites = Sites((a, c) =>
            {
                Parameter(c);
                Text(a, "active")(c);
                int otherwise = c.Branch(IfNotEqual);
                ExternalCall(a, c, Text(a, "SoundA"));
                int end = c.Jump();
                c.Here(otherwise);
                ExternalCall(a, c, Text(a, "SoundB"));
                return c.Here(end);
            });

            var condition = new AbcCondition("==", new AbcSiteValue(AbcSiteValueKind.Parameter, "$1"), new AbcSiteValue(AbcSiteValueKind.Literal, "\"active\"", "active"));
            Assert.Equal(2, sites.Count);
            Assert.Equal("SoundA", sites[0].Arguments[0].Value.Literal);
            Assert.Equal([new AbcGuard(condition, true)], sites[0].Guards);
            Assert.Equal("SoundB", sites[1].Arguments[0].Value.Literal);
            Assert.Equal([new AbcGuard(condition, false)], sites[1].Guards);
        }

        [Fact]
        public void CallSites_TruthinessBranch_GuardsWithTheTestedOperandAlone()
        {
            var sites = Sites((a, c) =>
            {
                Parameter(c);
                int skip = c.IfFalse();
                ExternalCall(a, c, Text(a, "inside"));
                return c.Here(skip);
            });

            var guard = Assert.Single(Assert.Single(sites).Guards);
            Assert.Equal(new AbcCondition("truthy", new AbcSiteValue(AbcSiteValueKind.Parameter, "$1"), null), guard.Condition);
            Assert.True(guard.WhenTrue);
        }

        [Fact]
        public void CallSites_CallAfterTheJoinOfAnIf_IsNotGuarded()
        {
            var sites = Sites((a, c) =>
            {
                Parameter(c);
                int skip = c.IfFalse();
                ExternalCall(a, c, Text(a, "inside"));
                c.Here(skip);
                return ExternalCall(a, c, Text(a, "after"));
            });

            Assert.Single(sites[0].Guards);
            Assert.Empty(sites[1].Guards);
        }

        [Fact]
        public void CallSites_NestedBranches_ListTheGuardsOutermostFirst()
        {
            var sites = Sites((a, c) =>
            {
                Parameter(c);
                int outer = c.IfFalse();
                c.GetLocal0().GetProperty(a.Name("ready"));
                int inner = c.IfTrue();
                ExternalCall(a, c, Text(a, "deep"));
                c.Here(inner);
                return c.Here(outer);
            });

            var site = Assert.Single(sites);
            Assert.Equal(["$1", "ready"], site.Guards.Select(g => g.Condition!.Left.Source));
            Assert.Equal([true, false], site.Guards.Select(g => g.WhenTrue));
        }

        [Fact]
        public void CallSites_ConditionalExpressionArgument_PairsEachConstantWithItsBranch()
        {
            var site = Assert.Single(Sites((a, c) =>
            {
                c.GetLex(a.Name("Ext"));
                Parameter(c);
                int otherwise = c.IfFalse();
                Text(a, "SoundA")(c);
                int end = c.Jump();
                c.Here(otherwise);
                Text(a, "SoundB")(c);
                c.Here(end);
                return c.CallPropVoid(a.Name("call"), 1);
            }));

            Assert.Empty(site.Guards);
            var argument = Assert.Single(site.Arguments);
            Assert.Equal(AbcSiteValueKind.Computed, argument.Value.Kind);
            var condition = new AbcCondition("truthy", new AbcSiteValue(AbcSiteValueKind.Parameter, "$1"), null);
            Assert.Equal(["SoundA", "SoundB"], argument.Choices.Select(choice => choice.Value.Literal));
            Assert.Equal([new AbcGuard(condition, true)], argument.Choices[0].Guards);
            Assert.Equal([new AbcGuard(condition, false)], argument.Choices[1].Guards);
        }

        [Fact]
        public void CallSites_TimerConstructedWithADelay_KeepsTheDelayAsALiteralArgument()
        {
            var site = Assert.Single(Sites((a, c) => c.FindPropStrict(a.Name("Timer")).PushShort(1500).Op(0x4A, a.Name("Timer"), 1).Pop()));

            Assert.Equal("new Timer", site.Callee);
            Assert.Equal(1500, site.Arguments[0].Value.Literal);
        }

        [Fact]
        public void CallSites_GotoOnAChildBehindABranch_KeepsTheTargetAndTheGuard()
        {
            var sites = Sites((a, c) =>
            {
                Parameter(c);
                int skip = c.IfFalse();
                c.GetLocal0().GetProperty(a.Name("back_mc")).PushString(a.String("open")).CallPropVoid(a.Name("gotoAndPlay"), 1);
                return c.Here(skip);
            });

            var site = Assert.Single(sites);
            Assert.Equal("back_mc.gotoAndPlay", site.Callee);
            Assert.Equal("open", site.Arguments[0].Value.Literal);
            Assert.True(Assert.Single(site.Guards).WhenTrue);
        }

        private static AbcConstantMap FrameScriptMap(Func<AbcBuilder, AbcCode, AbcCode> constructor, params string[] methods)
        {
            var abc = new AbcBuilder();
            int iinit = abc.Function(constructor(abc, new AbcCode().GetLocal0().PushScope()).ReturnVoid().ToArray());
            var traits = methods.Select(name => (AbcTraitSpec)new AbcMethodTraitSpec(abc.Name(name), abc.Method(), 1)).ToList();
            abc.Class("Pkg", "Widget", 0, iinit, abc.Method(), traits, null);
            return AbcConstantExtractor.Extract([("block", AbcReader.Read(abc.Build()))], "Test");
        }

        private static AbcCode Register(AbcBuilder a, AbcCode c, params (sbyte Frame, string Method)[] scripts)
        {
            c.GetLocal0();
            foreach ((sbyte frame, string method) in scripts)
                c.PushByte(frame).GetLocal0().GetProperty(a.Name(method));
            return c.CallPropVoid(a.Name("addFrameScript"), scripts.Length * 2);
        }

        [Fact]
        public void FrameScripts_RegisteredInTheConstructor_MapEachOneBasedFrameToItsMethod()
        {
            var map = FrameScriptMap((a, c) => Register(a, c, (0, "frame1"), (4, "frame5")), "frame1", "frame5");

            Assert.Equal(new Dictionary<int, string> { [1] = "frame1", [5] = "frame5" }, map.FrameScripts["Pkg.Widget"]);
        }

        [Fact]
        public void FrameScripts_RegistrationBehindABranch_IsUnresolvedAndNotSilentlyDropped()
        {
            var map = FrameScriptMap((a, c) =>
            {
                Parameter(c);
                int skip = c.IfFalse();
                Register(a, c, (0, "frame1"));
                return c.Here(skip);
            }, "frame1");

            Assert.DoesNotContain("Pkg.Widget", map.FrameScripts.Keys);
            Assert.Contains("conditionally", map.UnresolvedFrameScripts["Pkg.Widget"]);
        }

        [Fact]
        public void FrameScripts_NamingAMethodTheClassLacks_IsUnresolved()
        {
            var map = FrameScriptMap((a, c) => Register(a, c, (0, "ghost")), "frame1");

            Assert.Contains("ghost", map.UnresolvedFrameScripts["Pkg.Widget"]);
        }

        [Fact]
        public void FrameScripts_TheSameFrameTwice_IsUnresolved()
        {
            var map = FrameScriptMap((a, c) => Register(a, c, (0, "frame1"), (0, "frame2")), "frame1", "frame2");

            Assert.Contains("twice", map.UnresolvedFrameScripts["Pkg.Widget"]);
        }

        private static AbcCondition Truthy(string source) => new(AbcCondition.Truthy, new AbcSiteValue(AbcSiteValueKind.Parameter, source), null);

        [Fact]
        public void CallSites_DisjunctionOfTwoTests_IsGuardedByEitherWayOfPassingThem()
        {
            var sites = Sites((a, c) =>
            {
                Parameter(c);
                int then = c.IfTrue();
                c.GetLocal(2);
                int end = c.IfFalse();
                c.Here(then);
                ExternalCall(a, c, Text(a, "either"));
                return c.Here(end);
            }, parameters: 2);

            var guard = Assert.Single(Assert.Single(sites).Guards);
            Assert.Null(guard.UnknownReason);
            Assert.Equal(2, guard.AnyOf!.Count);
            Assert.Equal([new AbcGuard(Truthy("$1"), true)], guard.AnyOf[0]);
            Assert.Equal([new AbcGuard(Truthy("$1"), false), new AbcGuard(Truthy("$2"), true)], guard.AnyOf[1]);
        }

        [Fact]
        public void CallSites_ConjunctionOfTwoTests_ListsBothGuards()
        {
            var sites = Sites((a, c) =>
            {
                Parameter(c);
                int first = c.IfFalse();
                c.GetLocal(2);
                int second = c.IfFalse();
                ExternalCall(a, c, Text(a, "both"));
                c.Here(first);
                return c.Here(second);
            }, parameters: 2);

            Assert.Equal([new AbcGuard(Truthy("$1"), true), new AbcGuard(Truthy("$2"), true)], Assert.Single(sites).Guards);
        }

        private static byte[] S24(int value) => [(byte)value, (byte)(value >> 8), (byte)(value >> 16)];

        [Fact]
        public void CallSites_SwitchCaseBodies_AreMarkedUnknownNeverUnguarded()
        {
            var sites = Sites((a, c) =>
            {
                Parameter(c);
                byte[] caseA = ExternalCall(a, new AbcCode(), Text(a, "A")).ReturnVoid().ToArray();
                byte[] caseB = ExternalCall(a, new AbcCode(), Text(a, "B")).ReturnVoid().ToArray();
                const int switchLength = 11;
                return c.Raw([0x1B, .. S24(switchLength + caseA.Length + caseB.Length), 0x01, .. S24(switchLength), .. S24(switchLength + caseA.Length)])
                    .Raw(caseA).Raw(caseB).ReturnVoid();
            });

            Assert.Equal(2, sites.Count);
            Assert.All(sites, site => Assert.Contains(site.Guards, guard => guard.UnknownReason is not null));
        }

        [Fact]
        public void CallSites_CatchHandlerBody_IsMarkedUnknownNeverUnguarded()
        {
            var abc = new AbcBuilder();
            var code = new AbcCode().GetLocal0().PushScope();
            int from = code.Offset;
            code.PushByte(1).Pop();
            int to = code.Offset;
            code.ReturnVoid();
            int target = code.Offset;
            code.Pop();
            ExternalCall(abc, code, Text(abc, "recover"));
            int method = abc.Body(abc.Method(), code.ReturnVoid().ToArray(), 3, [(from, to, target)]);
            abc.Class("Pkg", "Widget", 0, abc.Method(), abc.Method(), [new AbcMethodTraitSpec(abc.Name("onPress"), method, 1)], null);

            var sites = AbcConstantExtractor.Extract([("block", AbcReader.Read(abc.Build()))], "Test").CallSites[Method];

            Assert.Contains(Assert.Single(sites).Guards, guard => guard.UnknownReason is not null);
        }

        [Fact]
        public void CallSites_WhileLoopBody_IsGuardedByTheLoopTest()
        {
            var sites = Sites((a, c) =>
            {
                int toTest = c.Jump();
                int body = c.Offset;
                c.Label();
                ExternalCall(a, c, Text(a, "again"));
                c.Here(toTest);
                Parameter(c);
                int back = c.IfTrue();
                return c.HereAt(back, body);
            });

            Assert.Equal([new AbcGuard(Truthy("$1"), true)], Assert.Single(sites).Guards);
        }

        [Fact]
        public void CallSites_DoWhileBody_IsNotReportedAsGuardedByItsOwnTest()
        {
            var sites = Sites((a, c) =>
            {
                int body = c.Offset;
                c.Label();
                ExternalCall(a, c, Text(a, "first"));
                Parameter(c);
                int back = c.IfTrue();
                return c.HereAt(back, body);
            });

            Assert.DoesNotContain(Assert.Single(sites).Guards, guard => guard.Condition is not null);
        }

        [Fact]
        public void CallSites_ThousandsOfBranches_AreAnalysedInBoundedTime()
        {
            var abc = new AbcBuilder();
            var code = new AbcCode().GetLocal0().PushScope();
            const int branches = 1500;
            for (int i = 0; i < branches; i++)
            {
                Parameter(code);
                int skip = code.IfFalse();
                ExternalCall(abc, code, Text(abc, "x"));
                code.Here(skip);
            }
            int method = abc.Function(code.ReturnVoid().ToArray(), 1, 3);
            abc.Class("Pkg", "Widget", 0, abc.Method(), abc.Method(), [new AbcMethodTraitSpec(abc.Name("onPress"), method, 1)], null);
            var file = AbcReader.Read(abc.Build());

            var watch = System.Diagnostics.Stopwatch.StartNew();
            var sites = AbcConstantExtractor.Extract([("block", file)], "Test").CallSites[Method];
            watch.Stop();

            Assert.Equal(branches, sites.Count);
            Assert.Single(sites[^1].Guards);
            Assert.True(watch.Elapsed < TimeSpan.FromSeconds(3), $"3000 blocks took {watch.Elapsed.TotalSeconds:F1} s; the analysis must stay near-linear in the blocks (bound generous for slow CI machines).");
        }

        [Fact]
        public void CallSites_ParameterOverwrittenByAConstant_IsThatConstant()
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c.PushString(a.String("snd")).Op(0x63, 1), Parameter)));

            Assert.Equal(new AbcSiteValue(AbcSiteValueKind.Literal, "\"snd\"", "snd"), site.Arguments[0].Value);
        }

        [Fact]
        public void CallSites_LocalAssignedAConstant_IsThatConstant()
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c.PushString(a.String("snd")).Op(0x63, 2), x => x.GetLocal(2))));

            Assert.Equal("snd", site.Arguments[0].Value.Literal);
        }

        [Fact]
        public void CallSites_LocalNeverAssigned_IsNotALiteral()
        {
            var site = Assert.Single(Sites((a, c) => ExternalCall(a, c, x => x.GetLocal(2))));

            Assert.Null(site.Arguments[0].Value.Literal);
            Assert.NotEqual(AbcSiteValueKind.Literal, site.Arguments[0].Value.Kind);
        }

        [Fact]
        public void CallSites_LocalAssignedOnOnePathOnly_IsNotALiteralAndListsBothArms()
        {
            var site = Assert.Single(Sites((a, c) =>
            {
                Text(a, "x")(c).Op(0x63, 2);
                Parameter(c);
                int skip = c.IfFalse();
                Text(a, "y")(c).Op(0x63, 2);
                c.Here(skip);
                return ExternalCall(a, c, x => x.GetLocal(2));
            }));

            var argument = Assert.Single(site.Arguments);
            Assert.Null(argument.Value.Literal);
            Assert.Equal(["x", "y"], argument.Choices.Select(choice => choice.Value.Literal).Order());
            Assert.Equal([new AbcGuard(Truthy("$1"), true)], argument.Choices.Single(choice => choice.Value.Literal is "y").Guards);
            Assert.Equal([new AbcGuard(Truthy("$1"), false)], argument.Choices.Single(choice => choice.Value.Literal is "x").Guards);
        }

        [Fact]
        public void CallSites_ConditionalExpressionWithACallResultArm_ListsTheNonConstantArmWithItsSource()
        {
            var site = Assert.Single(Sites((a, c) =>
            {
                c.GetLex(a.Name("Ext"));
                Parameter(c);
                int otherwise = c.IfFalse();
                Text(a, "fixed")(c);
                int end = c.Jump();
                c.Here(otherwise);
                c.GetLocal0().CallProperty(a.Name("pick"), 0);
                c.Here(end);
                return c.CallPropVoid(a.Name("call"), 1);
            }));

            var argument = Assert.Single(site.Arguments);
            Assert.Null(argument.Value.Literal);
            var computed = argument.Choices.Single(choice => choice.Value.Literal is null);
            Assert.Equal(new AbcSiteValue(AbcSiteValueKind.CallResult, "pick()"), computed.Value);
            Assert.Equal([new AbcGuard(Truthy("$1"), false)], computed.Guards);
            Assert.Equal("fixed", argument.Choices.Single(choice => choice.Value.Literal is not null).Value.Literal);
        }

        private static AbcCode NestedLoops(AbcBuilder a, AbcCode c, int depth)
        {
            if (depth == 0)
                return c;
            int toTest = c.Jump();
            int body = c.Offset;
            c.Label();
            Parameter(c);
            int skip = c.IfFalse();
            Text(a, $"level{depth}")(c).Op(0x63, 2);
            c.Here(skip);
            Parameter(c);
            int ternary = c.IfFalse();
            Text(a, $"t{depth}")(c);
            int join = c.Jump();
            c.Here(ternary);
            Text(a, $"u{depth}")(c);
            c.Here(join).Op(0x63, 3);
            NestedLoops(a, c, depth - 1);
            c.Here(toTest);
            Parameter(c);
            int back = c.IfTrue();
            return c.HereAt(back, body);
        }

        [Fact]
        public void CallSites_NestedLoopsAssigningRegistersAndTernaries_SettleInsteadOfThrowing()
        {
            var sites = Sites((a, c) => ExternalCall(a, NestedLoops(a, c, 5), x => x.GetLocal(2), x => x.GetLocal(3)));

            var site = Assert.Single(sites);
            Assert.All(site.Arguments, argument => Assert.Null(argument.Value.Literal));
        }

        /// <summary>A loop that stores the previous value of a register in another: the contents nest one level deeper on every turn.</summary>
        [Fact]
        public void CallSites_LoopCarryingARegisterIntoAnother_SettlesAndIsNotALiteral()
        {
            var site = Assert.Single(Sites((a, c) =>
            {
                Text(a, "start")(c).Op(0x63, 2);
                int toTest = c.Jump();
                int body = c.Offset;
                c.Label();
                c.GetLocal(2).Op(0x63, 3);
                Parameter(c).Op(0x63, 2);
                c.Here(toTest);
                Parameter(c);
                int back = c.IfTrue();
                c.HereAt(back, body);
                return ExternalCall(a, c, x => x.GetLocal(2), x => x.GetLocal(3));
            }));

            Assert.All(site.Arguments, argument => Assert.Null(argument.Value.Literal));
        }

        /// <summary>A loop that wraps a register in an array literal: the composite value nests one level deeper on every turn.</summary>
        [Fact]
        public void CallSites_LoopWrappingARegisterInAnArray_SettlesAndIsNotALiteral()
        {
            var site = Assert.Single(Sites((a, c) =>
            {
                Text(a, "start")(c).Op(0x63, 2);
                int toTest = c.Jump();
                int body = c.Offset;
                c.Label();
                c.GetLocal(2).PushByte(1).Op(0x56, 2).Op(0x63, 2);
                c.Here(toTest);
                Parameter(c);
                int back = c.IfTrue();
                c.HereAt(back, body);
                return ExternalCall(a, c, x => x.GetLocal(2));
            }));

            Assert.Null(site.Arguments[0].Value.Literal);
        }

        [Fact]
        public void CallSites_CallWithoutArguments_IsNotRecorded()
        {
            var sites = Sites((a, c) => ExternalCall(a, c, Text(a, "kept")).GetLex(a.Name("Other")).CallPropVoid(a.Name("stop"), 0));

            Assert.Equal("Ext.call", Assert.Single(sites).Callee);
        }
    }
}
