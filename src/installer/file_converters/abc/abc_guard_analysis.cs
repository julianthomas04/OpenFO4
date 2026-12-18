namespace AssetConverter.Abc
{
    /// <summary>The conditional branch that ends a block: what it tests, whether it jumps when the test is true, and its two successors.</summary>
    internal sealed record AbcBranch(AbcCondition Condition, bool TakenWhenTrue, int Taken, int Fallthrough);

    /// <summary>
    /// The conditions that must hold for a block to run, from control dependence: a block depends on the edge of a branch when every path
    /// from that edge reaches the block but the branch's other paths may miss it. A block that depends on one edge needs that edge's
    /// condition and those of the branch's own block; one that depends on several edges runs by any of them (<c>a || b</c>), stated as
    /// <see cref="AbcGuard.Either"/>. What the analysis cannot derive (a multi-way branch, an exception handler, a loop whose body
    /// runs before its test, code that never returns) is an <see cref="AbcGuard.Unknown"/> guard, never an empty list.
    /// The post-dominator tree is built once, so every block's guards cost the blocks they depend on.
    /// </summary>
    /// <param name="successors">The distinct successor blocks of each block.</param>
    /// <param name="branches">The conditional branch ending each block, or <c>null</c> for a block that does not end in one.</param>
    /// <param name="dominators">The blocks that dominate each block, itself included.</param>
    /// <param name="handlers">The blocks control enters when an exception is caught.</param>
    internal sealed class AbcGuardAnalysis(
        IReadOnlyList<IReadOnlyList<int>> successors, IReadOnlyList<AbcBranch?> branches, IReadOnlyList<IReadOnlySet<int>> dominators, IReadOnlyList<int> handlers)
    {
        private const int NoBlock = -1;
        private readonly Lazy<(int[] PostDominator, List<(int Branch, int Successor)>[] Dependences)> _dependence = new(() => Dependences(successors));
        private readonly Dictionary<int, IReadOnlyList<AbcGuard>> _guards = [];
        private readonly HashSet<int> _inProgress = [];

        /// <summary>The guards of the code that runs after the edges <paramref name="path"/> were taken, each edge a block and its successor (<c>-1</c> for a handler's entry).</summary>
        public IReadOnlyList<AbcGuard> GuardsOfPath(IEnumerable<(int From, int To)> path) =>
            path.SelectMany(edge => edge.From == NoBlock ? [AbcGuard.Unknown("in an exception handler")] : GuardsOf(edge.From).Concat(GuardsOfEdge(edge.From, edge.To))).Distinct().ToList();

        public IReadOnlyList<AbcGuard> GuardsOf(int block)
        {
            if (_guards.TryGetValue(block, out IReadOnlyList<AbcGuard>? known))
                return known;
            if (!_inProgress.Add(block))
                return [AbcGuard.Unknown("its guards depend on themselves")];
            List<AbcGuard> guards = Derive(block);
            _inProgress.Remove(block);
            return _guards[block] = guards;
        }

        private List<AbcGuard> Derive(int block)
        {
            if (handlers.Any(handler => dominators[block].Contains(handler)))
                return [AbcGuard.Unknown("in an exception handler")];
            (int[] postDominator, var dependences) = _dependence.Value;
            if (postDominator[block] == NoBlock)
                return [AbcGuard.Unknown("no path from it leads to a return")];
            var alternatives = dependences[block].Where(edge => edge.Branch != block).Select(Alternative).ToList();
            return alternatives.Count switch
            {
                0 => [],
                1 => alternatives[0],
                _ => [AbcGuard.Either(alternatives)],
            };
        }

        private List<AbcGuard> Alternative((int Branch, int Successor) edge) =>
            dominators[edge.Branch].Contains(edge.Successor)
                ? [AbcGuard.Unknown("a loop whose body runs before its test")]
                : [.. GuardsOf(edge.Branch), .. GuardsOfEdge(edge.Branch, edge.Successor)];

        private List<AbcGuard> GuardsOfEdge(int from, int to) =>
            successors[from].Count < 2 ? []
            : branches[from] is { } branch ? [new AbcGuard(branch.Condition, (to == branch.Taken) == branch.TakenWhenTrue)]
            : [AbcGuard.Unknown("a multi-way branch")];

        /// <summary>The immediate post-dominator of each block (<c>-1</c> for one that cannot return) and the branch edges each block depends on.</summary>
        private static (int[] PostDominator, List<(int Branch, int Successor)>[] Dependences) Dependences(IReadOnlyList<IReadOnlyList<int>> successors)
        {
            int exit = successors.Count;
            var forward = successors.Select(s => s.Count == 0 ? [exit] : s.ToList()).Append([]).ToList();
            var reverse = forward.Select(_ => new List<int>()).ToList();
            for (int block = 0; block <= exit; block++)
                foreach (int successor in forward[block])
                    reverse[successor].Add(block);

            int[] postDominator = ImmediatePostDominators(forward, reverse, exit);
            var dependences = successors.Select(_ => new List<(int, int)>()).ToArray();
            for (int branch = 0; branch < exit; branch++)
            {
                if (successors[branch].Count < 2 || postDominator[branch] == NoBlock)
                    continue;
                foreach (int successor in successors[branch])
                    for (int block = successor; block != postDominator[branch] && block != exit && block != NoBlock; block = postDominator[block])
                        dependences[block].Add((branch, successor));
            }
            return (postDominator[..exit], dependences);
        }

        /// <summary>The iterative dominator algorithm of Cooper, Harvey and Kennedy over the reversed graph, rooted at the exit.</summary>
        private static int[] ImmediatePostDominators(List<List<int>> forward, List<List<int>> reverse, int exit)
        {
            var order = new List<int>();
            var visited = new bool[forward.Count];
            var pending = new Stack<(int Node, int Next)>();
            pending.Push((exit, 0));
            visited[exit] = true;
            while (pending.Count > 0)
            {
                (int node, int next) = pending.Pop();
                if (next < reverse[node].Count)
                {
                    pending.Push((node, next + 1));
                    int child = reverse[node][next];
                    if (!visited[child])
                    {
                        visited[child] = true;
                        pending.Push((child, 0));
                    }
                }
                else
                    order.Add(node);
            }

            var number = new int[forward.Count];
            for (int i = 0; i < order.Count; i++)
                number[order[i]] = i;
            var postDominator = Enumerable.Repeat(NoBlock, forward.Count).ToArray();
            postDominator[exit] = exit;
            for (bool changed = true; changed;)
            {
                changed = false;
                foreach (int node in Enumerable.Reverse(order).Skip(1))
                {
                    var known = forward[node].Where(successor => postDominator[successor] != NoBlock).ToList();
                    int candidate = known.Aggregate((a, b) => Intersect(a, b, postDominator, number));
                    if (postDominator[node] != candidate)
                    {
                        postDominator[node] = candidate;
                        changed = true;
                    }
                }
            }
            return postDominator;
        }

        private static int Intersect(int a, int b, int[] postDominator, int[] number)
        {
            while (a != b)
            {
                while (number[a] < number[b])
                    a = postDominator[a];
                while (number[b] < number[a])
                    b = postDominator[b];
            }
            return a;
        }
    }
}
