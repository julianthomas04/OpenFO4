using System.Globalization;
using AssetConverter.Abc;
using Xunit;

namespace InstallerTests
{
    public sealed class AbcExceptionHandlerTests
    {
        private const string HandlerReason = "method has exception handlers";
        private const string Method = "Pkg.Widget.onPress";
        private const int Locals = 5;

        private enum Op { Set2, Set3, Kill2, Kill3, DupBoth, SwapSet2, RegSwap, Copy23, Copy32, Inc2, Fold2, Count }

        private sealed record Model(int N, int Normal, int[] Kind, int[] Target, Op[][] Ops, string[][] Text, (int From, int To, int Handler)[] Ranges);

        private sealed record Visit(List<(int Block, bool Via)> Path, object? R2);

        private static string? Norm(object? v) => v switch
        {
            null => null,
            string s => "S:" + s,
            _ => "N:" + Convert.ToDouble(v, CultureInfo.InvariantCulture).ToString("R", CultureInfo.InvariantCulture),
        };

        private static (object? R2, object? R3) Apply(Op op, string text, object? r2, object? r3) => op switch
        {
            Op.Set2 => (text, r3),
            Op.Set3 => (r2, text),
            Op.Kill2 => (null, r3),
            Op.Kill3 => (r2, null),
            Op.DupBoth => (text, text),
            Op.SwapSet2 => (text, r3),
            Op.RegSwap => (r3, r2),
            Op.Copy23 => (r3, r3),
            Op.Copy32 => (r2, r2),
            Op.Inc2 => (null, r3),
            Op.Fold2 => (text + text, r3),
            _ => (r2, r3),
        };

        private static void Emit(AbcBuilder a, AbcCode c, Op op, string text)
        {
            switch (op)
            {
                case Op.Set2: c.PushString(a.String(text)).Op(0x63, 2); break;
                case Op.Set3: c.PushString(a.String(text)).Op(0x63, 3); break;
                case Op.Kill2: c.Op(0x08, 2); break;
                case Op.Kill3: c.Op(0x08, 3); break;
                case Op.DupBoth: c.PushString(a.String(text)).Op(0x2A).Op(0x63, 2).Op(0x63, 3); break;
                case Op.SwapSet2: c.GetLocal(3).PushString(a.String(text)).Op(0x2B).Op(0x63, 3).Op(0x63, 2); break;
                case Op.RegSwap: c.GetLocal(2).GetLocal(3).Op(0x63, 2).Op(0x63, 3); break;
                case Op.Copy23: c.GetLocal(3).Op(0x2A).Op(0x63, 2).Op(0x63, 3); break;
                case Op.Copy32: c.GetLocal(2).Op(0x2A).Op(0x63, 3).Op(0x63, 2); break;
                case Op.Inc2: c.Op(0x92, 2); break;
                case Op.Fold2: c.PushString(a.String(text)).PushString(a.String(text)).Add().Op(0x63, 2); break;
            }
        }

        private static (byte[] Code, int[] Begin) Build(AbcBuilder a, Model m, int[] begin)
        {
            var c = new AbcCode().GetLocal0().PushScope();
            var next = new int[m.N + 1];
            var handles = new int[m.N];
            for (int i = 0; i < m.N; i++)
            {
                next[i] = i == 0 ? 0 : c.Offset;
                c.Label();
                if (i >= m.Normal)
                    c.Pop();
                for (int k = 0; k < m.Ops[i].Length; k++)
                    Emit(a, c, m.Ops[i][k], m.Text[i][k]);
                c.GetLex(a.Name("Ext")).PushString(a.String("B" + i)).GetLocal(2).CallPropVoid(a.Name("call"), 2);
                switch (m.Kind[i])
                {
                    case 0: c.ReturnVoid(); break;
                    case 1: handles[i] = c.Jump(); break;
                    case 2: c.GetLocal0().GetProperty(a.Name("c" + i)); handles[i] = c.IfFalse(); break;
                    case 4: c.GetLocal0().GetProperty(a.Name("c" + i)); handles[i] = c.IfTrue(); break;
                    case 3: c.PushNull().Throw(); break;
                    case 5:
                        {
                            c.GetLocal(1);
                            int at = c.Offset;
                            int Rel(int t) => begin[t] - at;
                            byte[] S24(int v) => [(byte)v, (byte)(v >> 8), (byte)(v >> 16)];
                            c.Raw(0x1B).Raw(S24(Rel(i + 1 < m.N ? i + 1 : 0))).Raw(1).Raw(S24(Rel(m.Target[i]))).Raw(S24(Rel((m.Target[i] + 1) % m.Normal)));
                            break;
                        }
                }
            }
            next[m.N] = c.Offset;
            for (int i = 0; i < m.N; i++)
                if (m.Kind[i] is 1 or 2 or 4)
                    c.HereAt(handles[i], begin[m.Target[i]]);
            return (c.ToArray(), next);
        }

