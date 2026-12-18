using AssetConverter.Pipeline;
using SharpBSABA2.BA2Util;

namespace AssetConverter.Scripts
{
    /// <summary>
    /// Where the compiled scripts land: below the scripts folder at their path below the archives' (or the Data folder's) <c>Scripts</c> folder,
    /// lowercased with backslashes, so a script named <c>Fragments:Quests:QF_X</c> is <c>fragments\quests\qf_x.pex</c>.
    /// </summary>
    internal static class ScriptPaths
    {
        public const string Folder = @"Scripts\";
        public const string Extension = ".pex";

        // A drive ("c:") or a stream ("x.pex:s") needs the colon; the separator is what splits the segments.
        private static readonly char[] UnsafeSegmentCharacters = [.. Path.GetInvalidFileNameChars().Where(character => character != '\\')];

        /// <summary>Whether the archive entry <paramref name="archivePath"/> is a compiled script.</summary>
        public static bool IsScript(string archivePath) => ArchivePath.Matches(archivePath, Folder, Extension);

        /// <summary>The destination below the scripts folder of the compiled script at <paramref name="archivePath"/> (below <c>Scripts\</c>).</summary>
        public static string Destination(string archivePath) =>
            ArchivePath.Normalize(archivePath)[Folder.Length..].ToLowerInvariant();

        /// <summary>
        /// Whether the script at <paramref name="archivePath"/> (see <see cref="IsScript"/>) lands inside the scripts folder. Entry names come from
        /// archive content, so one that climbs out with <c>..</c>, starts at a root or a drive, or names a stream is not trusted.
        /// </summary>
        public static bool HasSafeDestination(string archivePath) =>
            Destination(archivePath).Split('\\').All(segment => segment is not ("" or "." or "..") && segment.IndexOfAny(UnsafeSegmentCharacters) < 0);

        /// <summary>The destination below the scripts folder of the script a record names (<c>Fragments:Quests:QF_X</c>).</summary>
        public static string OfScriptName(string scriptName) => scriptName.Replace(':', '\\').ToLowerInvariant() + Extension;
    }

    /// <summary>One place compiled scripts come from: an archive, or the loose files below <c>Data\Scripts</c>.</summary>
    /// <param name="Location">The archive's path, or for the loose files the Data folder.</param>
    /// <param name="EntryPaths">The script paths the source holds, relative to the archive or the Data folder (starting with <c>Scripts\</c>).</param>
    /// <param name="RejectedPaths">The script entries left out because their path does not stay inside the scripts folder (see <see cref="ScriptPaths.HasSafeDestination"/>).</param>
    internal sealed record ScriptSource(string Name, string Location, bool IsLoose, IReadOnlyList<string> EntryPaths, IReadOnlyList<string> RejectedPaths);

    /// <summary>A script entry of an archive that was left out because its path leads out of the scripts folder.</summary>
    internal sealed record RejectedScript(string Source, string EntryPath);

    /// <summary>A destination more than one source holds: the source that wins and the ones it overrides, in override order.</summary>
    internal sealed record ScriptOverride(string Destination, string Winner, IReadOnlyList<string> Overridden);

    /// <summary>What the extraction wrote.</summary>
    internal sealed record ScriptExtractionResult(int Files, long Bytes, IReadOnlyList<ScriptOverride> Overrides, IReadOnlyList<RejectedScript> Rejected);

    /// <summary>
    /// The compiled scripts of the game: every <c>Scripts\**\*.pex</c> of every archive in the Data folder, in <see cref="ScriptArchiveOrder"/>, then
    /// the loose files below <c>Data\Scripts</c>, which override every archive. Each destination is written once, by the source that wins it, with
    /// the bytes unchanged.
    /// </summary>
    internal sealed class ScriptExtraction
    {
        private readonly IReadOnlyList<ScriptSource> _sources;
        private readonly Dictionary<string, List<int>> _holders;

        private ScriptExtraction(IReadOnlyList<ScriptSource> sources)
        {
            _sources = sources;
            _holders = new Dictionary<string, List<int>>(StringComparer.Ordinal);
            for (int source = 0; source < sources.Count; source++)
                foreach (string destination in sources[source].EntryPaths.Select(ScriptPaths.Destination).Distinct(StringComparer.Ordinal))
                {
                    if (!_holders.TryGetValue(destination, out var holders))
                        _holders[destination] = holders = [];
                    holders.Add(source);
                }
        }

        /// <summary>The sources in override order, the loose files last.</summary>
        public IReadOnlyList<ScriptSource> Sources => _sources;

        public int FileCount => _holders.Count;

        /// <summary>Every script entry left out for a path that leaves the scripts folder.</summary>
        public IReadOnlyList<RejectedScript> Rejected =>
            [.. _sources.SelectMany(source => source.RejectedPaths.Select(path => new RejectedScript(source.Name, path)))];

        /// <summary>Every destination several sources hold, ordered by destination.</summary>
        public IReadOnlyList<ScriptOverride> Overrides =>
        [
            .. _holders.Where(pair => pair.Value.Count > 1).OrderBy(pair => pair.Key, StringComparer.Ordinal)
                .Select(pair => new ScriptOverride(pair.Key, _sources[pair.Value[^1]].Name, [.. pair.Value.SkipLast(1).Select(source => _sources[source].Name)])),
        ];

