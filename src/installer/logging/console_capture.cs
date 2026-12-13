namespace AssetConverter.Logging
{
    /// <summary>Replaces <see cref="Console.Out"/> and <see cref="Console.Error"/> with tee writers for its lifetime, then restores the originals.</summary>
    public sealed class ConsoleCapture : IDisposable
    {
        private readonly ConsoleBinding _console;
        private readonly TextWriter _originalOut;
        private readonly TextWriter _originalError;
        private readonly TeeTextWriter _out;
        private readonly TeeTextWriter _error;
        private bool _disposed;

        private ConsoleCapture(ILineSink sink, ConsoleBinding console)
        {
            _console = console;
            _originalOut = console.Get(StandardStream.Output);
            _originalError = console.Get(StandardStream.Error);
            _out = new TeeTextWriter(_originalOut, sink, isError: false);
            _error = new TeeTextWriter(_originalError, sink, isError: true);
            console.Set(StandardStream.Output, _out);
            console.Set(StandardStream.Error, _error);
        }

        /// <summary>Captures the whole process: every thread, including the ones that run outside the caller's execution context (the UI thread, the cancel handlers).</summary>
        public static ConsoleCapture Start(ILineSink sink) => new(sink, ConsoleBinding.Process);

        /// <summary>Captures through <paramref name="console"/>, which lets a test confine the capture to one execution context.</summary>
        internal static ConsoleCapture Start(ILineSink sink, ConsoleBinding console) => new(sink, console);

        /// <summary>Where a sink fault message goes without passing through the capture again.</summary>
        public TextWriter OriginalError => _originalError;

        public void Dispose()
        {
            if (_disposed) return;
            _disposed = true;
            _console.Set(StandardStream.Output, _originalOut);
            _console.Set(StandardStream.Error, _originalError);
            _out.Dispose();
            _error.Dispose();
        }
    }
}
