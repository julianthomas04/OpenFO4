namespace AssetConverter.Abc
{
    /// <summary>
    /// The dominator tree of a graph with several roots, built with the iterative algorithm of Cooper, Harvey and Kennedy over a virtual
    /// root that leads to every root. A node dominates another when every path from a root to it passes through the first; a root
    /// dominates only what no other root, and no path avoiding it, reaches. Memory and answer time do not grow with the square of the
    /// nodes: each node stores its immediate dominator and its interval in a depth-first numbering of the tree.
    /// </summary>
    internal sealed class AbcDominatorTree
    {
        private const int None = -1;
        private readonly int[] _immediate;
        private readonly int[] _enter;
        private readonly int[] _leave;
        private readonly int[] _depth;

        public AbcDominatorTree(IReadOnlyList<IReadOnlyList<int>> successors, IReadOnlyList<int> roots)
        {
            int count = successors.Count;
            var forward = successors.Select(s => s.ToList()).Append([.. roots]).ToList();
            var reverse = forward.Select(_ => new List<int>()).ToList();
            for (int node = 0; node <= count; node++)
                foreach (int successor in forward[node])
                    reverse[successor].Add(node);

            List<int> order = PostOrder(forward, count);
            var number = Enumerable.Repeat(None, count + 1).ToArray();
            for (int i = 0; i < order.Count; i++)
                number[order[i]] = i;
            var immediate = Enumerable.Repeat(None, count + 1).ToArray();
            immediate[count] = count;
            for (bool changed = true; changed;)
            {
                changed = false;
                foreach (int node in Enumerable.Reverse(order).Skip(1))
                {
                    int candidate = reverse[node].Where(p => immediate[p] != None).Aggregate((a, b) => Intersect(a, b, immediate, number));
                    if (immediate[node] != candidate)
                    {
                        immediate[node] = candidate;
                        changed = true;
                    }
                }
            }

            _immediate = [.. immediate[..count].Select(dominator => dominator == count ? None : dominator)];
            (_enter, _leave, _depth) = Intervals(immediate, count);
        }

        public bool IsReachable(int node) => _enter[node] != None;

        /// <summary>The nearest node that strictly dominates <paramref name="node"/>; <c>-1</c> for a root or a node no root reaches.</summary>
        public int ImmediateDominator(int node) => _immediate[node];

        /// <summary>How many nodes strictly dominate <paramref name="node"/>; <c>-1</c> for a node no root reaches.</summary>
        public int Depth(int node) => _depth[node];

        /// <summary>Whether <paramref name="dominator"/> dominates <paramref name="node"/> (every node dominates itself).</summary>
        public bool Dominates(int dominator, int node) =>
            IsReachable(dominator) && IsReachable(node) && _enter[dominator] <= _enter[node] && _leave[node] <= _leave[dominator];

        private static List<int> PostOrder(List<List<int>> forward, int root)
        {
            var order = new List<int>();
            var visited = new bool[forward.Count];
            var pending = new Stack<(int Node, int Next)>();
            visited[root] = true;
            pending.Push((root, 0));
            while (pending.Count > 0)
            {
                (int node, int next) = pending.Pop();
                if (next < forward[node].Count)
                {
                    pending.Push((node, next + 1));
                    int child = forward[node][next];
                    if (!visited[child])
                    {
                        visited[child] = true;
                        pending.Push((child, 0));
                    }
                }
                else
                    order.Add(node);
            }
            return order;
        }

        private static int Intersect(int a, int b, int[] immediate, int[] number)
        {
            while (a != b)
            {
                while (number[a] < number[b])
                    a = immediate[a];
                while (number[b] < number[a])
                    b = immediate[b];
            }
            return a;
        }

        private static (int[] Enter, int[] Leave, int[] Depth) Intervals(int[] immediate, int count)
        {
            var children = Enumerable.Range(0, count + 1).Select(_ => new List<int>()).ToList();
            for (int node = 0; node < count; node++)
                if (immediate[node] != None)
                    children[immediate[node]].Add(node);

            var enter = Enumerable.Repeat(None, count + 1).ToArray();
            var leave = new int[count + 1];
            var depth = Enumerable.Repeat(None, count + 1).ToArray();
            int clock = 0;
            var pending = new Stack<(int Node, int Next)>();
            enter[count] = clock++;
            depth[count] = -1;
            pending.Push((count, 0));
            while (pending.Count > 0)
            {
                (int node, int next) = pending.Pop();
                if (next < children[node].Count)
                {
                    pending.Push((node, next + 1));
                    int child = children[node][next];
                    enter[child] = clock++;
                    depth[child] = depth[node] + 1;
                    pending.Push((child, 0));
                }
                else
                    leave[node] = clock++;
            }
            return (enter[..count], leave[..count], depth[..count]);
        }
    }
}
