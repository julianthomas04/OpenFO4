namespace AssetConverter.Abc
{
    /// <summary>Branches nest deeper than the analysis allows; the caller names the method.</summary>
    internal sealed class AbcGuardNestingException(string message) : Exception(message);

    /// <summary>The conditional branch that ends a block: what it tests, whether it jumps when the test is true, and its two successors.</summary>
    internal sealed record AbcBranch(AbcCondition Condition, bool TakenWhenTrue, int Taken, int Fallthrough);

    /// <summary>
    /// The conditions that must hold for a block to run, from control dependence: a block depends on the edge of a branch when every path
    /// from that edge reaches the block but the branch's other paths may miss it. A block that depends on one edge needs that edge's
    /// condition and those of the branch's own block; one that depends on several edges runs by any of them (<c>a || b</c>), stated as
    /// <see cref="AbcGuard.Either"/>. What the analysis cannot derive (a multi-way branch, a loop whose body
    /// runs before its test, blocks whose guards depend on each other, code that never returns) is an <see cref="AbcGuard.Unknown"/>
    /// guard, never an empty list. Every block's guards are derived once, dependencies first, so the answer does not depend on the order
    /// in which blocks are asked for, and no recursion follows a chain of nested branches.
    /// </summary>
    internal sealed class AbcGuardAnalysis
    {
        private const int NoBlock = -1;
        private readonly IReadOnlyList<IReadOnlyList<int>> _successors;
        private readonly IReadOnlyList<AbcBranch?> _branches;
        private readonly AbcDominatorTree _dominators;
        private readonly IReadOnlyList<IReadOnlyList<AbcGuard>> _guards;
        private readonly int _maxNesting;
        private readonly Dictionary<(int From, int To), IReadOnlyList<AbcGuard>> _edgeGuards = [];
        private readonly AbcGuard[]? _everywhere;

        /// <param name="successors">The distinct successor blocks of each block.</param>
        /// <param name="branches">The conditional branch ending each block, or <c>null</c> for a block that does not end in one.</param>
        /// <param name="dominators">The dominator tree of the blocks, rooted at the entry.</param>
        /// <param name="maxNesting">The most guards one block may have; more throws <see cref="AbcGuardNestingException"/>.</param>
        public AbcGuardAnalysis(IReadOnlyList<IReadOnlyList<int>> successors, IReadOnlyList<AbcBranch?> branches, AbcDominatorTree dominators, int maxNesting)
        {
            _maxNesting = maxNesting;
            _successors = successors;
            _branches = branches;
            _dominators = dominators;
            _guards = Derive();
        }

        private AbcGuardAnalysis(int blockCount, AbcGuard everywhere)
        {
            _everywhere = [everywhere];
            _successors = [];
            _branches = [];
            _dominators = new AbcDominatorTree([], []);
            _guards = Enumerable.Repeat<IReadOnlyList<AbcGuard>>(_everywhere, blockCount).ToList();
        }

        /// <summary>
        /// An analysis that derives nothing: every block, and every path to one, has the single <paramref name="reason"/> as an unknown guard.
        /// Used for methods whose control flow the analysis does not model, such as those with exception handlers, where any instruction may throw.
        /// </summary>
        public static AbcGuardAnalysis Unanalysed(int blockCount, string reason) => new(blockCount, AbcGuard.Unknown(reason));

        /// <summary>The guards of the code that runs after the edges <paramref name="path"/> were taken, each edge a block and its successor (<c>-1</c> for the entry of the method, which runs unconditionally).</summary>
        public IReadOnlyList<AbcGuard> GuardsOfPath(IEnumerable<(int From, int To)> path) =>
            _everywhere?.ToList() ?? WithoutRepeats(path.Where(edge => edge.From != NoBlock).SelectMany(edge => GuardsOf(edge.From).Concat(GuardsOfEdge(edge.From, edge.To))));

        /// <summary>
        /// Drops a guard that repeats an earlier one. A guard with a part that could not be described is a repeat only when it is the very guard
        /// derived before: two branches whose conditions both read <c>?</c> are two conditions, and keeping one would make the code look less
        /// conditional than it is.
        /// </summary>
        private static List<AbcGuard> WithoutRepeats(IEnumerable<AbcGuard> guards)
        {
            var seenByValue = new HashSet<AbcGuard>();
            var seenByReference = new HashSet<AbcGuard>(ReferenceEqualityComparer.Instance);
            return guards.Where(guard => guard.TestsSomethingUndescribed ? seenByReference.Add(guard) : seenByValue.Add(guard)).ToList();
        }

        public IReadOnlyList<AbcGuard> GuardsOf(int block) => _guards[block];

        private IReadOnlyList<AbcGuard> GuardsOfEdge(int from, int to)
        {
            if (!_edgeGuards.TryGetValue((from, to), out IReadOnlyList<AbcGuard>? guards))
                _edgeGuards[(from, to)] = guards = DeriveEdgeGuards(from, to);
            return guards;
        }

        private IReadOnlyList<AbcGuard> DeriveEdgeGuards(int from, int to) =>
            _successors[from].Count < 2 ? []
            : _branches[from] is { } branch ? [new AbcGuard(branch.Condition, (to == branch.Taken) == branch.TakenWhenTrue)]
            : [AbcGuard.Unknown("a multi-way branch")];

        private IReadOnlyList<AbcGuard>[] Derive()
        {
            int count = _successors.Count;
            AbcDominatorTree postDominators = PostDominators();
            var dependences = ControlDependences(postDominators);
            var fixedGuards = new IReadOnlyList<AbcGuard>?[count];
            var edges = new List<(int Branch, int Successor)>[count];
            var dependsOn = new List<int>[count];
            for (int block = 0; block < count; block++)
            {
                fixedGuards[block] = !postDominators.IsReachable(block) ? [AbcGuard.Unknown("no path from it leads to a return")] : null;
                edges[block] = fixedGuards[block] is null ? dependences[block].Where(edge => edge.Branch != block).ToList() : [];
                dependsOn[block] = edges[block].Where(edge => !RunsBeforeItsTest(edge, block)).Select(edge => edge.Branch).Distinct().ToList();
            }

            var guards = new IReadOnlyList<AbcGuard>[count];
            foreach (List<int> component in AbcStronglyConnectedComponents.Of(dependsOn))
            {
                foreach (int block in component)
                    guards[block] = component.Count > 1 ? [AbcGuard.Unknown("its guards depend on those of blocks that depend on it")]
                        : fixedGuards[block] ?? Combine(edges[block], block, guards);
            }
            return guards;
        }

        private List<AbcGuard> Combine(List<(int Branch, int Successor)> edges, int block, IReadOnlyList<AbcGuard>[] guards)
        {
            var alternatives = edges.Select(edge => RunsBeforeItsTest(edge, block)
                ? [AbcGuard.Unknown("a loop whose body runs before its test")]
                : (IReadOnlyList<AbcGuard>)[.. guards[edge.Branch], .. GuardsOfEdge(edge.Branch, edge.Successor)]).ToList();
            List<AbcGuard> combined = alternatives.Count switch
            {
                0 => [],
                1 => [.. alternatives[0]],
                _ => [AbcGuard.Either(alternatives)],
            };
            return combined.Count > _maxNesting ? throw new AbcGuardNestingException($"branches nest more than {_maxNesting} deep around the code at block {block}.") : combined;
        }

        /// <summary>Whether the edge leads back into code that already ran before the branch tested it (a loop entered at its body, or the block dominating its own branch).</summary>
        private bool RunsBeforeItsTest((int Branch, int Successor) edge, int block) =>
            _dominators.Dominates(edge.Successor, edge.Branch) || _dominators.Dominates(block, edge.Branch);

        /// <summary>The post-dominator tree: the graph reversed and rooted at a node every block without successors leads to.</summary>
        private AbcDominatorTree PostDominators()
        {
            int exit = _successors.Count;
            var reversed = Enumerable.Range(0, exit + 1).Select(_ => new List<int>()).ToList();
            for (int block = 0; block < exit; block++)
                foreach (int successor in _successors[block].DefaultIfEmpty(exit))
                    reversed[successor].Add(block);
            return new AbcDominatorTree(reversed, [exit]);
        }

        /// <summary>The branch edges each block depends on: the blocks from an edge up the post-dominator tree to the branch's own post-dominator.</summary>
        private List<(int Branch, int Successor)>[] ControlDependences(AbcDominatorTree postDominators)
        {
            int exit = _successors.Count;
            var dependences = _successors.Select(_ => new List<(int, int)>()).ToArray();
            for (int branch = 0; branch < exit; branch++)
            {
                if (_successors[branch].Count < 2 || !postDominators.IsReachable(branch))
                    continue;
                int stop = postDominators.ImmediateDominator(branch);
                foreach (int successor in _successors[branch])
                    for (int block = successor; block != stop && block != exit && block != NoBlock; block = postDominators.ImmediateDominator(block))
                        dependences[block].Add((branch, successor));
            }
            return dependences;
        }
    }
}
