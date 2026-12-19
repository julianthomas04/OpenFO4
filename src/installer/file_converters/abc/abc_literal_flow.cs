using System.Collections.Immutable;

namespace AssetConverter.Abc
{
    /// <summary>A constant the bytecode pushes or folds: the offset of the instruction that produced it, its value and whether it was folded.</summary>
    internal sealed record AbcLiteral(int Origin, object Value, bool Folded);

    /// <summary>A constant and the consumer signature it flows into, e.g. <c>List_mc.numListItems=</c> or <c>gotoAndPlay(0)</c>.</summary>
    internal sealed record AbcLiteralUse(string Signature, AbcLiteral Literal);

    /// <summary>
    /// An assignment to a member of the method's own object or scope (<c>this.x = ...</c>, <c>x = ...</c>): the constant assigned when the
    /// value is exactly one constant, and whether the assignment runs unconditionally once the method starts.
    /// </summary>
    /// <param name="References">The qualified names an array literal lists when every element is a looked-up name (a list of references); otherwise <c>null</c>.</param>
    internal sealed record AbcMemberAssignment(string Member, AbcLiteral? Literal, bool StraightLine, IReadOnlyList<string>? References = null);

    /// <summary>An argument of a call: its description, and its constant when the argument is exactly one constant.</summary>
    internal sealed record AbcCallArgument(string Description, object? Literal);

    /// <summary>
    /// A call of a method of the method's own object or scope (<c>stop()</c>, <c>this.gotoAndPlay(5)</c>), its arguments, and whether
    /// it runs whenever the method returns.
    /// </summary>
    internal sealed record AbcOwnCall(string Method, IReadOnlyList<AbcCallArgument> Arguments, bool Unconditional);

    /// <summary>A static member (<c>scaleform.gfx.TextFieldEx.VALIGN_BOTTOM</c>) passed as a call argument, and the signature it flows into.</summary>
    /// <param name="Origin">The offset of the instruction that read the member.</param>
    internal sealed record AbcStaticUse(string Signature, int Origin, string Member);

    /// <summary>A call argument and the signature it flows into, as names.</summary>
    /// <param name="Call">The offset of the call instruction.</param>
    /// <param name="Names">The looked-up name when the argument is one plain lookup, the names when it is an array or vector literal of
    /// plain lookups (<paramref name="IsList"/>); <c>null</c> for any other argument.</param>
    /// <param name="InSequence">
    /// Whether the calls of the signature run in bytecode order whenever they run: none is in a loop, and each lies on a path from the one
    /// before it. A call that may be skipped keeps the order of the others; calls on exclusive branches (if and else) are no sequence.
    /// </param>
    internal sealed record AbcCallArgumentNames(string Signature, int Call, IReadOnlyList<string>? Names, bool IsList, bool InSequence);

    /// <param name="Closures">The method indices of the functions the method creates, in bytecode order.</param>
    /// <param name="OwnCalls">The calls of the method's own object or scope, in bytecode order.</param>
    /// <param name="StaticUses">The static members passed as call arguments; their values are known only once the movie's constants are.</param>
    /// <param name="Arguments">Every call argument, as names where it is a lookup or a literal list of lookups, in no particular order.</param>
    /// <param name="CallSites">Every call instruction that takes arguments, with the branch conditions guarding it, in bytecode order.</param>
    internal sealed record AbcMethodLiterals(
        IReadOnlyList<AbcLiteralUse> Uses, IReadOnlyList<AbcMemberAssignment> Assignments, IReadOnlyList<int> Closures, IReadOnlyList<AbcOwnCall> OwnCalls,
        IReadOnlyList<AbcStaticUse> StaticUses, IReadOnlyList<AbcCallArgumentNames> Arguments, IReadOnlyList<AbcCallSite> CallSites);

    /// <summary>
    /// Follows every constant of a method body through the operand stack to the instruction that consumes it, over all control-flow paths
    /// (a ternary's two constants both reach the assignment after it), and names that consumer by a short signature. Operators whose operands
    /// are all constants are folded with ActionScript semantics. A constant no consumer takes is reported under the signature <c>?</c>.
    /// An operand that cannot be described (an unmodelled instruction's result, paths that disagree, an over-long expression) appears in a
    /// signature as <see cref="AbcValues.Undescribable"/>, so its keys can be told apart from exact ones.
    /// </summary>
    internal static class AbcLiteralFlow
    {
        public const string Unconsumed = "?";
        private const string Unknown = "\uE000";
        private const string This = "this";
        private const string Scope = "";
        private const string ArrayLiteral = "[]";

        /// <summary>The description of a constructed vector (<c>new Vector.&lt;T&gt;(n)</c>): the applied type is described by its base alone.</summary>
        private const string VectorLiteral = "new Vector()()";
        private const int MaxDescriptionLength = 1000;
        /// <summary>
        /// The most blocks a method may have, far above the largest method of the game's interface movies (measured 18 Dec 2026). A method beyond it is rejected by name, not analysed.
        /// </summary>
        public const int MaxBlocksPerMethod = 10000;

        /// <summary>
        /// The most branches that may nest around one call, far above the deepest nesting of the game's interface movies (measured 18 Dec 2026).
        /// </summary>
        public const int MaxBranchNesting = 200;
        private const int MaxVisitsPerBlock = 64;
        private const int MaxValueDepth = 6;
        private const int MaxDecisionBlocks = 32;
        private const int WidenAfterVisits = 24;
        private const int MaxArms = 8;
        private const int MaxArmPath = 16;

        public static AbcMethodLiterals Analyze(AbcFile abc, AbcMethodBody body, string where)
        {
            IReadOnlyList<AbcInstruction> code = AbcDecoder.Decode(body.Code, where);
            var analysis = new Analysis(abc, body, code, where);
            return analysis.Run();
        }

        private sealed class FlowValue : IEquatable<FlowValue>
        {
            public static readonly FlowValue Other = new(ImmutableSortedSet<int>.Empty, true, Unknown, null, false, null);

            public FlowValue(ImmutableSortedSet<int> origins, bool maybeOther, string description, object? literal, bool folded, ImmutableArray<(string Suffix, FlowValue Value)>? parts, string? reference = null,
                ImmutableSortedSet<(int Origin, string Member)>? statics = null, string? lookup = null, string? referencedClass = null,
                AbcSiteValueKind kind = AbcSiteValueKind.Unknown, FlowValue? content = null, ImmutableList<Arm>? arms = null, bool armsLost = false)
            {
                Content = content;
                Depth = 1 + new[] { content?.Depth ?? 0, (parts ?? []).Select(p => p.Value.Depth).DefaultIfEmpty(0).Max(), (arms ?? []).Select(a => a.Value.Depth).DefaultIfEmpty(0).Max() }.Max();
                Arms = arms;
                ArmsLost = armsLost;
                Kind = kind;
                Reference = reference;
                Lookup = lookup;
                ReferencedClass = referencedClass;
                Statics = statics ?? ImmutableSortedSet<(int Origin, string Member)>.Empty;
                Origins = origins;
                MaybeOther = maybeOther;
                Description = description.Length > MaxDescriptionLength ? Unknown : description;
                Literal = literal;
                Folded = folded;
                Parts = parts;
            }

            public ImmutableSortedSet<int> Origins { get; }
            public bool MaybeOther { get; }
            public string Description { get; }

            /// <summary>Set when the value is exactly one constant on every path.</summary>
            public object? Literal { get; }
            public bool Folded { get; }
            public ImmutableArray<(string Suffix, FlowValue Value)>? Parts { get; }

            /// <summary>The qualified name when the value is exactly one looked-up name (<c>getlex</c>) on every path.</summary>
            public string? Reference { get; }

            /// <summary>The qualified name when the value is exactly one looked-up class on every path: a <see cref="Reference"/> that names a class.</summary>
            public string? ReferencedClass { get; }

            /// <summary>
            /// The name when the value is exactly one plain lookup on every path: a looked-up name (<see cref="Reference"/>), a property of
            /// the method's own object or scope, or a static member of a looked-up class (<c>Class.member</c>, by qualified class). A
            /// property of a looked-up name that is no class (<c>textField.text</c>) is a path through an instance, not a plain lookup.
            /// </summary>
            public string? Lookup { get; }

            /// <summary>The static members (<c>Class.member</c>, by qualified class) the value is on some path, with the instruction that read each.</summary>
            public ImmutableSortedSet<(int Origin, string Member)> Statics { get; }

            /// <summary>Where the value comes from, for the call sites that report a value which is not a single constant.</summary>
            public AbcSiteValueKind Kind { get; }

            /// <summary>For a read of a register: what the register held, whose description the read keeps (<c>$2</c>) so signatures do not change.</summary>
            public FlowValue? Content { get; }

            /// <summary>The values the paths that met in this one brought, each with the edges it passed; <c>null</c> when no paths met or <see cref="ArmsLost"/>.</summary>
            public ImmutableList<Arm>? Arms { get; }

