using AssetConverter.Abc;
using Xunit;

namespace InstallerTests
{
    public sealed class AbcGuardSoundnessTests
    {
        private const string Method = "Pkg.Widget.onPress";

        private static IReadOnlyList<AbcCallSite> Extract(AbcBuilder abc, byte[] code, int parameters = 1, int locals = 3, (int From, int To, int Target)[]? exceptions = null)
        {
            int method = abc.Body(abc.Method(parameters), code, locals, exceptions);
            abc.Class("Pkg", "Widget", 0, abc.Method(), abc.Method(), [new AbcMethodTraitSpec(abc.Name("onPress"), method, 1)], null);
            return AbcConstantExtractor.Extract([("block", AbcReader.Read(abc.Build()))], "Test").CallSites[Method];
        }

        private static AbcCode Call(AbcBuilder a, AbcCode c, string text)
        {
            c.GetLex(a.Name("Ext")).PushString(a.String(text));
            return c.CallPropVoid(a.Name("call"), 1);
        }

        [Fact]
        public void TryBodyThrowingConditionally_PostTryCodeHasOnlyTheHandlerGuard()
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            int from = c.Offset;
            c.GetLocal(1);
            int skip = c.IfFalse();
            c.PushNull().Throw();
            c.Here(skip);
            int to = c.Offset;
            int over = c.Jump();
            int handler = c.Offset;
            c.Pop();
            c.Here(over);
            Call(a, c, "after");
            c.ReturnVoid();
            var sites = Extract(a, c.ToArray(), exceptions: [(from, to, handler)]);
            Assert.Equal("method has exception handlers", Assert.Single(Assert.Single(sites).Guards).UnknownReason);
        }