        private static Model Generate(Random rng, int maxHandlers = 3)
        {
            int normal = rng.Next(3, 8);
            int handlers = rng.Next(0, maxHandlers);
            int n = normal + handlers;
            var kind = new int[n];
            var target = new int[n];
            var ops = new Op[n][];
            var text = new string[n][];
            for (int i = 0; i < n; i++)
            {
                bool isHandler = i >= normal;
                kind[i] = isHandler ? new[] { 0, 1, 3 }[rng.Next(3)] : rng.Next(6);
                if (!isHandler && i == normal - 1 && kind[i] is 2 or 4 or 5)
                    kind[i] = rng.Next(3) == 0 ? 3 : rng.Next(2);
                target[i] = rng.Next(normal);
                int count = rng.Next(0, 3);
                ops[i] = Enumerable.Range(0, count).Select(_ => (Op)rng.Next((int)Op.Count)).ToArray();
                text[i] = Enumerable.Range(0, count).Select(k => $"v{i}_{k}").ToArray();
            }
            var ranges = new List<(int, int, int)>();
            for (int h = normal; h < n; h++)
            {
                int from = rng.Next(0, n), to = rng.Next(from, n);
                ranges.Add((from, to, h));
            }
            return new Model(n, normal, kind, target, ops, text, [.. ranges]);
        }

        private static List<int>[] Successors(Model m, bool implicitThrows)
        {
            var succ = new List<int>[m.N];
            for (int i = 0; i < m.N; i++)
            {
                succ[i] = m.Kind[i] switch
                {
                    0 or 3 => [],
                    5 => [.. new[] { i + 1, m.Target[i], (m.Target[i] + 1) % m.Normal }.Distinct()],
                    1 => [m.Target[i]],
                    _ => [.. new[] { m.Target[i], i + 1 }.Distinct()],
                };
            }
            return succ;
        }

        private static IEnumerable<int> ThrowTargets(Model m, int block, bool implicitThrows) =>
            m.Kind[block] == 3 || implicitThrows
                ? m.Ranges.Where(r => block >= r.From && block <= r.To).Select(r => r.Handler)
                : [];

        private static (IReadOnlyList<AbcCallSite> Sites, string? Error) Analyse(Model m)
        {
            var begin = new int[m.N + 1];
            (byte[] code, int[] first) = Build(new AbcBuilder(), m, begin);
            var a = new AbcBuilder();
            (code, int[] second) = Build(a, m, first);
            var exceptions = m.Ranges.Select(r => (second[r.From], second[r.To + 1], second[r.Handler])).ToArray();
            int method = a.Body(a.Method(1), code, Locals, exceptions);
            a.Class("Pkg", "Widget", 0, a.Method(), a.Method(), [new AbcMethodTraitSpec(a.Name("onPress"), method, 1)], null);
            try
            {
                return (AbcConstantExtractor.Extract([("block", AbcReader.Read(a.Build()))], "Test").CallSites[Method], null);
            }
            catch (AbcFormatException e)
            {
                return ([], e.Message);
            }
        }

        private static Dictionary<int, List<Visit>> Enumerate(Model m, List<int>[] succ, bool implicitThrows)
        {
            var visits = new Dictionary<int, List<Visit>>();
            var count = new int[m.N];
            var path = new List<(int, bool)>();
            int budget = 60000;
            void Walk(int b, bool via, object? r2, object? r3)
            {
                if (count[b] >= 2 || budget-- <= 0)
                    return;
                count[b]++;
                path.Add((b, via));
                for (int k = 0; k < m.Ops[b].Length; k++)
                    (r2, r3) = Apply(m.Ops[b][k], m.Text[b][k], r2, r3);
                if (!visits.TryGetValue(b, out var list))
                    visits[b] = list = [];
                if (list.Count < 400)
                    list.Add(new Visit([.. path], r2));
                foreach (int s in succ[b])
                    Walk(s, false, r2, r3);
                foreach (int h in ThrowTargets(m, b, implicitThrows))
                    Walk(h, true, null, null);
                path.RemoveAt(path.Count - 1);
                count[b]--;
            }
            Walk(0, false, null, null);
            return visits;
        }