            /// <summary>Set when the paths that met are too many or run in a loop to list.</summary>
            public bool ArmsLost { get; }

            /// <summary>How deeply values nest in this one (register contents, array elements, merged arms); a loop that nests a value in itself would never settle.</summary>
            public int Depth { get; }

            public bool IsPure => Literal is not null;

            /// <summary>The value with what it is lost (its description, constant, parts, contents and arms), keeping the constants and statics that may reach it.</summary>
            public FlowValue Widened() =>
                new(Origins, true, Unknown, null, false, null, null, Statics, null, null, AbcSiteValueKind.Unknown, null, null, true);

            public static FlowValue Register(string description, AbcSiteValueKind kind, FlowValue content) =>
                new(ImmutableSortedSet<int>.Empty, true, description, null, false, null, kind: kind, content: content);

            public FlowValue WithArms(ImmutableList<Arm>? arms, bool armsLost) =>
                new(Origins, MaybeOther, Description, Literal, Folded, Parts, Reference, Statics, Lookup, ReferencedClass, Kind, Content, arms, armsLost);

            public static FlowValue Described(string description, AbcSiteValueKind kind = AbcSiteValueKind.Unknown) =>
                new(ImmutableSortedSet<int>.Empty, true, description, null, false, null, kind: kind);

            /// <param name="ofClass">Whether the member is read off a looked-up class, which makes it a plain lookup.</param>
            public static FlowValue StaticMember(string description, int origin, string member, bool ofClass) =>
                new(ImmutableSortedSet<int>.Empty, true, description, null, false, null, null, ImmutableSortedSet.Create((origin, member)), ofClass ? member : null,
                    kind: AbcSiteValueKind.Property);

            public static FlowValue Referenced(string description, string qualifiedName, bool namesClass) =>
                new(ImmutableSortedSet<int>.Empty, true, description, null, false, null, qualifiedName, lookup: qualifiedName, referencedClass: namesClass ? qualifiedName : null,
                    kind: AbcSiteValueKind.Property);

            public static FlowValue OwnProperty(string name) =>
                new(ImmutableSortedSet<int>.Empty, true, name, null, false, null, lookup: name, kind: AbcSiteValueKind.Property);

            public static FlowValue Constant(int origin, object value, bool folded) =>
                new(ImmutableSortedSet.Create(origin), false, AbcValues.Describe(value), value, folded, null, kind: AbcSiteValueKind.Literal);

            public static FlowValue Composite(string description, ImmutableArray<(string, FlowValue)> parts) =>
                new(ImmutableSortedSet<int>.Empty, true, description, null, false, parts, kind: AbcSiteValueKind.Computed);

            public FlowValue Merge(FlowValue other)
            {
                if (Equals(other))
                    return this;
                var origins = Origins.Union(other.Origins);
                bool maybeOther = MaybeOther || other.MaybeOther;
                string description = Description == other.Description ? Description : Unknown;
                bool samePure = IsPure && other.IsPure && Origins.SetEquals(other.Origins) && Equals(Literal, other.Literal);
                bool sameParts = Parts is { } mine && other.Parts is { } theirs && mine.SequenceEqual(theirs);
                AbcSiteValueKind kind = samePure ? AbcSiteValueKind.Literal : Kind == other.Kind && Kind != AbcSiteValueKind.Literal ? Kind : AbcSiteValueKind.Unknown;
                return new FlowValue(origins, maybeOther, description, samePure ? Literal : null, samePure && Folded, sameParts ? Parts : null,
                    Reference == other.Reference ? Reference : null, Statics.Union(other.Statics), Lookup == other.Lookup ? Lookup : null,
                    ReferencedClass == other.ReferencedClass ? ReferencedClass : null, kind,
                    Content is { } mine2 && other.Content is { } theirs2 ? mine2.Merge(theirs2) : null);
            }

            public bool Equals(FlowValue? other) =>
                other is not null && MaybeOther == other.MaybeOther && Description == other.Description && Equals(Literal, other.Literal) && Kind == other.Kind && ArmsLost == other.ArmsLost && Equals(Content, other.Content) && ArmsEqual(Arms, other.Arms)
                && Folded == other.Folded && Reference == other.Reference && Lookup == other.Lookup && ReferencedClass == other.ReferencedClass && Origins.SetEquals(other.Origins) && Statics.SetEquals(other.Statics)
                && (Parts is { } mine ? other.Parts is { } theirs && mine.SequenceEqual(theirs) : other.Parts is null);

            private static bool ArmsEqual(ImmutableList<Arm>? mine, ImmutableList<Arm>? theirs) =>
                mine is null ? theirs is null : theirs is not null && mine.SequenceEqual(theirs);

            public override bool Equals(object? obj) => Equals(obj as FlowValue);

            public override int GetHashCode() => HashCode.Combine(Description, Origins.Count, MaybeOther);
        }

        /// <summary>A value one path brought to a merge, with the edges (block to block, -1 for the entry of a handler) it passed on the way.</summary>
        private sealed record Arm(FlowValue Value, ImmutableList<(int From, int To)> Path)
        {
            public bool Equals(Arm? other) => other is not null && Value.Equals(other.Value) && Path.SequenceEqual(other.Path);

            public override int GetHashCode() => HashCode.Combine(Value, Path.Count);
        }

        /// <summary>What a conditional branch tests, as an expression for descriptions and as a condition for call sites; the branch is taken when the test is <paramref name="TakenWhenTrue"/>.</summary>
        private sealed record BranchCondition(string Description, AbcCondition Structured, bool TakenWhenTrue);

        private sealed class Block(int start, int end)
        {
            public int Start { get; } = start;
            public int End { get; } = end;
            public List<int> Successors { get; } = [];
            public List<int> Predecessors { get; } = [];

            /// <summary>The stack control enters with from outside the flow: empty at the method's entry, the caught value at a handler.</summary>
            public ImmutableList<FlowValue>? Initial { get; set; }

            public ImmutableList<FlowValue>? Entry { get; set; }
            public ImmutableList<FlowValue>? Exit { get; set; }
            public int Visits { get; set; }
        }

        private sealed class Analysis(AbcFile abc, AbcMethodBody body, IReadOnlyList<AbcInstruction> code, string where)
        {
            private readonly Dictionary<int, int> _indexByOffset = code.Select((instruction, index) => (instruction.Offset, index)).ToDictionary(p => p.Offset, p => p.index);
            private readonly Dictionary<int, (object Value, bool Folded)> _literals = [];
            private readonly Dictionary<int, object> _originValues = [];
            private readonly HashSet<int> _internal = [];
            private readonly List<(int Origin, string Signature)> _uses = [];
            private readonly List<AbcMemberAssignment> _assignments = [];
            private readonly List<AbcOwnCall> _ownCalls = [];
            private readonly List<AbcStaticUse> _staticUses = [];
            private readonly List<(int Index, string Signature, IReadOnlyList<string>? Names, bool IsList)> _arguments = [];
            private readonly HashSet<int> _straight = [];
            private readonly int _localSlots = LocalSlots(abc, body, code);
            private readonly Dictionary<int, BranchCondition> _conditions = [];
            private readonly List<(int Index, string Callee, List<FlowValue> Arguments)> _calls = [];
            private AbcGuardAnalysis? _guards;
            private AbcDominatorTree _dominators = new([], []);
            private HashSet<int> _inCycle = [];
            private HashSet<int> _inLoop = [];
            private List<Block> _blocks = [];
            private int[] _blockOf = [];
            private bool _recording;

            public AbcMethodLiterals Run()
            {
                if (code.Count == 0)
                    return new AbcMethodLiterals([], [], [], [], [], [], []);
                List<Block> blocks = BuildBlocks();
                MarkUnconditional(blocks);
                _dominators = new AbcDominatorTree(blocks.Select(block => (IReadOnlyList<int>)block.Successors.Distinct().ToList()).ToList(),
                    Enumerable.Range(0, blocks.Count).Where(k => blocks[k].Initial is not null).ToList());
                _inCycle = BlocksInCycles(blocks);
                _inLoop = _inCycle.SelectMany(k => Enumerable.Range(blocks[k].Start, blocks[k].End - blocks[k].Start)).ToHashSet();
                _blocks = blocks;
                _blockOf = BlockOfEachInstruction(blocks, code.Count);
                Solve(blocks);
                _literals.Clear();
                _recording = true;
                foreach (Block block in blocks.Where(b => b.Entry is not null))
                    Transfer(block, block.Entry!);
                _guards = BuildGuardAnalysisOf(where);
                return new AbcMethodLiterals(CollectUses(), _assignments, Closures(), _ownCalls, [.. _staticUses.Distinct()], SequencedArguments(), CallSites());
            }

            private static int[] BlockOfEachInstruction(List<Block> blocks, int instructions)
            {
                int[] blockOf = Enumerable.Repeat(-1, instructions).ToArray();
                for (int k = 0; k < blocks.Count; k++)
                    for (int i = blocks[k].Start; i < blocks[k].End; i++)
                        blockOf[i] = k;
                return blockOf;
            }