        /// <summary>Lists the scripts of every archive in <paramref name="gameDataDirectory"/> and of its loose <c>Scripts</c> folder.</summary>
        /// <exception cref="IOException">An archive or the loose folder cannot be read.</exception>
        /// <exception cref="InvalidDataException">An archive is not a readable BA2.</exception>
        public static ScriptExtraction Scan(string gameDataDirectory, IReadOnlyList<string> pluginOrder)
        {
            var archives = ScriptArchiveOrder.Sort(
                Directory.EnumerateFiles(gameDataDirectory, "*.ba2", SearchOption.TopDirectoryOnly).Select(Path.GetFileName).OfType<string>(), pluginOrder);
            var sources = archives.Select(name => ArchiveSource(Path.Combine(gameDataDirectory, name))).Where(source => source.EntryPaths.Count + source.RejectedPaths.Count > 0).ToList();
            var loose = LooseSource(gameDataDirectory);
            if (loose.EntryPaths.Count > 0) sources.Add(loose);
            return new ScriptExtraction(sources);
        }

        internal static ScriptExtraction From(IReadOnlyList<ScriptSource> sources) => new(sources);

        private static ScriptSource ArchiveSource(string archivePath)
        {
            BA2 archive;
            try
            {
                archive = new BA2(archivePath);
            }
            catch (Exception ex) when (ex is not IOException and not UnauthorizedAccessException)
            {
                throw new InvalidDataException($"{archivePath} is not a readable BA2 archive: {ex.Message}", ex);
            }
            try
            {
                var scripts = archive.Files.Select(file => file.FullPath).Where(ScriptPaths.IsScript).ToLookup(ScriptPaths.HasSafeDestination);
                return new ScriptSource(Path.GetFileName(archivePath), archivePath, IsLoose: false, [.. scripts[true]], [.. scripts[false]]);
            }
            finally
            {
                archive.Close();
            }
        }

        private static ScriptSource LooseSource(string gameDataDirectory)
        {
            string folder = Path.Combine(gameDataDirectory, "Scripts");
            var files = Directory.Exists(folder)
                ? Directory.EnumerateFiles(folder, "*" + ScriptPaths.Extension, SearchOption.AllDirectories)
                    .Select(file => ScriptPaths.Folder + Path.GetRelativePath(folder, file))
                    .ToList()
                : [];
            return new ScriptSource(@"Data\Scripts (loose files)", gameDataDirectory, IsLoose: true, files, RejectedPaths: []);
        }

        /// <summary>Writes every script below <paramref name="scriptsOut"/>, ticking <paramref name="progressPhase"/> once per file.</summary>
        /// <exception cref="InvalidOperationException">A script failed to extract.</exception>
        public ScriptExtractionResult Extract(string scriptsOut, MemoryBudget memory, int progressPhase = -1, CancellationToken ct = default)
        {
            Directory.CreateDirectory(scriptsOut);
            int files = 0;
            long bytes = 0;
            for (int source = 0; source < _sources.Count; source++)
            {
                ct.ThrowIfCancellationRequested();
                var (written, writtenBytes) = _sources[source].IsLoose
                    ? CopyLoose(source, scriptsOut, progressPhase, ct)
                    : ExtractArchive(source, scriptsOut, memory, progressPhase, ct);
                files += written;
                bytes += writtenBytes;
            }
            return new ScriptExtractionResult(files, bytes, Overrides, Rejected);
        }

        private bool Wins(int source, string archivePath) =>
            _holders.TryGetValue(ScriptPaths.Destination(archivePath), out var holders) && holders[^1] == source;

        private (int Files, long Bytes) ExtractArchive(int source, string scriptsOut, MemoryBudget memory, int progressPhase, CancellationToken ct)
        {
            string archivePath = _sources[source].Location;
            var result = BA2ParallelUnpacker.Unpack(archivePath, scriptsOut, memory, quiet: true, progressPhase: progressPhase,
                entryFilter: path => ScriptPaths.IsScript(path) && Wins(source, path), ct: ct, destinationOf: ScriptPaths.Destination);
            if (!result.AllSucceeded)
                throw new InvalidOperationException($"{result.Failed} of {result.Total} scripts failed to extract from {archivePath}.");
            return (result.Succeeded, result.BytesWritten);
        }

        private (int Files, long Bytes) CopyLoose(int source, string scriptsOut, int progressPhase, CancellationToken ct)
        {
            int files = 0;
            long bytes = 0;
            foreach (string entry in _sources[source].EntryPaths.Where(entry => Wins(source, entry)))
            {
                ct.ThrowIfCancellationRequested();
                string target = Path.Combine(scriptsOut, ScriptPaths.Destination(entry));
                Directory.CreateDirectory(Path.GetDirectoryName(target)!);
                File.Copy(Path.Combine(_sources[source].Location, entry), target, overwrite: true);
                bytes += new FileInfo(target).Length;
                files++;
                Progress.InstallProgress.Tick(progressPhase);
            }
            return (files, bytes);
        }
    }
}
