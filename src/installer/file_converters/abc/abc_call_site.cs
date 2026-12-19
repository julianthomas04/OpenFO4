namespace AssetConverter.Abc
{
    /// <summary>Where the value of an operand comes from.</summary>
    internal enum AbcSiteValueKind
    {
        /// <summary>Exactly one number, string or boolean constant on every path; <see cref="AbcSiteValue.Literal"/> holds it.</summary>
        Literal,

        /// <summary>A constant the bytecode cannot fold into a value (<c>null</c>, <c>undefined</c>, <c>NaN</c>, a function or namespace).</summary>
        Constant,

        /// <summary>A parameter of the method, named by its local register (<c>$1</c> is the first parameter).</summary>
        Parameter,

        /// <summary>A local register that is not a parameter, or a scope variable.</summary>
        Local,

        /// <summary>The method's own object.</summary>
        This,

        /// <summary>A property, slot or looked-up name (<c>mode</c>, <c>owner.sound</c>, <c>SomeClass</c>).</summary>
        Property,

        /// <summary>The result of a call, named by its callee (<c>getSound()</c>).</summary>
        CallResult,

        /// <summary>An operator's result, a conversion, a conditional expression or a composite value.</summary>
        Computed,

        /// <summary>A value the walker does not model.</summary>
        Unknown,
    }

    /// <summary>One side of a comparison or one call argument, with the source of a value that is not a single constant.</summary>
    /// <param name="Source">The expression that produces the value, as the walker writes it (<c>$1</c>, <c>mode</c>, <c>getSound()</c>, a quoted string).</param>
    /// <param name="Literal">The constant, set exactly when <paramref name="Kind"/> is <see cref="AbcSiteValueKind.Literal"/>.</param>
    /// <param name="HasGap">Whether the walker could not describe a part of <paramref name="Source"/> (shown as <c>?</c>): two such values with the same text may still be different values.</param>
    internal sealed record AbcSiteValue(AbcSiteValueKind Kind, string Source, object? Literal = null, bool HasGap = false);

    /// <summary>
    /// What a conditional branch tests: a comparison <c>Left Operator Right</c> (<c>==</c>, <c>===</c>, <c>&lt;</c>, <c>&lt;=</c>, <c>&gt;</c>,
    /// <c>&gt;=</c>), or <see cref="Truthy"/> with no right operand for a branch on the truth of one value.
    /// </summary>
    internal sealed record AbcCondition(string Operator, AbcSiteValue Left, AbcSiteValue? Right)
    {
        public const string Truthy = "truthy";
    }

    /// <summary>
    /// What must hold for the code to run: a condition and the truth value it has on the way to the code (a <c>!=</c> or <c>!&lt;</c> test is
    /// a comparison with <paramref name="WhenTrue"/> false); or, when the condition cannot be derived, <paramref name="UnknownReason"/>
    /// with no condition; or <paramref name="AnyOf"/>, the code runs when every guard of any one of the alternatives holds.
    /// A guard that cannot be derived is stated, never left out: code with no guards runs on every path.
    /// </summary>
    internal sealed record AbcGuard(AbcCondition? Condition, bool WhenTrue, string? UnknownReason = null, IReadOnlyList<IReadOnlyList<AbcGuard>>? AnyOf = null)
    {
        public static AbcGuard Unknown(string reason) => new(null, false, reason);

        public static AbcGuard Either(IReadOnlyList<IReadOnlyList<AbcGuard>> alternatives) => new(null, false, null, alternatives);

        /// <summary>Whether a condition of the guard has a part the walker could not describe, so another guard with the same text may test something else.</summary>
        public bool TestsSomethingUndescribed => Condition is { } condition && (condition.Left.HasGap || condition.Right is { HasGap: true });
    }

    /// <summary>A value an argument can be on one path (a constant, or a source when it is not one) and the guards of that path.</summary>
    internal sealed record AbcChoice(AbcSiteValue Value, IReadOnlyList<AbcGuard> Guards);

    /// <summary>
    /// An argument of a call. <paramref name="Choices"/> lists every value the argument may be on the paths that met (a conditional
    /// expression, a register assigned on one path): constants and non-constant arms with their source, each with the guards of its path.
    /// It is empty for a value that no paths met, and states one unknown choice when the paths are too many to list.
    /// </summary>
    internal sealed record AbcSiteArgument(AbcSiteValue Value, IReadOnlyList<AbcChoice> Choices);

    /// <summary>
    /// One call instruction with its arguments and the conditions guarding it, outermost first (see <see cref="AbcGuardAnalysis"/>). A call
    /// with no guards runs on every path that returns; a guard that cannot be derived is listed as unknown.
    /// </summary>
    /// <param name="Offset">The bytecode offset of the call instruction within its method.</param>
    internal sealed record AbcCallSite(int Offset, string Callee, IReadOnlyList<AbcSiteArgument> Arguments, IReadOnlyList<AbcGuard> Guards);
}