            private List<AbcCallArgumentNames> SequencedArguments()
            {
                var sequenced = _arguments.GroupBy(a => a.Signature, StringComparer.Ordinal)
                    .Where(g => InOneSequence([.. g.Select(a => a.Index).Order()]))
                    .Select(g => g.Key).ToHashSet(StringComparer.Ordinal);
                return _arguments.Select(a => new AbcCallArgumentNames(a.Signature, code[a.Index].Offset, a.Names, a.IsList, sequenced.Contains(a.Signature))).ToList();
            }

            /// <summary>Whether the instructions, in bytecode order, run in that order whenever they run: none in a loop, each reachable from the one before.</summary>
            private bool InOneSequence(List<int> indices) =>
                indices.All(i => !_inLoop.Contains(i)) && indices.Zip(indices.Skip(1)).All(pair => Reaches(pair.First, pair.Second));

            private bool Reaches(int from, int to)
            {
                int start = _blockOf[from], target = _blockOf[to];
                if (start == target)
                    return from < to;
                var seen = new HashSet<int>();
                var pending = new Stack<int>(_blocks[start].Successors);
                while (pending.Count > 0)
                {
                    int next = pending.Pop();
                    if (next == target)
                        return true;
                    if (seen.Add(next))
                        _blocks[next].Successors.ForEach(pending.Push);
                }
                return false;
            }

            private List<AbcCallSite> CallSites() =>
                _calls.OrderBy(call => code[call.Index].Offset)
                    .Select(call => new AbcCallSite(code[call.Index].Offset, Displayed(call.Callee), call.Arguments.Select(SiteArgument).ToList(), GuardsAt(call.Index)))
                    .ToList();

            private AbcSiteArgument SiteArgument(FlowValue argument)
            {
                FlowValue value = Resolve(argument);
                return new AbcSiteArgument(Operand(value), Choices(value));
            }

            /// <summary>What a register read stands for: the value the register held.</summary>
            private static FlowValue Resolve(FlowValue value) => value.Content is { } content ? Resolve(content) : value;

            private static AbcSiteValue Operand(FlowValue read)
            {
                FlowValue value = Resolve(read);
                return value.Literal is { } literal
                    ? new AbcSiteValue(AbcSiteValueKind.Literal, value.Description, literal)
                    : new AbcSiteValue(value.Kind, Displayed(value.Description), HasGap: value.Description.Contains(Unknown, StringComparison.Ordinal));
            }

            /// <summary>The values a value that is not one constant may be, each with the guards of the paths that bring it; a stated unknown when the paths are too many to list.</summary>
            private List<AbcChoice> Choices(FlowValue value)
            {
                if (value.Literal is not null)
                    return [];
                if (value.ArmsLost)
                    return [new AbcChoice(new AbcSiteValue(AbcSiteValueKind.Unknown, "?"), body.Exceptions.Count > 0 ? _guards!.GuardsOfPath([]) : [AbcGuard.Unknown("too many paths to list")])];
                return (value.Arms ?? []).Select(arm => new AbcChoice(Operand(arm.Value), _guards!.GuardsOfPath(arm.Path))).ToList();
            }

            private static string Displayed(string description) => description.Replace(Unknown, "?", StringComparison.Ordinal);

            private IReadOnlyList<AbcGuard> GuardsAt(int index) => _guards!.GuardsOf(_blockOf[index]);

            private AbcGuardAnalysis BuildGuardAnalysisOf(string method)
            {
                try
                {
                    return BuildGuardAnalysis();
                }
                catch (AbcGuardNestingException nesting)
                {
                    throw new AbcFormatException($"{method}: {nesting.Message}");
                }
            }

            /// <summary>
            /// Any instruction in a method with exception handlers may throw and continue in a handler, a flow the guard analysis does not model:
            /// every guard of such a method is unknown. The values the walker tracks stay sound, as a handler starts with unknown locals.
            /// </summary>
            private AbcGuardAnalysis BuildGuardAnalysis() =>
                body.Exceptions.Count > 0
                    ? AbcGuardAnalysis.Unanalysed(_blocks.Count, "method has exception handlers")
                    : new(_blocks.Select(block => (IReadOnlyList<int>)block.Successors.Distinct().ToList()).ToList(), _blocks.Select(Branch).ToList(), _dominators, MaxBranchNesting);

            private int BlockStartingAt(int index) =>
                index < _blockOf.Length && _blockOf[index] is var block and >= 0 && _blocks[block].Start == index ? block : -1;

            private AbcBranch? Branch(Block block)
            {
                if (!_conditions.TryGetValue(block.End - 1, out BranchCondition? condition))
                    return null;
                int fallthrough = BlockStartingAt(block.End);
                int taken = block.Successors.FirstOrDefault(successor => successor != fallthrough, -1);
                return fallthrough < 0 || taken < 0 ? null : new AbcBranch(condition.Structured, condition.TakenWhenTrue, taken, fallthrough);
            }

            private List<int> Closures() =>
                code.Where(i => i.Mnemonic == "newfunction").Select(i => i.Operands[0]).ToList();

            private List<AbcLiteralUse> CollectUses()
            {
                var consumed = _uses.Select(u => u.Origin).ToHashSet();
                var uses = _uses.Distinct().ToList();
                foreach (int origin in _literals.Keys.Where(o => !consumed.Contains(o) && !_internal.Contains(o)))
                    uses.Add((origin, Unconsumed));
                return uses.OrderBy(u => u.Origin).ThenBy(u => u.Signature, StringComparer.Ordinal)
                    .Select(u => new AbcLiteralUse(u.Signature, new AbcLiteral(u.Origin, _literals[u.Origin].Value, _literals[u.Origin].Folded)))
                    .ToList();
            }

            /// <summary>The instruction index at a branch target; the end of the code (a compiler's jump out of dead code) is index <c>code.Count</c>.</summary>
            private int IndexOf(int offset) =>
                _indexByOffset.TryGetValue(offset, out int index) ? index
                : offset == body.Code.Length ? code.Count
                : throw new AbcFormatException($"{where}: a branch targets offset {offset}, which starts no instruction.");

            private List<int> Successors(int index)
            {
                AbcInstruction instruction = code[index];
                var successors = instruction.SwitchTargets.Select(IndexOf).ToList();
                if (AbcOpcodes.IsBranch(instruction.Opcode))
                    successors.Add(IndexOf(instruction.BranchTarget));
                if (!AbcOpcodes.EndsFlow(instruction.Opcode))
                    successors.Add(index + 1);
                if (successors.Any(s => s >= code.Count))
                    throw new AbcFormatException($"{where}: reachable control leaves the code without returning at offset {instruction.Offset}.");
                return successors;
            }

            /// <summary>
            /// The instructions control can reach from the entry and from the handlers guarding reachable code. Compilers leave dead code
            /// (a jump after a return) whose branch offsets may point anywhere; it is never decoded as flow.
            /// </summary>
            private (HashSet<int> Reachable, List<int> HandlerEntries) Reach()
            {
                var reachable = new HashSet<int>();
                var handlerEntries = new List<int>();
                var pending = new Stack<int>([0]);
                var handlers = body.Exceptions.ToList();
                List<AbcExceptionHandler> guarding;
                do
                {
                    while (pending.Count > 0)
                    {
                        int index = pending.Pop();
                        if (reachable.Add(index))
                            Successors(index).ForEach(pending.Push);
                    }
                    guarding = handlers.Where(h => reachable.Any(i => code[i].Offset >= h.From && code[i].Offset < h.To)).ToList();
                    foreach (AbcExceptionHandler handler in guarding)
                    {
                        handlers.Remove(handler);
                        int entry = IndexOf(handler.Target);
                        handlerEntries.Add(entry);
                        pending.Push(entry);
                    }
                }
                while (guarding.Count > 0);
                return (reachable, handlerEntries);
            }

            private List<Block> BuildBlocks()
            {
                (HashSet<int> reachable, List<int> handlerEntries) = Reach();
                var leaders = new SortedSet<int>(handlerEntries) { 0 };
                foreach (int i in reachable)
                {
                    AbcInstruction instruction = code[i];
                    if (AbcOpcodes.IsBranch(instruction.Opcode) || instruction.SwitchTargets.Count > 0 || AbcOpcodes.EndsFlow(instruction.Opcode))
                        leaders.UnionWith(Successors(i));
                    if (i + 1 < code.Count && !reachable.Contains(i + 1))
                        continue;
                    if (AbcOpcodes.IsBranch(instruction.Opcode) || AbcOpcodes.EndsFlow(instruction.Opcode))
                        leaders.Add(i + 1);
                }

                var blocks = new List<Block>();
                foreach (int start in leaders.Where(reachable.Contains))
                {
                    int end = start + 1;
                    while (end < code.Count && reachable.Contains(end) && !leaders.Contains(end))
                        end++;
                    blocks.Add(new Block(start, end));
                }
                if (blocks.Count > MaxBlocksPerMethod)
                    throw new AbcFormatException($"{where}: the method has {blocks.Count} basic blocks, more than the {MaxBlocksPerMethod} the reader analyses.");
                var blockByStart = blocks.Select((b, k) => (b.Start, k)).ToDictionary(p => p.Start, p => p.k);
                foreach (Block block in blocks)
                    block.Successors.AddRange(Successors(block.End - 1).Select(t => blockByStart[t]));
                for (int k = 0; k < blocks.Count; k++)
                    foreach (int successor in blocks[k].Successors)
                        blocks[successor].Predecessors.Add(k);
                blocks[blockByStart[0]].Initial = [.. EntryLocals()];
                foreach (int entry in handlerEntries)
                    blocks[blockByStart[entry]].Initial = [.. Enumerable.Repeat(FlowValue.Other, _localSlots), FlowValue.Described("catch")];
                foreach (Block block in blocks)
                    block.Entry = block.Initial;
                return blocks;
            }

