namespace AssetConverter.Abc
{
    /// <summary>The conditional branch that ends a block: what it tests, whether it jumps when the test is true, and its two successors.</summary>
    internal sealed record AbcBranch(AbcCondition Condition, bool TakenWhenTrue, int Taken, int Fallthrough);

    /// <summary>
    /// The branch conditions guarding each block of a control-flow graph. An edge guards the code it alone leads to: a block with
    /// another way in (the join after an <c>if</c>) belongs to neither edge.
    /// </summary>
    /// <param name="successors">The distinct successor blocks of each block.</param>
    /// <param name="branches">The conditional branch ending each block, or <c>null</c> for a block that does not end in one.</param>
    /// <param name="dominators">The blocks that dominate each block, itself included.</param>
    internal sealed class AbcGuardAnalysis(IReadOnlyList<IReadOnlyList<int>> successors, IReadOnlyList<AbcBranch?> branches, IReadOnlyList<IReadOnlySet<int>> dominators)
    {
        private readonly List<List<int>> _predecessors = Predecessors(successors);

        /// <summary>The conditions of the branches whose one edge the block lies behind, outermost first.</summary>
        public IReadOnlyList<AbcGuard> GuardsOf(int block)
        {
            var guards = new List<(int Depth, AbcGuard Guard)>();
            for (int branch = 0; branch < branches.Count; branch++)
            {
                if (branches[branch] is not { } condition)
                    continue;
                bool onTaken = IsBehindEdge(block, branch, condition.Taken), onFallthrough = IsBehindEdge(block, branch, condition.Fallthrough);
                if (onTaken != onFallthrough)
                    guards.Add((dominators[branch].Count, new AbcGuard(condition.Condition, onTaken == condition.TakenWhenTrue)));
            }
            return guards.OrderBy(g => g.Depth).Select(g => g.Guard).ToList();
        }

        private bool IsBehindEdge(int block, int branch, int successor) =>
            _predecessors[successor].SequenceEqual([branch]) && dominators[block].Contains(successor);

        private static List<List<int>> Predecessors(IReadOnlyList<IReadOnlyList<int>> successors)
        {
            var predecessors = successors.Select(_ => new List<int>()).ToList();
            for (int block = 0; block < successors.Count; block++)
                foreach (int successor in successors[block])
                    predecessors[successor].Add(block);
            return predecessors;
        }
    }
}