        [Fact]
        public void BranchToEndOfCode_ReachableControlLeavingTheCode_ThrowsNamingTheMethod()
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            c.GetLocal(1);
            int skip = c.IfFalse();
            Call(a, c, "inside");
            c.Here(skip);
            var thrown = Assert.Throws<AbcFormatException>(() => Extract(a, c.ToArray()));
            Assert.Contains("Pkg.Widget.onPress", thrown.Message);
            Assert.Contains("leaves the code", thrown.Message);
        }

        [Fact]
        public void SeventyWayChainMergingDistinctConstants_Settles()
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            const int cases = 70;
            var toEnd = new List<int>();
            for (int i = 0; i < cases; i++)
            {
                c.GetLocal(1);
                int next = c.IfFalse();
                c.PushString(a.String("v" + i)).Op(0x63, 2);
                toEnd.Add(c.Jump());
                c.Here(next);
            }
            foreach (int h in toEnd)
                c.Here(h);
            c.GetLex(a.Name("X")).GetLocal(2).CallPropVoid(a.Name("call"), 1);
            c.ReturnVoid();
            var sites = Extract(a, c.ToArray());
            Assert.Single(sites);
        }

        [Fact]
        public void SeventyRegisterShiftLoop_Settles()
        {
            var a = new AbcBuilder();
            const int n = 70;
            var c = new AbcCode().GetLocal0().PushScope();
            int head = c.Offset;
            c.Label();
            for (int r = 2; r < n; r++)
                c.GetLocal(r + 1).Op(0x63, r);
            c.PushString(a.String("x")).Op(0x63, n);
            c.GetLocal(1);
            int back = c.IfTrue();
            c.HereAt(back, head);
            c.GetLex(a.Name("X")).GetLocal(2).CallPropVoid(a.Name("call"), 1);
            c.ReturnVoid();
            var sites = Extract(a, c.ToArray(), locals: n + 2);
            Assert.Single(sites);
        }

        [Theory]
        [InlineData(3000)]
        [InlineData(4900)]
        public void SequentialIfs_StayNearLinearInTimeAndMemory(int count)
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            for (int i = 0; i < count; i++)
            {
                c.GetLocal(1);
                int skip = c.IfFalse();
                Call(a, c, "x");
                c.Here(skip);
            }
            c.ReturnVoid();
            byte[] code = c.ToArray();
            long before = GC.GetAllocatedBytesForCurrentThread();
            var watch = System.Diagnostics.Stopwatch.StartNew();
            var sites = Extract(a, code);
            watch.Stop();
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.Equal(count, sites.Count);
            Assert.True(watch.Elapsed < TimeSpan.FromSeconds(10) && allocated < 400_000_000, $"{count} ifs took {watch.Elapsed.TotalSeconds:F1} s and allocated {allocated / 1_000_000} MB (bounds generous for slow CI machines).");
        }

        /// <summary>Measured with 4999 ifs behind one jump (exactly 10000 blocks): about 0.5 s, 140 MB allocated and 35 MB peak above the baseline.</summary>
        [Theory]
        [InlineData(0, true)]
        [InlineData(1, false)]
        public void MethodAtTheBlockLimit_IsAnalysedInBoundedTimeAndMemoryAndOneMoreIsRejected(int extraJumps, bool analysed)
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            for (int i = 0; i <= extraJumps; i++)
                c.Here(c.Jump());
            for (int i = 0; i < 4999; i++)
            {
                c.GetLocal(1);
                int skip = c.IfFalse();
                Call(a, c, "x");
                c.Here(skip);
            }
            c.ReturnVoid();
            byte[] code = c.ToArray();
            long before = GC.GetAllocatedBytesForCurrentThread();
            var watch = System.Diagnostics.Stopwatch.StartNew();

            if (analysed)
                Assert.Equal(4999, Extract(a, code).Count);
            else
                Assert.Contains($"{AbcLiteralFlow.MaxBlocksPerMethod + 1} basic blocks", Assert.Throws<AbcFormatException>(() => Extract(a, code)).Message);

            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.True(watch.Elapsed < TimeSpan.FromSeconds(20) && allocated < 1_000_000_000, $"took {watch.Elapsed.TotalSeconds:F1} s and allocated {allocated / 1_000_000} MB (bounds generous for slow CI machines).");
        }
        [Theory]
        [InlineData(100)]
        [InlineData(200)]
        public void NestedIfs_AreGuardedOnceEachWithoutOverflowingTheStack(int depth)
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            var skips = new List<int>();
            for (int i = 0; i < depth; i++)
            {
                c.GetLocal(1);
                skips.Add(c.IfFalse());
            }
            Call(a, c, "deep");
            skips.Reverse();
            foreach (int s in skips)
                c.Here(s);
            c.ReturnVoid();
            var sites = Extract(a, c.ToArray());
            Assert.Equal(depth, sites[0].Guards.Count);
        }

        [Fact]
        public void NestedIfsBeyondTheLimit_AreRejectedNamingTheMethod()
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            var skips = new List<int>();
            for (int i = 0; i <= AbcLiteralFlow.MaxBranchNesting; i++)
            {
                c.GetLocal(1);
                skips.Add(c.IfFalse());
            }
            Call(a, c, "deep");
            skips.Reverse();
            foreach (int skip in skips)
                c.Here(skip);
            c.ReturnVoid();

            var thrown = Assert.Throws<AbcFormatException>(() => Extract(a, c.ToArray()));

            Assert.Contains("Pkg.Widget.onPress", thrown.Message);
            Assert.Contains("nest more than", thrown.Message);
        }
        [Fact]
        public void RandomGraphs_GuardsAreSound()
        {
            var failures = new List<string>();
            int checkedBlocks = 0, overGuards = 0, unknownBlocks = 0;
            var rng = new Random(12345);
            for (int round = 0; round < 6000; round++)
            {
                int n = rng.Next(3, 9);
                var kind = new int[n];
                var target = new int[n];
                for (int i = 0; i < n; i++)
                {
                    kind[i] = rng.Next(6);
                    if (i == n - 1 && kind[i] is 2 or 4 or 5)
                        kind[i] = 0;
                    target[i] = rng.Next(n);
                }
                if (Run(n, kind, target, out string error, ref checkedBlocks, ref overGuards, ref unknownBlocks) is false)
                    failures.Add($"kind=[{string.Join(",", kind)}] target=[{string.Join(",", target)}] {error}");
            }
            foreach (string failure in failures.Take(15))
                Assert.Empty(failures);
        }

        // kind: 0 return, 1 jump T, 2 branch (iffalse T / fallthrough), 3 throw, 4 branch iftrue
        private static bool Run(int n, int[] kind, int[] target, out string error, ref int checkedBlocks, ref int overGuards, ref int unknownBlocks)
        {
            error = "";
            var starts = new int[n];
            AbcBuilder a = null!;
            AbcCode c = null!;
            for (int pass = 0; pass < 2; pass++)
            {
                a = new AbcBuilder();
                c = new AbcCode().GetLocal0().PushScope();
                var handles = new int[n];
                for (int i = 0; i < n; i++)
                {
                    if (pass == 0) starts[i] = c.Offset;
                    c.Label();
                    Call(a, c, "B" + i);
                    switch (kind[i])
                    {
                        case 0:
                            c.ReturnVoid();
                            break;
                        case 1:
                            handles[i] = c.Jump();
                            break;
                        case 2:
                        case 4:
                            c.GetLocal0().GetProperty(a.Name("c" + i));
                            handles[i] = kind[i] == 2 ? c.IfFalse() : c.IfTrue();
                            break;
                        case 3:
                            c.PushNull().Throw();
                            break;
                        case 5:
                            {
                                c.GetLocal(1);
                                int at = c.Offset;
                                int Rel(int t) => starts[t] - at;
                                byte[] S24(int v) => [(byte)v, (byte)(v >> 8), (byte)(v >> 16)];
                                c.Raw(0x1B).Raw(S24(Rel(i + 1))).Raw(1).Raw(S24(Rel(target[i]))).Raw(S24(Rel((target[i] + 1) % n)));
                                break;
                            }
                    }
                }
                for (int i = 0; i < n; i++)
                    if (kind[i] is 1 or 2 or 4)
                        c.HereAt(handles[i], starts[target[i]]);
            }

            // The first block starts after getlocal0/pushscope: entry offset is 0.
            starts[0] = 0;
            IReadOnlyList<AbcCallSite> sites;
            try
            {
                sites = Extract(a, c.ToArray());
            }
            catch (AbcFormatException e)
            {
                error = "threw " + e.Message;
                return false;
            }

            var succ = new List<int>[n];
            for (int i = 0; i < n; i++)
                succ[i] = kind[i] switch
                {
                    0 or 3 => [],
                    5 => [.. new[] { i + 1, target[i], (target[i] + 1) % n }.Distinct()],
                    1 => [target[i]],
                    _ => [.. new[] { target[i], i + 1 }.Distinct()],
                };
            var reach = Reachable(succ, 0, -1);
            bool Exits(int from, int removed)
            {
                if (from == removed)
                    return false;
                var seen = new HashSet<int>();
                var stack = new Stack<int>([from]);
                while (stack.Count > 0)
                {
                    int b = stack.Pop();
                    if (b == removed || !seen.Add(b))
                        continue;
                    if (succ[b].Count == 0)
                        return true;
                    foreach (int s in succ[b])
                        stack.Push(s);
                }
                return false;
            }

            foreach (int y in reach)
            {
                var site = sites.SingleOrDefault(s => (string?)s.Arguments[0].Value.Literal == "B" + y);
                if (site is null)
                {
                    error = $"no site for B{y}";
                    return false;
                }
                bool unknown = HasUnknown(site.Guards);
                checkedBlocks++;
                if (!Exits(y, -1))
                {
                    if (!unknown)
                    {
                        error = $"B{y} cannot return but has no unknown guard: {Show(site.Guards)}";
                        return false;
                    }
                    continue;
                }
                if (unknown)
                {
                    unknownBlocks++;
                    continue;
                }
                bool onAllPaths = !Exits(0, y);
                if (site.Guards.Count == 0 && !onAllPaths)
                {
                    error = $"B{y} UNGUARDED but some path to a return avoids it";
                    return false;
                }
                if (site.Guards.Count > 0 && onAllPaths)
                    overGuards++;
                foreach (var path in Paths(succ, 0, y, 2))
                    if (!Satisfied(site.Guards, path, kind, target))
                    {
                        error = $"B{y} guards {Show(site.Guards)} violated by path {string.Join(">", path)}";
                        return false;
                    }
            }
            return true;
        }

        [Fact]
        public void GuardsOf_AnyOrderOfAskingForTheBlocks_GivesTheSameGuards()
        {
            var rng = new Random(777);
            for (int round = 0; round < 300; round++)
            {
                int n = rng.Next(3, 10);
                var successors = Enumerable.Range(0, n).Select(i => (IReadOnlyList<int>)(rng.Next(5) == 0 ? [] : Enumerable.Range(0, rng.Next(1, 3)).Select(_ => rng.Next(n)).Distinct().ToList())).ToList();
                var branches = successors.Select((s, i) => s.Count == 2 ? new AbcBranch(new AbcCondition(AbcCondition.Truthy, new AbcSiteValue(AbcSiteValueKind.Parameter, $"${i}"), null), true, s[0], s[1]) : null).ToList();
                var tree = new AbcDominatorTree(successors, [0]);
                var ascending = new AbcGuardAnalysis(successors, branches, tree, int.MaxValue);
                var shuffled = new AbcGuardAnalysis(successors, branches, tree, int.MaxValue);

                var expected = Enumerable.Range(0, n).Select(i => Show(ascending.GuardsOf(i))).ToList();
                var order = Enumerable.Range(0, n).OrderBy(_ => rng.Next()).ToList();
                var actual = new string[n];
                foreach (int i in order)
                    actual[i] = Show(shuffled.GuardsOf(i));

                Assert.Equal(expected, actual);
            }
        }

        [Fact]
        public void MethodWithMoreBlocksThanTheLimit_IsRejectedNamingTheMethod()
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            for (int i = 0; i < AbcLiteralFlow.MaxBlocksPerMethod / 2 + 1; i++)
            {
                c.GetLocal(1);
                int skip = c.IfFalse();
                Call(a, c, "x");
                c.Here(skip);
            }
            c.ReturnVoid();

            var thrown = Assert.Throws<AbcFormatException>(() => Extract(a, c.ToArray()));

            Assert.Contains("Pkg.Widget.onPress", thrown.Message);
            Assert.Contains("basic blocks", thrown.Message);
        }

        private static string Show(IEnumerable<AbcGuard> guards) =>
            string.Join(" & ", guards.Select(g => g.AnyOf is { } any ? "any(" + string.Join(" | ", any.Select(Show)) + ")" : g.UnknownReason is { } r ? "?" + r : g.Condition!.Left.Source + "=" + g.WhenTrue));

        private static bool HasUnknown(IEnumerable<AbcGuard> guards) =>
            guards.Any(g => g.UnknownReason is not null || (g.AnyOf?.Any(HasUnknown) ?? false));

        private static HashSet<int> Reachable(List<int>[] succ, int from, int removed)
        {
            var seen = new HashSet<int>();
            var stack = new Stack<int>([from]);
            while (stack.Count > 0)
            {
                int b = stack.Pop();
                if (b == removed || !seen.Add(b))
                    continue;
                foreach (int s in succ[b])
                    stack.Push(s);
            }
            return seen;
        }

        private static List<List<int>> Paths(List<int>[] succ, int from, int to, int maxVisits)
        {
            var visits = new int[succ.Length];
            var path = new List<int>();
            var results = new List<List<int>>();
            void Walk(int b)
            {
                if (visits[b] >= maxVisits || results.Count > 2000)
                    return;
                visits[b]++;
                path.Add(b);
                if (b == to)
                    results.Add([.. path]);
                else
                    foreach (int s in succ[b])
                        Walk(s);
                path.RemoveAt(path.Count - 1);
                visits[b]--;
            }
            Walk(from);
            return results;
        }

        private static bool Satisfied(IEnumerable<AbcGuard> guards, List<int> path, int[] kind, int[] target) =>
            guards.All(g => Satisfied(g, path, kind, target));

        private static bool Satisfied(AbcGuard guard, List<int> path, int[] kind, int[] target)
        {
            if (guard.AnyOf is { } alternatives)
                return alternatives.Any(alt => Satisfied(alt, path, kind, target));
            int block = int.Parse(guard.Condition!.Left.Source[1..], System.Globalization.CultureInfo.InvariantCulture);
            for (int k = 0; k + 1 < path.Count; k++)
            {
                if (path[k] != block)
                    continue;
                bool jumpTaken = path[k + 1] == target[block];
                bool fallthrough = path[k + 1] == block + 1;
                if (jumpTaken && fallthrough)
                    continue;
                bool value = jumpTaken ? kind[block] == 4 : kind[block] != 4;
                if (value == guard.WhenTrue)
                    return true;
            }
            return false;
        }
    }
}