            /// <summary>
            /// Marks the instructions that run whenever the method returns: those of the blocks that post-dominate the entry, so every path
            /// from the entry to a return passes through them. A path that ends in a throw never returns and constrains nothing, but code a
            /// handler guards may throw on any instruction, so its blocks also lead to the handler.
            /// </summary>
            private void MarkUnconditional(List<Block> blocks)
            {
                var successors = blocks.Select(block => block.Successors.Concat(HandlerBlocks(block, blocks)).Distinct().ToList()).ToList();
                var predecessors = blocks.Select(_ => new List<int>()).ToList();
                for (int k = 0; k < blocks.Count; k++)
                    successors[k].ForEach(successor => predecessors[successor].Add(k));
                var postDominators = new AbcDominatorTree(predecessors, Enumerable.Range(0, blocks.Count).Where(k => IsReturn(blocks[k])).ToList());
                int entry = blocks.FindIndex(b => b.Start == 0);
                var postDominatingEntry = new List<int>();
                for (int k = entry; postDominators.IsReachable(entry) && k != -1; k = postDominators.ImmediateDominator(k))
                    postDominatingEntry.Add(k);
                foreach (int k in postDominators.IsReachable(entry) ? postDominatingEntry : Enumerable.Range(0, blocks.Count))
                    for (int index = blocks[k].Start; index < blocks[k].End; index++)
                        _straight.Add(index);
            }

            /// <summary>The blocks that start the handlers guarding any instruction of <paramref name="block"/>.</summary>
            private IEnumerable<int> HandlerBlocks(Block block, List<Block> blocks) =>
                body.Exceptions
                    .Where(handler => Enumerable.Range(block.Start, block.End - block.Start).Any(i => code[i].Offset >= handler.From && code[i].Offset < handler.To))
                    .Select(handler => blocks.FindIndex(b => b.Start == IndexOf(handler.Target)))
                    .Where(index => index >= 0);

            private bool IsReturn(Block block) => block.Successors.Count == 0 && code[block.End - 1].Opcode != AbcOpcodes.Throw;

            /// <summary>The blocks control can come back to: a value merged there may differ on every turn of the loop.</summary>
            private static HashSet<int> BlocksInCycles(List<Block> blocks) =>
                AbcStronglyConnectedComponents.Of(blocks.Select(block => (IReadOnlyList<int>)block.Successors).ToList())
                    .Where(component => component.Count > 1 || blocks[component[0]].Successors.Contains(component[0]))
                    .SelectMany(component => component).ToHashSet();

            /// <summary>
            /// Propagates stacks to a fixed point. A block's entry is recomputed from the exits of all its predecessors each time one
            /// changes, so a merge only ever sees the current value of each path.
            /// </summary>
            private void Solve(List<Block> blocks)
            {
                int[] rank = ReversePostOrderRanks(blocks);
                var work = new SortedSet<(int Rank, int Block)>(blocks.Select((b, k) => (b, k)).Where(p => p.b.Entry is not null).Select(p => (rank[p.k], p.k)));
                while (work.Count > 0 || RefreshStaleJoins(blocks, rank, work))
                {
                    int current = work.Min.Block;
                    work.Remove(work.Min);
                    Block block = blocks[current];
                    if (++block.Visits > MaxVisitsPerBlock)
                        throw new AbcFormatException($"{where}: the operand stack does not settle at offset {code[block.Start].Offset}.");
                    ImmutableList<FlowValue> exit = Transfer(block, block.Entry!);
                    if (block.Exit is not null && exit.SequenceEqual(block.Exit))
                        continue;
                    block.Exit = exit;
                    foreach (int successor in block.Successors.Distinct())
                    {
                        Block next = blocks[successor];
                        ImmutableList<FlowValue> entry = Join(blocks, successor);
                        if (next.Entry is not null && next.Visits > WidenAfterVisits)
                            entry = [.. entry.Select((value, slot) => slot < next.Entry.Count && value.Equals(next.Entry[slot]) ? value : value.Widened())];
                        if (next.Entry is null || !entry.SequenceEqual(next.Entry))
                        {
                            next.Entry = entry;
                            work.Add((rank[successor], successor));
                        }
                    }
                }
            }

            /// <summary>
            /// A merge describes its value by the conditions on the way to it, which a block rewrites each time its own entry changes without its exit
            /// having to change: once the stacks settle, every merge outside a loop is described again from the final conditions.
            /// </summary>
            private bool RefreshStaleJoins(List<Block> blocks, int[] rank, SortedSet<(int Rank, int Block)> work)
            {
                for (int k = 0; k < blocks.Count; k++)
                {
                    if (blocks[k].Entry is null || blocks[k].Predecessors.Count == 0 || _inCycle.Contains(k))
                        continue;
                    ImmutableList<FlowValue> entry = Join(blocks, k);
                    if (entry.SequenceEqual(blocks[k].Entry!))
                        continue;
                    blocks[k].Entry = entry;
                    work.Add((rank[k], k));
                }
                return work.Count > 0;
            }

            /// <summary>The position of each block in a reverse post-order from the roots: a block is solved after the blocks that lead to it (loops aside), and waiting copies of one block are one entry.</summary>
            private static int[] ReversePostOrderRanks(List<Block> blocks)
            {
                var finished = new List<int>();
                var seen = new bool[blocks.Count];
                var pending = new Stack<(int Block, int Next)>();
                foreach (int root in Enumerable.Range(0, blocks.Count).Where(k => blocks[k].Initial is not null && !seen[k]))
                {
                    seen[root] = true;
                    pending.Push((root, 0));
                    while (pending.Count > 0)
                    {
                        (int block, int next) = pending.Pop();
                        if (next >= blocks[block].Successors.Count)
                        {
                            finished.Add(block);
                            continue;
                        }
                        pending.Push((block, next + 1));
                        int child = blocks[block].Successors[next];
                        if (!seen[child])
                        {
                            seen[child] = true;
                            pending.Push((child, 0));
                        }
                    }
                }
                var rank = new int[blocks.Count];
                for (int i = 0; i < finished.Count; i++)
                    rank[finished[^(i + 1)]] = i;
                return rank;
            }

            /// <summary>The entry stack of a block: the stacks of every path into it that has been reached so far, merged slot by slot.</summary>
            private ImmutableList<FlowValue> Join(List<Block> blocks, int at)
            {
                Block block = blocks[at];
                var arriving = block.Predecessors.Distinct().Where(p => blocks[p].Exit is not null).Select(p => (Predecessor: (int?)p, Stack: blocks[p].Exit!)).ToList();
                if (block.Initial is not null)
                    arriving.Insert(0, (null, block.Initial));
                ImmutableList<FlowValue> first = arriving[0].Stack;
                if (arriving.Any(a => a.Stack.Count != first.Count))
                    throw new AbcFormatException($"{where}: the operand stack is {first.Count} deep on one path and {arriving.First(a => a.Stack.Count != first.Count).Stack.Count} on another at offset {code[block.Start].Offset}.");
                if (arriving.Count == 1)
                    return first;
                return Enumerable.Range(0, first.Count).Select(slot =>
                {
                    FlowValue merged = arriving[0].Stack[slot];
                    foreach ((_, ImmutableList<FlowValue> stack) in arriving.Skip(1))
                        merged = merged.Merge(stack[slot]);
                    FlowValue described = merged.Description == Unknown && ConditionalDescription(blocks, at, arriving, slot) is var text && text != Unknown
                        ? Redescribed(merged, text)
                        : merged;
                    return WithArms(described, at, arriving.Select(a => (a.Predecessor, a.Stack[slot])).ToList());
                }).ToImmutableList();
            }

