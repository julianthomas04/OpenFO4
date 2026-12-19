using AssetConverter.Abc;
using Xunit;

namespace InstallerTests
{
    public sealed class AbcDescriptionTimingTests
    {
        private const string Method = "Pkg.Widget.m";

        private static AbcConstantMap Map(Func<AbcBuilder, AbcCode, AbcCode> body, int parameters = 3, (int From, int To, int Target)[]? exceptions = null)
        {
            var a = new AbcBuilder();
            var c = body(a, new AbcCode().GetLocal0().PushScope()).ReturnVoid();
            int method = a.Body(a.Method(parameters), c.ToArray(), parameters + 3, exceptions);
            a.Class("Pkg", "Widget", 0, a.Method(), a.Method(), [new AbcMethodTraitSpec(a.Name("m"), method, 1)], null);
            return AbcConstantExtractor.Extract([("block", AbcReader.Read(a.Build()))], "Test");
        }

        private static string Source(Func<AbcBuilder, AbcCode, AbcCode> body, int parameters = 3, (int From, int To, int Target)[]? exceptions = null)
        {
            AbcConstantMap map = Map(body, parameters, exceptions);
            string text = map.CallSites.TryGetValue(Method, out var sites) ? string.Join(" | ", sites.Select(s => s.Arguments[0].Value.Source)) : "<no sites: " + string.Join(";", map.UnresolvedCallSites) + ">";
            return text;
        }

        private static AbcCode Report(AbcBuilder a, AbcCode c) => c.CallPropVoid(a.Name("call"), 1);

        [Fact]
        public void LoopInAnArmThatMutatesARegisterTheConditionNames_IsNotDescribed()
        {
            string s = Source((a, c) =>
            {
                c.GetLex(a.Name("G")).GetLocal(1).PushByte(10);
                int els = c.Branch(0x0C);
                int loop = c.Offset;
                c.Label().Op(0x92, 1).GetLocal(1).PushByte(10);
                c.HereAt(c.Branch(0x15), loop);
                c.GetLocal(1);
                int end = c.Jump();
                c.Here(els).PushByte(0);
                return Report(a, c.Here(end));
            });
            Assert.Equal("?", s);
        }

        [Fact]
        public void ArmThatIncrementsARegisterTheConditionNames_IsNotDescribed()
        {
            string s = Source((a, c) =>
            {
                c.GetLex(a.Name("G")).GetLocal(1).PushByte(10);
                int els = c.Branch(0x0C);
                c.Op(0x92, 1).GetLocal(1);
                int end = c.Jump();
                c.Here(els).PushByte(0);
                return Report(a, c.Here(end));
            });
            Assert.Equal("?", s);
        }

        [Fact]
        public void LoopInAnArmThatAssignsALocalEveryIteration_IsNotDescribed()
        {
            string s = Source((a, c) =>
            {
                // if ($1) { while ($2) { $4 = $3; $3++ } } else { $4 = 0 }  G.call($4)
                c.GetLex(a.Name("G"));
                c.GetLocal(1);
                int els = c.IfFalse();
                c.GetLocal(3).Op(0x63, 4);
                int loop = c.Offset;
                c.Label().GetLocal(2);
                int exit = c.IfFalse();
                c.GetLocal(3).Op(0x63, 4).Op(0x92, 3).JumpTo(loop);
                c.Here(exit);
                int end = c.Jump();
                c.Here(els).PushByte(0).Op(0x63, 4);
                c.Here(end).GetLocal(4);
                return Report(a, c);
            });
            Assert.Equal("?", s);
        }

        [Fact]
        public void NestedLoopsInAnArm_AreNotDescribed()
        {
            string s = Source((a, c) =>
            {
                c.GetLex(a.Name("G")).GetLocal(1);
                int els = c.IfFalse();
                int outer = c.Offset;
                c.Label().GetLocal(2);
                int outerExit = c.IfFalse();
                int inner = c.Offset;
                c.Label().Op(0x92, 3).GetLocal(3).PushByte(5);
                c.HereAt(c.Branch(0x15), inner);
                c.JumpTo(outer);
                c.Here(outerExit).GetLocal(3);
                int end = c.Jump();
                c.Here(els).PushByte(0);
                return Report(a, c.Here(end));
            });
            Assert.Equal("?", s);
        }

