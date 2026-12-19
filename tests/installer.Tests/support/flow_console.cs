using System.Text;
using AssetConverter.Logging;

namespace InstallerTests.Support
{
    /// <summary>
    /// Console redirection that follows the execution context instead of the process. The process-wide <see cref="Console.Out"/> and
    /// <see cref="Console.Error"/> are replaced once, when this type is first used, by routers; a write goes to the writer redirected in
    /// the writing flow (the test and whatever it starts through <see cref="Task.Run(Action)"/>, threads or the thread pool) and otherwise
    /// to the fallback, which starts as the console that was there before. A process-wide capture replaces the fallback through
    /// <see cref="Process"/>, so the routers stay installed and no writer can ever end up writing back into the router it was meant to sit
    /// behind. Code that replaces the console itself (anything bound to the real console, such as the default
    /// <c>ConsoleBinding.Process</c> of the product) would displace the routers for every test running at that moment; that is detected
    /// and fails the next redirect or fallback change with an <see cref="InvalidOperationException"/> that names the problem.
    /// </summary>
    internal static class FlowConsole
    {
        private static readonly Router OutRouter = new(StandardStream.Output, () => Console.Out, Console.SetOut);
        private static readonly Router ErrorRouter = new(StandardStream.Error, () => Console.Error, Console.SetError);
        static FlowConsole()
        {
            OutRouter.Install();
            ErrorRouter.Install();
        }

        /// <summary>For <see cref="ConsoleCapture.Start(ILineSink, ConsoleBinding)"/>: a capture that sees only this flow.</summary>
        public static ConsoleBinding Binding { get; } = new(stream => RouterOf(stream).Effective, (stream, writer) => RouterOf(stream).Redirect(writer));

        /// <summary>
        /// For tests of a capture of the whole process: reads and replaces the fallback, the writer for everything written outside a
        /// redirected flow. Replacing it is visible to every test at once, so the tests that do belong in the "Console redirection" collection.
        /// </summary>
        public static ConsoleBinding Process { get; } = new(stream => RouterOf(stream).Fallback, (stream, writer) => RouterOf(stream).Fallback = writer);

        public static IDisposable RedirectOut(TextWriter writer) => Redirect(StandardStream.Output, writer);

        public static IDisposable RedirectError(TextWriter writer) => Redirect(StandardStream.Error, writer);

        private static Router RouterOf(StandardStream stream) => stream == StandardStream.Output ? OutRouter : ErrorRouter;

        private static Restore Redirect(StandardStream stream, TextWriter writer)
        {
            Router router = RouterOf(stream);
            TextWriter? previous = router.Redirected;
            router.Redirect(writer);
            return new Restore(() => router.Redirected = previous);
        }

        private sealed class Restore(Action restore) : IDisposable
        {
            private Action? _restore = restore;

            public void Dispose() => Interlocked.Exchange(ref _restore, null)?.Invoke();
        }

        /// <summary>Writes to the redirected writer of the writing flow, else to the fallback. <paramref name="readConsole"/> and <paramref name="replaceConsole"/> are the console it sits in front of.</summary>
        internal sealed class Router(StandardStream stream, Func<TextWriter> readConsole, Action<TextWriter> replaceConsole) : TextWriter
        {
            private readonly AsyncLocal<TextWriter?> _redirected = new();
            private volatile TextWriter _fallback = Null;
            private TextWriter? _installed;
            private string? _displacement;

            public TextWriter? Redirected
            {
                get => _redirected.Value;
                set => _redirected.Value = value;
            }

            public TextWriter Fallback
            {
                get => _fallback;
                set
                {
                    ArgumentNullException.ThrowIfNull(value);
                    ThrowIfDisplaced();
                    if (ReferenceEquals(value, this) || ReferenceEquals(value, _installed))
                        throw new ArgumentException($"The fallback of the {stream} router cannot be the router itself or the console wrapper around it: every write would recurse.", nameof(value));
                    _fallback = value;
                }
            }

            public TextWriter Effective
            {
                get
                {
                    NoteIfDisplaced();
                    return _redirected.Value ?? _fallback;
                }
            }

            public override Encoding Encoding => Effective.Encoding;

            public override IFormatProvider FormatProvider => Effective.FormatProvider;

            /// <summary>Makes the console that is there now the fallback and puts this router in front of it; called once per router.</summary>
            public void Install()
            {
                _fallback = readConsole();
                replaceConsole(this);
                _installed = readConsole();
            }

            /// <summary>Redirects the writing flow to <paramref name="writer"/> until it is redirected again.</summary>
            public void Redirect(TextWriter writer)
            {
                ArgumentNullException.ThrowIfNull(writer);
                ThrowIfDisplaced();
                Redirected = writer;
            }

            private bool IsDisplaced => !ReferenceEquals(readConsole(), _installed);

            // A write that gets here while the console is not the router has come through a writer that replaced it, and a replacement that
            // was already undone cannot be seen any more, so the write is the moment to remember it.
            private void NoteIfDisplaced()
            {
                if (IsDisplaced) _displacement ??= DescribeDisplacement();
            }

            private void ThrowIfDisplaced()
            {
                if (IsDisplaced)
                {
                    _displacement ??= DescribeDisplacement();
                    replaceConsole(this);
                    _installed = readConsole();
                }

                string? displacement = Interlocked.Exchange(ref _displacement, null);
                if (displacement != null) throw new InvalidOperationException(displacement);
            }

            private string DescribeDisplacement()
            {
                string console = stream == StandardStream.Output ? "Out" : "Error";
                return $"Console.{console} was replaced by something other than the FlowConsole router. Parallel tests write to it, so no test may call Console.Set{console}, or " +
                    $"use the default ConsoleBinding.Process, while tests run; pass FlowConsole.Process (or FlowConsole.Binding) instead. The test that throws this only detected the swap; " +
                    $"the swapping code ran earlier, possibly in another test. Detected at:{Environment.NewLine}{Environment.StackTrace}";
            }

            public override void Write(char value) => Effective.Write(value);

            public override void Write(char[] buffer, int index, int count) => Effective.Write(buffer, index, count);

            public override void Write(string? value) => Effective.Write(value);

            public override void Write(ReadOnlySpan<char> buffer) => Effective.Write(buffer);

            public override void WriteLine() => Effective.WriteLine();

            public override void WriteLine(string? value) => Effective.WriteLine(value);

            public override void WriteLine(ReadOnlySpan<char> buffer) => Effective.WriteLine(buffer);

            public override void Flush() => Effective.Flush();
        }
    }
}