            /// <summary>The paths that met in a value: each value that arrived with the edges it passed; none when the same value arrived on every path.</summary>
            private static FlowValue WithArms(FlowValue merged, int at, List<(int? Predecessor, FlowValue Value)> arriving)
            {
                if (arriving.All(a => a.Value.Equals(arriving[0].Value)))
                    return merged;
                var arms = ImmutableList.CreateBuilder<Arm>();
                foreach ((int? predecessor, FlowValue value) in arriving)
                {
                    (int, int) edge = (predecessor ?? -1, at);
                    if (value.ArmsLost)
                        return merged.WithArms(null, true);
                    foreach (Arm arm in value.Arms ?? [new Arm(value, [])])
                        arms.Add(arm with { Path = arm.Path.Add(edge) });
                }
                bool lost = arms.Count > MaxArms || arms.Any(arm => arm.Path.Count > MaxArmPath || arm.Path.Distinct().Count() != arm.Path.Count);
                return lost ? merged.WithArms(null, true) : merged.WithArms(arms.ToImmutable(), false);
            }

            private static FlowValue Redescribed(FlowValue value, string description) =>
                new(value.Origins, value.MaybeOther, description, value.Literal, value.Folded, value.Parts, kind: AbcSiteValueKind.Computed);

            /// <summary>
            /// The description of a value two paths give when they split at a conditional branch (a conditional expression, a short-circuit
            /// <c>&amp;&amp;</c> or <c>||</c>): the decisions from that branch down to the merge, as <c>(condition?valueWhenTrue:valueWhenFalse)</c>,
            /// nested for every further branch on the way and left out where both outcomes are the same. A path that never reaches the
            /// merge or leaves the region of the branch, a loop on the way, a merge in a loop, a register the text names that a block of the region
            /// writes (the text would read it at another moment) or an arm that cannot be described makes the value undescribable; a condition that cannot be described stays in the text as a gap.
            /// </summary>
            private string ConditionalDescription(List<Block> blocks, int at, List<(int? Predecessor, ImmutableList<FlowValue> Stack)> arriving, int slot)
            {
                int split = _dominators.ImmediateDominator(at);
                if (split < 0 || _inCycle.Contains(at) || _inCycle.Contains(split) || arriving.Count != 2 || arriving.Any(a => a.Predecessor is null || a.Stack[slot].Description.Contains(Unknown, StringComparison.Ordinal)))
                    return Unknown;
                var valueFrom = arriving.ToDictionary(a => a.Predecessor!.Value, a => a.Stack[slot].Description);
                if (blocks[at].Predecessors.Distinct().Any(predecessor => !valueFrom.ContainsKey(predecessor)))
                    return Unknown;

                var described = new Dictionary<int, string?>();
                var inProgress = new HashSet<int>();

                string? Edge(int from, int to) => to == at ? valueFrom[from] : Block(to);

                string? Block(int node)
                {
                    if (described.TryGetValue(node, out string? known))
                        return known;
                    if (described.Count >= MaxDecisionBlocks || !inProgress.Add(node))
                        return null;
                    string? text = Decision(node);
                    inProgress.Remove(node);
                    return described[node] = text;
                }

                string? Decision(int node)
                {
                    List<int> successors = blocks[node].Successors.Distinct().ToList();
                    if (successors.Count == 1)
                        return Edge(node, successors[0]);
                    int fallthrough = successors.FirstOrDefault(s => blocks[s].Start == blocks[node].End, -1);
                    if (successors.Count != 2 || fallthrough < 0 || !_conditions.TryGetValue(blocks[node].End - 1, out BranchCondition? condition))
                        return null;
                    string? whenFallsThrough = Edge(node, fallthrough);
                    string? whenTaken = Edge(node, successors.First(s => s != fallthrough));
                    if (whenFallsThrough is null || whenTaken is null)
                        return null;
                    if (whenFallsThrough == whenTaken)
                        return whenTaken;
                    return condition.TakenWhenTrue
                        ? $"({condition.Description}?{whenTaken}:{whenFallsThrough})"
                        : $"({condition.Description}?{whenFallsThrough}:{whenTaken})";
                }

                string? description = Block(split);
                return description is null || WritesRegisterNamedIn(description, described.Keys) ? Unknown : description;
            }

            /// <summary>Whether a block writes a register the description names: the description would then read the register at another moment than the one it describes.</summary>
            private bool WritesRegisterNamedIn(string description, IEnumerable<int> blocksOfRegion) =>
                blocksOfRegion.SelectMany(RegistersWrittenIn).Distinct()
                    .Any(register => System.Text.RegularExpressions.Regex.IsMatch(description, $@"\${register}(?!\d)"));

            private IEnumerable<int> RegistersWrittenIn(int block) =>
                Enumerable.Range(_blocks[block].Start, _blocks[block].End - _blocks[block].Start).SelectMany(index => code[index].Mnemonic switch
                {
                    "setlocal0" or "setlocal1" or "setlocal2" or "setlocal3" => [code[index].Mnemonic[^1] - '0'],
                    "setlocal" or "inclocal" or "declocal" or "inclocal_i" or "declocal_i" or "kill" => [code[index].Operands[0]],
                    "hasnext2" => [code[index].Operands[0], code[index].Operands[1]],
                    _ => Array.Empty<int>(),
                });

            private ImmutableList<FlowValue> Transfer(Block block, ImmutableList<FlowValue> entry)
            {
                var stack = new List<FlowValue>(entry);
                for (int i = block.Start; i < block.End; i++)
                    Step(code[i], i, stack);
                return [.. stack];
            }

            private List<FlowValue> Pop(List<FlowValue> stack, int count, AbcInstruction instruction)
            {
                if (count > stack.Count - _localSlots)
                    throw new AbcFormatException($"{where}: {instruction.Mnemonic} at offset {instruction.Offset} takes {count} values from a stack of {stack.Count - _localSlots}.");
                var popped = stack.GetRange(stack.Count - count, count);
                stack.RemoveRange(stack.Count - count, count);
                return popped;
            }

            private void Use(FlowValue value, string signature)
            {
                if (!_recording)
                    return;
                foreach (int origin in value.Origins)
                    _uses.Add((origin, signature));
                if (value.Parts is { } parts)
                    foreach ((string suffix, FlowValue part) in parts)
                        Use(part, signature + suffix);
            }

            /// <param name="call">The instruction index of the call; <c>null</c> for the type arguments of <c>applytype</c>, which are no call's names.</param>
            private void UseArgument(FlowValue value, string signature, int? call)
            {
                Use(value, signature);
                if (!_recording)
                    return;
                foreach ((int origin, string member) in value.Statics)
                    _staticUses.Add(new AbcStaticUse(signature, origin, member));
                if (call is not { } index)
                    return;
                IReadOnlyList<string>? names = value.Lookup is { } name ? [name] : NameList(value);
                _arguments.Add((index, signature, names, value.Lookup is null && names is not null));
            }

            private FlowValue Literal(int origin, object value, bool folded)
            {
                _literals[origin] = (value, folded);
                _originValues[origin] = value;
                return FlowValue.Constant(origin, value, folded);
            }

            private FlowValue Derived(int origin, object value, bool folded, params FlowValue[] inputs)
            {
                if (_recording)
                    foreach (FlowValue input in inputs)
                        _internal.UnionWith(input.Origins);
                return Literal(origin, value, folded);
            }

            private string Name(int multiname, List<FlowValue> runtime)
            {
                AbcMultiname name = abc.Multiname(multiname);
                return name.HasRuntimeName ? $"[{runtime[^1].Description}]" : abc.LocalName(multiname);
            }

            private static string Prefix(FlowValue receiver) =>
                receiver.Description is This or Scope ? "" : receiver.Description + ".";

            private FlowValue ReadRegister(List<FlowValue> stack, int register) =>
                register == 0
                    ? FlowValue.Register(This, AbcSiteValueKind.This, stack[0])
                    : FlowValue.Register($"${register}", register <= ParameterCount(abc, body, where) ? AbcSiteValueKind.Parameter : AbcSiteValueKind.Local, stack[register]);

            private void WriteRegister(List<FlowValue> stack, int register, FlowValue value)
            {
                Use(value, $"${register}=");
                stack[register] = value.Depth > MaxValueDepth ? value.Widened() : value;
            }

            private IEnumerable<FlowValue> EntryLocals() =>
                Enumerable.Range(0, _localSlots).Select(register => register == 0 ? FlowValue.Described(This, AbcSiteValueKind.This)
                    : register <= ParameterCount(abc, body, where) ? FlowValue.Described($"${register}", AbcSiteValueKind.Parameter)
                    : FlowValue.Other);

            private static int ParameterCount(AbcFile abc, AbcMethodBody body, string where) =>
                body.Method >= 0 && body.Method < abc.Methods.Count
                    ? abc.Methods[body.Method].ParameterCount
                    : throw new AbcFormatException($"{where}: the body names method {body.Method}, but the file has {abc.Methods.Count}.");

            /// <summary>The registers the method has: those it declares, its parameters and every one its instructions name.</summary>
            private static int LocalSlots(AbcFile abc, AbcMethodBody body, IReadOnlyList<AbcInstruction> code)
            {
                int named = code.Select(instruction => instruction.Mnemonic switch
                {
                    "getlocal0" or "getlocal1" or "getlocal2" or "getlocal3" or "setlocal0" or "setlocal1" or "setlocal2" or "setlocal3" => instruction.Mnemonic[^1] - '0',
                    "getlocal" or "setlocal" or "kill" or "inclocal" or "declocal" or "inclocal_i" or "declocal_i" => instruction.Operands[0],
                    "hasnext2" => Math.Max(instruction.Operands[0], instruction.Operands[1]),
                    _ => 0,
                }).DefaultIfEmpty(0).Max();
                int declared = body.Method >= 0 && body.Method < abc.Methods.Count ? abc.Methods[body.Method].ParameterCount + 1 : 1;
                return Math.Max(Math.Max(body.LocalCount, declared), named + 1);
            }

