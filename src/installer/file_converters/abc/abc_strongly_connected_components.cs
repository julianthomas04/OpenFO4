namespace AssetConverter.Abc
{
    /// <summary>The strongly connected components of a directed graph.</summary>
    internal static class AbcStronglyConnectedComponents
    {
        private const int None = -1;

        /// <summary>Tarjan's algorithm, iterative; the components come out dependencies first.</summary>
        public static List<List<int>> Of(IReadOnlyList<IReadOnlyList<int>> dependsOn)
        {
            int count = dependsOn.Count;
            var index = Enumerable.Repeat(None, count).ToArray();
            var low = new int[count];
            var onStack = new bool[count];
            var stack = new Stack<int>();
            var components = new List<List<int>>();
            int next = 0;
            for (int root = 0; root < count; root++)
            {
                if (index[root] != None)
                    continue;
                var pending = new Stack<(int Node, int Edge)>();
                pending.Push((root, 0));
                while (pending.Count > 0)
                {
                    (int node, int edge) = pending.Pop();
                    if (edge == 0)
                    {
                        index[node] = low[node] = next++;
                        stack.Push(node);
                        onStack[node] = true;
                    }
                    if (edge < dependsOn[node].Count)
                    {
                        pending.Push((node, edge + 1));
                        int child = dependsOn[node][edge];
                        if (index[child] == None)
                            pending.Push((child, 0));
                        else if (onStack[child])
                            low[node] = Math.Min(low[node], index[child]);
                        continue;
                    }
                    if (low[node] == index[node])
                        components.Add(PopComponent(stack, onStack, node));
                    if (pending.Count > 0)
                        low[pending.Peek().Node] = Math.Min(low[pending.Peek().Node], low[node]);
                }
            }
            return components;
        }

        private static List<int> PopComponent(Stack<int> stack, bool[] onStack, int root)
        {
            var component = new List<int>();
            int member;
            do
            {
                member = stack.Pop();
                onStack[member] = false;
                component.Add(member);
            }
            while (member != root);
            return component;
        }
    }
}
