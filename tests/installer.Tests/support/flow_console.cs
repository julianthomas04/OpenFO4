using System.Text;
using AssetConverter.Logging;

namespace InstallerTests.Support
{
    /// <summary>
    /// Console redirection that follows the execution context instead of the process. The process-wide <see cref="Console.Out"/> and
    /// <see cref="Console.Error"/> are replaced once by routers; a write goes to the writer redirected in the writing flow (the test
    /// and whatever it starts through <see cref="Task.Run(Action)"/>, threads or the thread pool) and otherwise to the console that was
    /// there before, so tests running in parallel never receive each other's lines.
    /// </summary>
    internal static class FlowConsole
    {
        private static readonly object InstallGate = new();
        private static readonly Router OutRouter = new(StandardStream.Output);
        private static readonly Router ErrorRouter = new(StandardStream.Error);

        /// <summary>For <see cref="ConsoleCapture.Start(ILineSink, ConsoleBinding)"/>: a capture that sees only this flow.</summary>
        public static ConsoleBinding Binding { get; } = new(stream => RouterOf(stream).Effective, (stream, writer) => RouterOf(stream).Redirected = writer);

        public static IDisposable RedirectOut(TextWriter writer) => Redirect(StandardStream.Output, writer);

        public static IDisposable RedirectError(TextWriter writer) => Redirect(StandardStream.Error, writer);

        private static Router RouterOf(StandardStream stream)
        {
            Router router = stream == StandardStream.Output ? OutRouter : ErrorRouter;
            lock (InstallGate) router.EnsureInstalled();
            return router;
        }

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
            private TextWriter? _installed;

            public StandardStream Stream { get; } = stream;

            public TextWriter? Redirected
            {
                get => _redirected.Value;
                set => _redirected.Value = value;
            }

            public TextWriter Effective => _redirected.Value ?? _fallback;

            public override Encoding Encoding => Effective.Encoding;

            public override IFormatProvider FormatProvider => Effective.FormatProvider;

            /// <summary>Console wraps the router in a synchronized writer, so the router is installed once and recognised by that wrapper; a console replaced since becomes the new fallback.</summary>
            public void EnsureInstalled()
            {
                if (_installed != null && ReferenceEquals(Current, _installed)) return;
                _fallback = Current;
                if (Stream == StandardStream.Output) Console.SetOut(this);
                else Console.SetError(this);
                _installed = Current;
            }

            private TextWriter Current => Stream == StandardStream.Output ? Console.Out : Console.Error;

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