            private string SlotName(int slot)
            {
                AbcTrait? trait = body.Traits.FirstOrDefault(t => t.SlotId == slot);
                return trait is null ? $"slot{slot}" : abc.LocalName(trait.Name);
            }

            /// <summary>Applies one instruction to the abstract stack, recording which signature each constant it takes flows into.</summary>
            private void Step(AbcInstruction instruction, int index, List<FlowValue> stack)
            {
                string mnemonic = instruction.Mnemonic;
                IReadOnlyList<int> operands = instruction.Operands;
                int offset = instruction.Offset;
                switch (mnemonic)
                {
                    case "pushbyte":
                        stack.Add(Literal(offset, operands[0], false));
                        return;
                    case "pushshort":
                        stack.Add(Literal(offset, (int)unchecked((short)operands[0]), false));
                        return;
                    case "pushint":
                        stack.Add(Literal(offset, PoolValue(abc.Ints, operands[0], "int"), false));
                        return;
                    case "pushuint":
                        stack.Add(Literal(offset, PoolValue(abc.UInts, operands[0], "uint"), false));
                        return;
                    case "pushdouble":
                        double number = PoolValue(abc.Doubles, operands[0], "double");
                        stack.Add(double.IsFinite(number) ? Literal(offset, number, false) : FlowValue.Described(AbcValues.Describe(number), AbcSiteValueKind.Constant));
                        return;
                    case "pushstring":
                        stack.Add(Literal(offset, abc.String(operands[0]), false));
                        return;
                    case "pushtrue":
                        stack.Add(Literal(offset, true, false));
                        return;
                    case "pushfalse":
                        stack.Add(Literal(offset, false, false));
                        return;
                    case "pushnull":
                        stack.Add(FlowValue.Described("null", AbcSiteValueKind.Constant));
                        return;
                    case "pushundefined":
                        stack.Add(FlowValue.Described("undefined", AbcSiteValueKind.Constant));
                        return;
                    case "pushnan":
                        stack.Add(FlowValue.Described("NaN", AbcSiteValueKind.Constant));
                        return;
                    case "pushnamespace":
                        stack.Add(FlowValue.Described("namespace", AbcSiteValueKind.Constant));
                        return;
                    case "getlocal0" or "getlocal1" or "getlocal2" or "getlocal3":
                        stack.Add(ReadRegister(stack, mnemonic[^1] - '0'));
                        return;
                    case "getlocal":
                        stack.Add(ReadRegister(stack, operands[0]));
                        return;
                    case "setlocal0" or "setlocal1" or "setlocal2" or "setlocal3":
                        WriteRegister(stack, mnemonic[^1] - '0', Pop(stack, 1, instruction)[0]);
                        return;
                    case "setlocal":
                        WriteRegister(stack, operands[0], Pop(stack, 1, instruction)[0]);
                        return;
                    case "inclocal" or "declocal" or "inclocal_i" or "declocal_i":
                        stack[operands[0]] = FlowValue.Described($"(${operands[0]}{(mnemonic.StartsWith("inc", StringComparison.Ordinal) ? "+" : "-")}1)", AbcSiteValueKind.Computed);
                        return;
                    case "kill":
                        stack[operands[0]] = FlowValue.Other;
                        return;
                    case "hasnext2":
                        stack[operands[0]] = FlowValue.Other;
                        stack[operands[1]] = FlowValue.Other;
                        stack.Add(FlowValue.Other);
                        return;
                    case "dup":
                        {
                            FlowValue top = Pop(stack, 1, instruction)[0];
                            stack.Add(top);
                            stack.Add(top);
                            return;
                        }
                    case "swap":
                        {
                            var pair = Pop(stack, 2, instruction);
                            stack.Add(pair[1]);
                            stack.Add(pair[0]);
                            return;
                        }
                    case "pop":
                        Use(Pop(stack, 1, instruction)[0], "<pop>");
                        return;
                    case "findpropstrict" or "findproperty":
                        {
                            Pop(stack, abc.Multiname(operands[0]).RuntimeOperands, instruction).ForEach(v => Use(v, $"<{mnemonic}>"));
                            stack.Add(FlowValue.Described(Scope));
                            return;
                        }
                    case "finddef" or "getglobalscope" or "getscopeobject" or "getouterscope" or "newactivation":
                        stack.Add(FlowValue.Described(Scope));
                        return;
                    case "getlex":
                        stack.Add(GlobalValues.Contains(abc.LocalName(operands[0])) && QualifiedReference(operands[0]) == abc.LocalName(operands[0])
                            ? FlowValue.Described(abc.LocalName(operands[0]), AbcSiteValueKind.Constant)
                            : FlowValue.Referenced(abc.LocalName(operands[0]), QualifiedReference(operands[0]), NamesClass(operands[0])));
                        return;
                    case "getproperty":
                        {
                            AbcMultiname name = abc.Multiname(operands[0]);
                            var values = Pop(stack, 1 + name.RuntimeOperands, instruction);
                            var runtime = values.Skip(1).ToList();
                            runtime.ForEach(v => Use(v, $"{values[0].Description}[]"));
                            string member = Name(operands[0], runtime);
                            string description = name.HasRuntimeName ? values[0].Description + member : Prefix(values[0]) + member;
                            stack.Add(name.HasRuntimeName ? FlowValue.Described(description, AbcSiteValueKind.Property)
                                : values[0].Reference is { } owner ? FlowValue.StaticMember(description, instruction.Offset, $"{owner}.{member}", values[0].ReferencedClass is not null)
                                : values[0].Description is This or Scope ? FlowValue.OwnProperty(member)
                                : FlowValue.Described(description, AbcSiteValueKind.Property));
                            return;
                        }
                    case "getsuper":
                        {
                            AbcMultiname name = abc.Multiname(operands[0]);
                            var values = Pop(stack, 1 + name.RuntimeOperands, instruction);
                            values.Skip(1).ToList().ForEach(v => Use(v, "super[]"));
                            stack.Add(FlowValue.Described("super." + Name(operands[0], values.Skip(1).ToList()), AbcSiteValueKind.Property));
                            return;
                        }
                    case "setproperty" or "initproperty" or "setsuper":
                        {
                            AbcMultiname name = abc.Multiname(operands[0]);
                            var values = Pop(stack, 2 + name.RuntimeOperands, instruction);
                            FlowValue receiver = values[0];
                            var runtime = values.Skip(1).Take(name.RuntimeOperands).ToList();
                            FlowValue value = values[^1];
                            string member = Name(operands[0], runtime);
                            string target = mnemonic == "setsuper" ? "super." + member
                                : name.HasRuntimeName ? receiver.Description + member : Prefix(receiver) + member;
                            runtime.ForEach(v => Use(v, $"{receiver.Description}[]="));
                            Use(value, target + "=");
                            if (mnemonic != "setsuper" && name.RuntimeOperands == 1 && name.HasRuntimeName)
                                FillVectorLiteral(stack, receiver, runtime[0], value);
                            if (mnemonic != "setsuper" && !name.HasRuntimeName && receiver.Description is This or Scope)
                                RecordAssignment(member, value, index);
                            return;
                        }
                    case "deleteproperty":
                        {
                            AbcMultiname name = abc.Multiname(operands[0]);
                            Pop(stack, 1 + name.RuntimeOperands, instruction).ForEach(v => Use(v, "<delete>"));
                            stack.Add(FlowValue.Other);
                            return;
                        }
                    case "getslot":
                        {
                            FlowValue receiver = Pop(stack, 1, instruction)[0];
                            stack.Add(FlowValue.Described(Prefix(receiver) + SlotName(operands[0]), AbcSiteValueKind.Property));
                            return;
                        }
                    case "setslot":
                        {
                            var values = Pop(stack, 2, instruction);
                            Use(values[1], Prefix(values[0]) + SlotName(operands[0]) + "=");
                            return;
                        }
                    case "getglobalslot":
                        stack.Add(FlowValue.Described($"global.slot{operands[0]}", AbcSiteValueKind.Property));
                        return;
                    case "setglobalslot":
                        Use(Pop(stack, 1, instruction)[0], $"global.slot{operands[0]}=");
                        return;
                    case "callproperty" or "callproplex" or "callpropvoid" or "callsuper" or "callsupervoid" or "constructprop":
                        {
                            AbcMultiname name = abc.Multiname(operands[0]);
                            int argumentCount = operands[1];
                            var values = Pop(stack, 1 + name.RuntimeOperands + argumentCount, instruction);
                            FlowValue receiver = values[0];
                            var runtime = values.Skip(1).Take(name.RuntimeOperands).ToList();
                            string member = Name(operands[0], runtime);
                            string callee = mnemonic.StartsWith("callsuper", StringComparison.Ordinal) ? "super." + member
                                : name.HasRuntimeName ? receiver.Description + member : Prefix(receiver) + member;
                            if (mnemonic == "constructprop")
                                callee = "new " + callee;
                            runtime.ForEach(v => Use(v, $"{receiver.Description}[]()"));
                            var arguments = values.Skip(1 + name.RuntimeOperands).ToList();
                            for (int a = 0; a < arguments.Count; a++)
                                UseArgument(arguments[a], $"{callee}({a})", index);
                            RecordCall(index, callee, arguments);
                            if (!mnemonic.StartsWith("callsuper", StringComparison.Ordinal) && mnemonic != "constructprop" && !name.HasRuntimeName
                                && receiver.Description is This or Scope)
                                RecordOwnCall(member, arguments, index);
                            if (!mnemonic.EndsWith("void", StringComparison.Ordinal))
                                stack.Add(Called(callee));
                            return;
                        }
                    case "call":
                        {
                            var values = Pop(stack, 2 + operands[0], instruction);
                            string callee = values[0].Description;
                            Use(values[1], $"<call receiver>");
                            for (int a = 2; a < values.Count; a++)
                                UseArgument(values[a], $"{callee}({a - 2})", index);
                            RecordCall(index, callee, values.Skip(2).ToList());
                            stack.Add(Called(callee));
                            return;
                        }
                    case "construct" or "applytype":
                        {
                            var values = Pop(stack, 1 + operands[0], instruction);
                            string callee = (mnemonic == "construct" ? "new " : "") + values[0].Description;
                            for (int a = 1; a < values.Count; a++)
                                UseArgument(values[a], $"{callee}({a - 1})", mnemonic == "construct" ? index : null);
                            if (mnemonic == "construct")
                                RecordCall(index, callee, values.Skip(1).ToList());
                            FlowValue constructed = Called(callee);
                            stack.Add(constructed.Description == VectorLiteral ? FlowValue.Composite(VectorLiteral, []) : constructed);
                            return;
                        }
                    case "constructsuper":
                        {
                            var values = Pop(stack, 1 + operands[0], instruction);
                            for (int a = 1; a < values.Count; a++)
                                UseArgument(values[a], $"super({a - 1})", index);
                            RecordCall(index, "super", values.Skip(1).ToList());
                            return;
                        }
                    case "callmethod" or "callstatic":
                        {
                            var values = Pop(stack, 1 + operands[1], instruction);
                            string callee = $"{mnemonic}{operands[0]}";
                            for (int a = 1; a < values.Count; a++)
                                UseArgument(values[a], $"{callee}({a - 1})", index);
                            RecordCall(index, callee, values.Skip(1).ToList());
                            stack.Add(Called(callee));
                            return;
                        }
                    case "newarray":
                        {
                            var values = Pop(stack, operands[0], instruction);
                            stack.Add(FlowValue.Composite(ArrayLiteral, [.. values.Select((v, k) => ($"[{k}]", v))]));
                            return;
                        }
                    case "newobject":
                        {
                            var values = Pop(stack, operands[0] * 2, instruction);
                            var parts = ImmutableArray.CreateBuilder<(string, FlowValue)>();
                            for (int k = 0; k < values.Count; k += 2)
                            {
                                FlowValue key = values[k];
                                if (key.Literal is string)
                                {
                                    if (_recording)
                                        _internal.UnionWith(key.Origins);
                                }
                                else
                                    Use(key, "<object key>");
                                parts.Add((key.Literal is string property ? "." + property : $"[{Unknown}]", values[k + 1]));
                            }
                            stack.Add(FlowValue.Composite("{}", parts.ToImmutable()));
                            return;
                        }
                    case "newfunction":
                        stack.Add(FlowValue.Described("function", AbcSiteValueKind.Constant));
                        return;
                    case "newclass":
                        Use(Pop(stack, 1, instruction)[0], "<newclass>");
                        stack.Add(FlowValue.Described("class"));
                        return;
                    case "newcatch":
                        stack.Add(FlowValue.Described("catch"));
                        return;
                    case "returnvalue":
                        Use(Pop(stack, 1, instruction)[0], "return");
                        return;
                    case "throw":
                        Use(Pop(stack, 1, instruction)[0], "throw");
                        return;
                    case "iftrue" or "iffalse":
                        {
                            FlowValue tested = Pop(stack, 1, instruction)[0];
                            Use(tested, "if");
                            _conditions[index] = new BranchCondition(tested.Description, new AbcCondition(AbcCondition.Truthy, Operand(tested), null), mnemonic == "iftrue");
                            return;
                        }
                    case "lookupswitch":
                        Use(Pop(stack, 1, instruction)[0], "switch");
                        return;
                    case "pushscope" or "pushwith":
                        Use(Pop(stack, 1, instruction)[0], $"<{mnemonic}>");
                        return;
                }

                if (ComparisonBranches.TryGetValue(mnemonic, out string? comparison))
                {
                    var pair = Pop(stack, 2, instruction);
                    UseOperands(pair, comparison);
                    _conditions[index] = new BranchCondition($"({pair[0].Description}{comparison}{pair[1].Description})",
                        new AbcCondition(comparison, Operand(pair[0]), Operand(pair[1])), !BranchesWhenFalse.Contains(mnemonic));
                    return;
                }
                if (BinaryOperators.TryGetValue(mnemonic, out string? symbol))
                {
                    var pair = Pop(stack, 2, instruction);
                    if (pair[0].Literal is { } left && pair[1].Literal is { } right && AbcValues.FoldBinary(mnemonic, left, right) is { } folded)
                    {
                        stack.Add(Derived(offset, folded, true, pair[0], pair[1]));
                        return;
                    }
                    UseOperands(pair, symbol);
                    stack.Add(FlowValue.Described($"({pair[0].Description}{symbol}{pair[1].Description})", AbcSiteValueKind.Computed));
                    return;
                }
                if (KeywordOperators.TryGetValue(mnemonic, out string? keyword))
                {
                    var pair = Pop(stack, 2, instruction);
                    UseOperands(pair, keyword);
                    stack.Add(FlowValue.Described($"({pair[0].Description}{keyword}{pair[1].Description})", AbcSiteValueKind.Computed));
                    return;
                }
                if (UnaryOperators.TryGetValue(mnemonic, out string? format))
                {
                    FlowValue operand = Pop(stack, 1, instruction)[0];
                    if (operand.Literal is { } value && AbcValues.FoldUnary(mnemonic, value) is { } folded)
                    {
                        stack.Add(Derived(offset, folded, true, operand));
                        return;
                    }
                    Use(operand, $"<{mnemonic}>");
                    stack.Add(FlowValue.Described(string.Format(System.Globalization.CultureInfo.InvariantCulture, format, operand.Description), AbcSiteValueKind.Computed));
                    return;
                }
                if (mnemonic == "istype")
                {
                    FlowValue operand = Pop(stack, 1, instruction)[0];
                    Use(operand, "<istype>");
                    stack.Add(FlowValue.Described($"({operand.Description} is {abc.LocalName(operands[0])})", AbcSiteValueKind.Computed));
                    return;
                }
                if (mnemonic.StartsWith("convert_", StringComparison.Ordinal) || mnemonic.StartsWith("coerce", StringComparison.Ordinal) || mnemonic == "astype")
                {
                    stack.Add(Convert(instruction, Pop(stack, 1, instruction)[0]));
                    return;
                }
                ApplyGenericEffect(instruction, stack);
            }

