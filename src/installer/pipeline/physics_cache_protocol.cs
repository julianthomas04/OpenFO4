using System.Globalization;

namespace AssetConverter.Pipeline
{
    /// <summary>
    /// How the installer runs the engine's physics cache bake (<c>openfo4.exe --bake-physics-cache</c>) and reads what it prints. The
    /// engine mirrors these strings; its tests read the <c>const</c> declarations of this file, so each stays on one line.
    /// </summary>
    internal static class PhysicsCacheProtocol
    {
        public const string Argument = "--bake-physics-cache";
        public const string InstallDirVariable = "OPENFO4_INSTALL_DIR";

        public const string TotalPrefix = "physics-cache: total ";
        public const string ProgressPrefix = "physics-cache: progress ";
        public const string UpToDateLine = "physics-cache: up to date";
        public const string DonePrefix = "physics-cache: done ";

        public const string BuiltKey = "built";
        public const string ReusedKey = "reused";
        public const string BytesKey = "bytes";
        public const string SecondsKey = "secs";

        /// <returns>The message the engine printed in <paramref name="line"/>, or <c>null</c> for any other line, including a protocol line that is malformed.</returns>
        public static PhysicsCacheMessage? Parse(string line)
        {
            line = line.Trim();
            if (line == UpToDateLine)
                return new PhysicsCacheMessage.UpToDate();
            if (TryAfter(line, TotalPrefix, out string total))
                return TryCount(total, out long units) ? new PhysicsCacheMessage.Total(units) : null;
            if (TryAfter(line, ProgressPrefix, out string progress))
                return TryCount(progress, out long completed) ? new PhysicsCacheMessage.Progress(completed) : null;
            if (TryAfter(line, DonePrefix, out string done))
                return ParseDone(done);
            return null;
        }

        private static bool TryAfter(string line, string prefix, out string rest)
        {
            bool matches = line.StartsWith(prefix, StringComparison.Ordinal);
            rest = matches ? line[prefix.Length..] : "";
            return matches;
        }

        private static bool TryCount(string text, out long count) =>
            long.TryParse(text, NumberStyles.None, CultureInfo.InvariantCulture, out count);

        private static PhysicsCacheMessage.Done? ParseDone(string fields)
        {
            var values = new Dictionary<string, string>(StringComparer.Ordinal);
            foreach (string field in fields.Split(' ', StringSplitOptions.RemoveEmptyEntries))
            {
                int separator = field.IndexOf('=');
                if (separator <= 0 || !values.TryAdd(field[..separator], field[(separator + 1)..]))
                    return null;
            }
            if (!values.TryGetValue(BuiltKey, out string? built) || !TryCount(built, out long builtCount)
                || !values.TryGetValue(ReusedKey, out string? reused) || !TryCount(reused, out long reusedCount)
                || !values.TryGetValue(BytesKey, out string? bytes) || !TryCount(bytes, out long byteCount)
                || !values.TryGetValue(SecondsKey, out string? secs)
                || !double.TryParse(secs, NumberStyles.AllowDecimalPoint, CultureInfo.InvariantCulture, out double seconds))
                return null;
            return new PhysicsCacheMessage.Done(builtCount, reusedCount, byteCount, seconds);
        }
    }

    /// <summary>One line of the bake's stdout that the installer acts on.</summary>
    internal abstract record PhysicsCacheMessage
    {
        /// <summary>The units of work the bake has: its progress total.</summary>
        public sealed record Total(long Units) : PhysicsCacheMessage;

        /// <summary>The units completed so far, never fewer than in an earlier message.</summary>
        public sealed record Progress(long Completed) : PhysicsCacheMessage;

        /// <summary>Nothing to do: the cache already matches the install.</summary>
        public sealed record UpToDate : PhysicsCacheMessage;

        public sealed record Done(long Built, long Reused, long Bytes, double Seconds) : PhysicsCacheMessage;

        private PhysicsCacheMessage()
        {
        }
    }
}
