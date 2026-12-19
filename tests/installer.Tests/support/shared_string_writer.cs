using System.Text;

namespace InstallerTests.Support
{
    /// <summary>A <see cref="StringWriter"/> that tolerates being written by tests running next to the one that reads it (a <see cref="StringBuilder"/> read during a write can throw).</summary>
    internal sealed class SharedStringWriter : StringWriter
    {
        private readonly object _gate = new();

        public string Text
        {
            get
            {
                lock (_gate) return ToString();
            }
        }

        public override void Write(char value)
        {
            lock (_gate) base.Write(value);
        }

        public override void Write(char[] buffer, int index, int count)
        {
            lock (_gate) base.Write(buffer, index, count);
        }

        public override void Write(string? value)
        {
            lock (_gate) base.Write(value);
        }

        public override void Write(ReadOnlySpan<char> buffer)
        {
            lock (_gate) base.Write(buffer);
        }

        public override void WriteLine()
        {
            lock (_gate) base.WriteLine();
        }

        public override void WriteLine(string? value)
        {
            lock (_gate) base.WriteLine(value);
        }

        public override void WriteLine(ReadOnlySpan<char> buffer)
        {
            lock (_gate) base.WriteLine(buffer);
        }
    }
}