            /// <summary>
            /// A conversion keeps the value when it changes none of the constants that may reach it; a constant it changes becomes the
            /// converted constant, and a value whose constants it may change, or whose conversion is not certain, becomes a computed value.
            /// </summary>
            private FlowValue Convert(AbcInstruction instruction, FlowValue operand)
            {
                string mnemonic = instruction.Mnemonic;
                string? type = mnemonic is "coerce" or "astype" ? abc.LocalName(instruction.Operands[0]) : null;
                if (operand.Literal is { } value && AbcValues.Convert(mnemonic, type, value) is { } converted)
                    return Unchanged(converted, value) ? operand : Derived(instruction.Offset, converted, true, operand);
                if (operand.Literal is null && operand.Origins.All(o => AbcValues.Convert(mnemonic, type, _originValues[o]) is { } c && Unchanged(c, _originValues[o])))
                    return operand;
                Use(operand, $"<{mnemonic}>");
                return FlowValue.Described($"{type ?? ConversionNames.GetValueOrDefault(mnemonic, mnemonic)}({operand.Description})", AbcSiteValueKind.Computed);
            }

            private static bool Unchanged(object converted, object value) => converted.GetType() == value.GetType() && Equals(converted, value);

            /// <summary>The result of a call, described by its callee alone so the key does not carry the argument values.</summary>
            private static FlowValue Called(string callee) => FlowValue.Described(callee + "()", AbcSiteValueKind.CallResult);

