using System.Text;
using AssetConverter.Logging;

namespace InstallerTests.Support
{
    /// <summary>
    /// Console redirection that follows the execution context instead of the process. The process-wide <see cref="Console.Out"/> and
    /// <see cref="Console.Error"/> are replaced once, when this type is first used, by routers; a write goes to the writer redirected in
    /// the writing flow (the test and whatever it starts through <see cref="Task.Run(Action)"/>, threads or the thread pool) and otherwise
    /// to the fallback, which starts as the console that was there before. Nothing in the test process calls <see cref="Console.SetOut"/>
    /// or <see cref="Console.SetError"/> afterwards: a process-wide capture replaces the fallback through <see cref="Process"/>, so the
    /// routers stay installed and no writer can ever end up writing back into the router it was meant to sit behind.
    /// </summary>
    internal static class FlowConsole
    {
        private static readonly Router OutRouter = new(StandardStream.Output);
        private static readonly Router ErrorRouter = new(StandardStream.Error);

        static FlowConsole()
        {
            OutRouter.Install();
            ErrorRouter.Install();
        }

        /// <summary>For <see cref="ConsoleCapture.Start(ILineSink, ConsoleBinding)"/>: a capture that sees only this flow.</summary>
        public static ConsoleBinding Binding { get; } = new(stream => RouterOf(stream).Effective, (stream, writer) => RouterOf(stream).Redirected = writer);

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
            ArgumentNullException.ThrowIfNull(writer);
            Router router = RouterOf(stream);
            TextWriter? previous = router.Redirected;
            router.Redirected = writer;
            return new Restore(() => router.Redirected = previous);
        }

        private sealed class Restore(Action restore) : IDisposable
        {
            private Action? _restore = restore;

            public void Dispose() => Interlocked.Exchange(ref _restore, null)?.Invoke();
        }

        private sealed class Router(StandardStream stream) : TextWriter
        {
            private readonly AsyncLocal<TextWriter?> _redirected = new();
            private volatile TextWriter _fallback = Null;

            public StandardStream Stream { get; } = stream;

            public TextWriter? Redirected
            {
                get => _redirected.Value;
                set => _redirected.Value = value;
            }

            public TextWriter Fallback
            {
                get => _fallback;
                set => _fallback = value ?? throw new ArgumentNullException(nameof(value));
            }

            public TextWriter Effective => _redirected.Value ?? _fallback;

            public override Encoding Encoding => Effective.Encoding;

            public override IFormatProvider FormatProvider => Effective.FormatProvider;

            /// <summary>Makes the console that is there now the fallback and puts this router in front of it; called once per router.</summary>
            public void Install()
            {
                if (Stream == StandardStream.Output)
                {
                    _fallback = Console.Out;
                    Console.SetOut(this);
                }
                else
                {
                    _fallback = Console.Error;
                    Console.SetError(this);
                }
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