        [Fact]
        public void ChoiceBehindTwoConditionsThatCannotBeDescribed_KeepsBothAsUnknownConditions()
        {
            AbcConstantMap map = Map((a, c) =>
            {
                c.GetLex(a.Name("G"));
                c.GetLocal(1).GetLocal(2).Op(0x23);
                int outerElse = c.IfFalse();
                c.GetLocal(1).GetLocal(2).Op(0x23);
                int innerElse = c.IfFalse();
                c.PushByte(1).Op(0x63, 3);
                int innerEnd = c.Jump();
                c.Here(innerElse).PushByte(2).Op(0x63, 3);
                c.Here(innerEnd);
                int outerEnd = c.Jump();
                c.Here(outerElse).PushByte(3).Op(0x63, 3);
                return Report(a, c.Here(outerEnd).GetLocal(3));
            });

            AbcChoice innermost = map.CallSites[Method].Single().Arguments[0].Choices.Single(choice => choice.Value.Literal is not null && Convert.ToDouble(choice.Value.Literal, System.Globalization.CultureInfo.InvariantCulture) == 1);

            Assert.Equal(2, innermost.Guards.Count);
        }
        [Fact]
        public void ThreeArrivals_AreNotDescribed()
        {
            string s = Source((a, c) =>
            {
                c.GetLex(a.Name("G")).GetLocal(1);
                int one = c.IfFalse();
                c.PushByte(1);
                int e1 = c.Jump();
                c.Here(one).GetLocal(2);
                int two = c.IfFalse();
                c.PushByte(2);
                int e2 = c.Jump();
                c.Here(two).PushByte(3);
                c.Here(e1).Here(e2);
                return Report(a, c);
            });
            Assert.Equal("?", s);
        }

        [Fact]
        public void LiteralTrueOr_IsDescribedAsAShortCircuit()
        {
            string s = Source((a, c) =>
            {
                c.GetLex(a.Name("G")).PushTrue().Op(0x2A);
                int end = c.IfTrue();
                c.Pop().GetLocal(2);
                return Report(a, c.Here(end));
            });
            Assert.Equal("(true?true:$2)", s);
        }

        [Fact]
        public void MergeAfterALoopCarryingTheTestedValue_KeepsTheGapInsteadOfAStaleCondition()
        {
            string s = Source((a, c) =>
            {
                c.GetLex(a.Name("G")).PushByte(0);
                int head = c.Offset;
                c.Label().GetLocal(1);
                int body = c.IfTrue();
                c.PushByte(1);
                int els = c.Branch(0x0C);
                c.PushByte(1);
                int end = c.Jump();
                c.Here(els).PushByte(0);
                Report(a, c.Here(end)).ReturnVoid();
                c.Here(body).Pop().PushByte(1).JumpTo(head);
                return c;
            });
            Assert.Equal("((?<1)?1:0)", s);
        }

        [Fact]
        public void LoopInAnArmWithAHandlerInTheMethod_IsNotDescribed()
        {
            Func<AbcBuilder, AbcCode, AbcCode> shape = (a, c) =>
            {
                c.GetLex(a.Name("G")).GetLocal(1);
                int els = c.IfFalse();
                int from = c.Offset;
                int loop = c.Offset;
                c.Label().GetLocal(2);
                int exit = c.IfFalse();
                c.GetLocal(3).Pop().JumpTo(loop);
                c.Here(exit);
                int to = c.Offset;
                c.PushByte(1);
                int end = c.Jump();
                c.Here(els).PushByte(0);
                c.Here(end);
                Report(a, c).ReturnVoid();
                int handler = c.Offset;
                c.Pop().GetLex(a.Name("G")).PushByte(9);
                Report(a, c);
                _handler = (from, to, handler);
                return c;
            };
            Map(shape);
            Assert.Equal("? | 9", Source(shape, exceptions: [_handler]));
        }

        private (int From, int To, int Target) _handler;
    }
}