            private void UseOperands(List<FlowValue> pair, string symbol)
            {
                Use(pair[0], symbol + pair[1].Description);
                Use(pair[1], pair[0].Description + symbol);
            }

            private void RecordAssignment(string member, FlowValue value, int index)
            {
                if (!_recording)
                    return;
                AbcLiteral? literal = value.Literal is { } constant ? new AbcLiteral(value.Origins.Single(), constant, value.Folded) : null;
                _assignments.Add(new AbcMemberAssignment(member, literal, _straight.Contains(index), References(value)));
            }

            /// <summary>
            /// An element set on a constructed vector. A vector literal (<c>new &lt;T&gt;[a, b]</c>) constructs the vector and then, per
            /// element in order, duplicates it and sets the next index; the copy left on the stack takes the element while every element so
            /// far is a plain lookup at the next index, and any other element ends the list.
            /// </summary>
            private static void FillVectorLiteral(List<FlowValue> stack, FlowValue vector, FlowValue index, FlowValue element)
            {
                if (vector.Description != VectorLiteral || vector.Parts is not { } parts)
                    return;
                FlowValue filled = index.Literal is int next && next == parts.Length && element.Lookup is not null
                    ? FlowValue.Composite(VectorLiteral, parts.Add(($"[{next}]", element)))
                    : FlowValue.Described(VectorLiteral, AbcSiteValueKind.Computed);
                for (int i = 0; i < stack.Count; i++)
                    if (ReferenceEquals(stack[i], vector))
                        stack[i] = filled;
            }

            /// <summary>The qualified names an array literal lists when every element is a looked-up name (<c>getlex</c>); otherwise <c>null</c>.</summary>
            private static List<string>? References(FlowValue value) =>
                value.Parts is { Length: > 0 } parts && value.Description == ArrayLiteral && parts.All(part => part.Value.Reference is not null)
                    ? parts.Select(part => part.Value.Reference!).ToList()
                    : null;

            /// <summary>The names an array or vector literal lists when every element is a plain lookup (<see cref="FlowValue.Lookup"/>); otherwise <c>null</c>.</summary>
            private static List<string>? NameList(FlowValue value) =>
                value.Parts is { Length: > 0 } parts && value.Description is ArrayLiteral or VectorLiteral && parts.All(part => part.Value.Lookup is not null)
                    ? parts.Select(part => part.Value.Lookup!).ToList()
                    : null;

            /// <summary>
            /// Whether a looked-up name names a class: one this ABC block defines, or one in a named package (<c>flash.events.MouseEvent</c>).
            /// A field or a top-level name of the player (<c>Math</c>) is neither, so a member read off it is no plain lookup.
            /// </summary>
            private bool NamesClass(int multiname)
            {
                AbcMultiname name = abc.Multiname(multiname);
                if (name.Kind is not (AbcMultinameKind.QName or AbcMultinameKind.QNameA or AbcMultinameKind.Multiname or AbcMultinameKind.MultinameA))
                    return false;
                return abc.DefinedClasses.Contains(abc.QualifiedName(multiname))
                    || name.Namespace is { Kind: AbcNamespaceKind.PackageNamespace, Name.Length: > 0 };
            }

            private string QualifiedReference(int multiname) =>
                abc.Multiname(multiname).Kind is AbcMultinameKind.QName or AbcMultinameKind.QNameA or AbcMultinameKind.Multiname or AbcMultinameKind.MultinameA
                    ? abc.QualifiedName(multiname)
                    : abc.LocalName(multiname);

            private void RecordCall(int index, string callee, List<FlowValue> arguments)
            {
                if (_recording && arguments.Count > 0)
                    _calls.Add((index, callee, arguments));
            }

            private void RecordOwnCall(string method, List<FlowValue> arguments, int index)
            {
                if (!_recording)
                    return;
                _ownCalls.Add(new AbcOwnCall(method, arguments.Select(a => new AbcCallArgument(a.Description, a.Literal)).ToList(), _straight.Contains(index)));
            }

            /// <summary>Instructions that neither push constants nor name their operands: their pops and pushes by the AVM2 stack rules.</summary>
            private void ApplyGenericEffect(AbcInstruction instruction, List<FlowValue> stack)
            {
                (int pops, int pushes) = instruction.Mnemonic switch
                {
                    "nop" or "bkpt" or "label" or "dxns" or "debug" or "debugline" or "debugfile" or "bkptline" or "timestamp"
                        or "jump" or "returnvoid" or "popscope" => (0, 0),
                    "dxnslate" => (1, 0),
                    "nextname" or "nextvalue" or "hasnext" => (2, 1),
                    "getdescendants" => (1 + abc.Multiname(instruction.Operands[0]).RuntimeOperands, 1),
                    "li8" or "li16" or "li32" or "lf32" or "lf64" or "sxi1" or "sxi8" or "sxi16" or "esc_xelem" or "esc_xattr" or "checkfilter" => (1, 1),
                    "si8" or "si16" or "si32" or "sf32" or "sf64" => (2, 0),
                    _ => throw new AbcFormatException($"{where}: {instruction.Mnemonic} at offset {instruction.Offset} has no stack rule."),
                };
                Pop(stack, pops, instruction).ForEach(v => Use(v, $"<{instruction.Mnemonic}>"));
                for (int i = 0; i < pushes; i++)
                    stack.Add(FlowValue.Other);
            }

            private T PoolValue<T>(IReadOnlyList<T> pool, int index, string what) =>
                index > 0 && index < pool.Count ? pool[index] : throw new AbcFormatException($"{where}: {what} pool index {index} is outside the pool of {pool.Count}.");
        }

        /// <summary>The global names that hold values, not definitions: looking one up reads a value, never a name.</summary>
        private static readonly HashSet<string> GlobalValues = new(StringComparer.Ordinal) { "undefined", "NaN", "Infinity" };

        private static readonly IReadOnlyDictionary<string, string> BinaryOperators = new Dictionary<string, string>
        {
            ["add"] = "+",
            ["add_i"] = "+",
            ["subtract"] = "-",
            ["subtract_i"] = "-",
            ["multiply"] = "*",
            ["multiply_i"] = "*",
            ["divide"] = "/",
            ["modulo"] = "%",
            ["lshift"] = "<<",
            ["rshift"] = ">>",
            ["urshift"] = ">>>",
            ["bitand"] = "&",
            ["bitor"] = "|",
            ["bitxor"] = "^",
            ["equals"] = "==",
            ["strictequals"] = "===",
            ["lessthan"] = "<",
            ["lessequals"] = "<=",
            ["greaterthan"] = ">",
            ["greaterequals"] = ">=",
        };

        private static readonly IReadOnlyDictionary<string, string> KeywordOperators = new Dictionary<string, string>
        {
            ["instanceof"] = " instanceof ",
            ["in"] = " in ",
            ["istypelate"] = " is ",
            ["astypelate"] = " as ",
        };

        /// <summary>One-operand operators, as a format of their operand's description.</summary>
        private static readonly IReadOnlyDictionary<string, string> UnaryOperators = new Dictionary<string, string>
        {
            ["negate"] = "-({0})",
            ["negate_i"] = "-({0})",
            ["bitnot"] = "~({0})",
            ["not"] = "!({0})",
            ["increment"] = "({0}+1)",
            ["increment_i"] = "({0}+1)",
            ["decrement"] = "({0}-1)",
            ["decrement_i"] = "({0}-1)",
            ["typeof"] = "typeof({0})",
        };

        private static readonly IReadOnlyDictionary<string, string> ConversionNames = new Dictionary<string, string>
        {
            ["convert_i"] = "int",
            ["coerce_i"] = "int",
            ["convert_u"] = "uint",
            ["coerce_u"] = "uint",
            ["convert_d"] = "Number",
            ["coerce_d"] = "Number",
            ["convert_s"] = "String",
            ["coerce_s"] = "String",
            ["convert_b"] = "Boolean",
            ["coerce_b"] = "Boolean",
        };

        /// <summary>The compare-and-branch instructions that branch when their comparison is false.</summary>
        private static readonly HashSet<string> BranchesWhenFalse = new(StringComparer.Ordinal) { "ifne", "ifstrictne", "ifnlt", "ifnle", "ifngt", "ifnge" };

        /// <summary>Fused compare-and-branch instructions, named by the comparison they test whichever way the branch goes.</summary>
        private static readonly IReadOnlyDictionary<string, string> ComparisonBranches = new Dictionary<string, string>
        {
            ["ifeq"] = "==",
            ["ifne"] = "==",
            ["ifstricteq"] = "===",
            ["ifstrictne"] = "===",
            ["iflt"] = "<",
            ["ifnlt"] = "<",
            ["ifle"] = "<=",
            ["ifnle"] = "<=",
            ["ifgt"] = ">",
            ["ifngt"] = ">",
            ["ifge"] = ">=",
            ["ifnge"] = ">=",
        };
    }
}