        private static bool Exits(Model m, List<int>[] succ, bool implicitThrows, int from, int removed)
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
                if (m.Kind[b] == 0 || (m.Kind[b] == 3 && !ThrowTargets(m, b, implicitThrows).Any()))
                    return true;
                foreach (int s in succ[b])
                    stack.Push(s);
                foreach (int h in ThrowTargets(m, b, implicitThrows))
                    stack.Push(h);
            }
            return false;
        }

        private static string Describe(Model m) =>
            $"N={m.N} normal={m.Normal} kind=[{string.Join(",", m.Kind)}] target=[{string.Join(",", m.Target)}] ops=[{string.Join(";", m.Ops.Select(o => string.Join("/", o)))}] ranges=[{string.Join(";", m.Ranges)}]";

        private static bool Satisfied(AbcGuard guard, List<(int Block, bool Via)> path, Model m)
        {
            if (guard.AnyOf is { } alternatives)
                return alternatives.Any(alt => alt.All(g => Satisfied(g, path, m)));
            if (guard.UnknownReason is not null)
                return true;
            int block = int.Parse(guard.Condition!.Left.Source[1..], CultureInfo.InvariantCulture);
            for (int k = 0; k + 1 < path.Count; k++)
            {
                if (path[k].Block != block || path[k + 1].Via)
                    continue;
                bool jumpTaken = path[k + 1].Block == m.Target[block];
                bool fallthrough = path[k + 1].Block == block + 1;
                if (jumpTaken && fallthrough)
                    continue;
                bool value = jumpTaken ? m.Kind[block] == 4 : m.Kind[block] != 4;
                if (value == guard.WhenTrue)
                    return true;
            }
            return false;
        }

        private static bool HasUnknown(IEnumerable<AbcGuard> guards) => guards.Any(g => g.UnknownReason is not null || (g.AnyOf?.Any(alt => HasUnknown(alt)) ?? false));

        private static string Show(IEnumerable<AbcGuard> guards) =>
            string.Join(" & ", guards.Select(g => g.AnyOf is { } any ? "any(" + string.Join(" | ", any.Select(Show)) + ")" : g.UnknownReason is { } r ? "?" + r : g.Condition!.Left.Source + "=" + g.WhenTrue));

        private static bool OnlyTheHandlerUnknown(IReadOnlyList<AbcGuard> guards) =>
            guards is [{ UnknownReason: HandlerReason, Condition: null, AnyOf: null }];

        private static string? Check(Model m)
        {
            bool implicitThrows = m.Ranges.Length > 0;
            (IReadOnlyList<AbcCallSite> sites, string? error) = Analyse(m);
            if (error is not null)
                return "threw " + error;
            if (implicitThrows)
            {
                foreach (AbcCallSite site in sites)
                {
                    if (!OnlyTheHandlerUnknown(site.Guards))
                        return $"guards of a handler method are {Show(site.Guards)}";
                    if (site.Arguments.SelectMany(argument => argument.Choices).FirstOrDefault(choice => !OnlyTheHandlerUnknown(choice.Guards)) is { } choice)
                        return $"choice guards of a handler method are {Show(choice.Guards)}";
                }
            }
            var succ = Successors(m, implicitThrows);
            var visits = Enumerate(m, succ, implicitThrows);
            foreach ((int y, List<Visit> list) in visits)
            {
                var site = sites.SingleOrDefault(s => (string?)s.Arguments[0].Value.Literal == "B" + y);
                if (site is null)
                    return $"no site for B{y}";
                bool unknown = HasUnknown(site.Guards);
                bool exits = Exits(m, succ, implicitThrows, y, -1);
                if (!implicitThrows)
                {
                    if (!exits)
                    {
                        if (!unknown)
                            return $"B{y} cannot return but has no unknown guard: {Show(site.Guards)}";
                    }
                    else if (!unknown)
                    {
                        if (site.Guards.Count == 0 && Exits(m, succ, implicitThrows, 0, y))
                            return $"B{y} UNGUARDED but some path to a return avoids it";
                        foreach (Visit v in list)
                            if (!site.Guards.All(g => Satisfied(g, v.Path, m)))
                                return $"B{y} guards {Show(site.Guards)} violated by path {string.Join(">", v.Path.Select(p => (p.Via ? "!" : "") + p.Block))}";
                    }
                }
                AbcSiteArgument argument = site.Arguments[1];
                if (argument.Value.Kind == AbcSiteValueKind.Literal)
                {
                    string expected = Norm(argument.Value.Literal)!;
                    foreach (Visit v in list)
                        if (Norm(v.R2) != expected)
                            return $"B{y} argument reported literal {expected} but path {string.Join(">", v.Path.Select(p => (p.Via ? "!" : "") + p.Block))} gives {Norm(v.R2) ?? "unknown"}";
                }
                else if (argument.Choices.Count > 0)
                {
                    foreach (Visit v in list)
                    {
                        string? actual = Norm(v.R2);
                        bool covered = argument.Choices.Any(choice =>
                            (choice.Value.Kind != AbcSiteValueKind.Literal || Norm(choice.Value.Literal) == actual)
                            && (choice.Value.Kind == AbcSiteValueKind.Literal ? actual is not null : true)
                            && choice.Guards.All(g => Satisfied(g, v.Path, m)));
                        if (!covered)
                            return $"B{y} argument choices [{string.Join(" | ", argument.Choices.Select(ch => ch.Value.Source + " when " + Show(ch.Guards)))}] do not cover {actual ?? "unknown"} on path {string.Join(">", v.Path.Select(p => (p.Via ? "!" : "") + p.Block))}";
                    }
                }
            }
            return null;
        }

        private static void AssertNoFailures(Random rng, Func<Random, Model> generate)
        {
            var failures = new List<string>();
            for (int round = 0; round < 3000; round++)
            {
                Model m = generate(rng);
                if (Check(m) is { } failure)
                    failures.Add($"{Describe(m)} :: {failure}");
            }
            Assert.True(failures.Count == 0, $"{failures.Count} failures, first:\n{string.Join("\n", failures.Take(6))}");
        }

        [Fact]
        public void RandomMethodsWithoutHandlers_GuardsAndArgumentsAreSound() => AssertNoFailures(new Random(99), rng => Generate(rng, 1));

        [Fact]
        public void RandomMethodsWithHandlers_EveryGuardIsUnknownAndArgumentsAreSound() =>
            AssertNoFailures(new Random(100), GenerateWithHandlers);

        private static Model GenerateWithHandlers(Random rng)
        {
            Model m;
            do
                m = Generate(rng);
            while (m.Ranges.Length == 0);
            return m;
        }

        private static IReadOnlyList<AbcCallSite> Extract(AbcBuilder abc, byte[] code, int locals = 5, (int From, int To, int Target)[]? exceptions = null)
        {
            int method = abc.Body(abc.Method(1), code, locals, exceptions);
            abc.Class("Pkg", "Widget", 0, abc.Method(), abc.Method(), [new AbcMethodTraitSpec(abc.Name("onPress"), method, 1)], null);
            return AbcConstantExtractor.Extract([("block", AbcReader.Read(abc.Build()))], "Test").CallSites[Method];
        }

        private static AbcCode Call(AbcBuilder a, AbcCode c, string text) =>
            c.GetLex(a.Name("Ext")).PushString(a.String(text)).CallPropVoid(a.Name("call"), 1);

        [Fact]
        public void MethodWithHandlerWhoseLoopHeadIsTheEntry_HasOnlyTheHandlerGuard()
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            c.Label();
            Call(a, c, "head");
            c.GetLocal(1);
            c.HereAt(c.IfTrue(), 0);
            int body = c.Offset;
            Call(a, c, "body");
            c.GetLocal(1);
            c.HereAt(c.IfFalse(), 0);
            c.ReturnVoid();
            int handler = c.Offset;
            c.Pop();
            c.JumpTo(body);
            var sites = Extract(a, c.ToArray(), exceptions: [(0, body, handler)]);
            var head = sites.Single(s => (string?)s.Arguments[0].Value.Literal == "head");
            Assert.True(OnlyTheHandlerUnknown(head.Guards), Show(head.Guards));
        }

        [Fact]
        public void CallInATryBodyWhoseHandlerReturns_HasOnlyTheHandlerGuard()
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            c.Label();
            Call(a, c, "first");
            c.GetLocal(1);
            c.HereAt(c.IfTrue(), 0);
            int second = c.Offset;
            Call(a, c, "second");
            c.GetLocal(1);
            c.HereAt(c.IfFalse(), 0);
            c.PushNull().Throw();
            int handler = c.Offset;
            c.Pop().ReturnVoid();
            var sites = Extract(a, c.ToArray(), exceptions: [(0, second, handler)]);
            Assert.True(OnlyTheHandlerUnknown(sites.Single(s => (string?)s.Arguments[0].Value.Literal == "second").Guards));
        }
        [Fact]
        public void JoinReachedByAConditionAndByAHandler_HasOnlyTheHandlerGuard()
        {
            var a = new AbcBuilder();
            var c = new AbcCode().GetLocal0().PushScope();
            int from = c.Offset;
            c.GetLocal(1);
            int skip = c.IfFalse();
            c.ReturnVoid();
            int to = c.Offset;
            c.Here(skip);
            int join = c.Offset;
            Call(a, c, "join");
            c.ReturnVoid();
            int handler = c.Offset;
            c.Pop();
            c.JumpTo(join);
            var sites = Extract(a, c.ToArray(), exceptions: [(from, to, handler)]);
            Assert.True(OnlyTheHandlerUnknown(sites.Single().Guards), Show(sites.Single().Guards));
        }
    }
}
