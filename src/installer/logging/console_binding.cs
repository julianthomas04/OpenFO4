namespace AssetConverter.Logging
{
    /// <summary>Where <see cref="ConsoleCapture"/> reads and replaces the console writers; <see cref="Process"/> is the real, process-wide console.</summary>
    internal sealed record ConsoleBinding(Func<StandardStream, TextWriter> Get, Action<StandardStream, TextWriter> Set)
    {
        public static ConsoleBinding Process { get; } = new(
            stream => stream == StandardStream.Output ? Console.Out : Console.Error,
            (stream, writer) =>
            {
                if (stream == StandardStream.Output) Console.SetOut(writer);
                else Console.SetError(writer);
            });
    }
}
