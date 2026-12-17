using System.Collections.Concurrent;

namespace AssetConverter.Havok
{
    /// <param name="Models">Model path to behavior graph project path, both lower case with '/' separators and relative to the meshes folder.</param>
    /// <param name="NifsRead">NIFs whose header was read.</param>
    /// <param name="Problems">One line per NIF that could not be read or whose graph reference is unusable.</param>
    public sealed record BehaviorGraphModelIndexResult(IReadOnlyDictionary<string, string> Models, int NifsRead, IReadOnlyList<string> Problems);

    /// <summary>
    /// Which behavior graph each model runs: the BSBehaviorGraphExtraData of the staged NIFs, written as one JSON file below the converted
    /// meshes. The converted model carries no trace of its graph, so this is the only link from a model to the graph unit the
    /// <see cref="HavokGraphUnits"/> conversion wrote.
    /// </summary>
    public static class BehaviorGraphModelIndex
    {
        public const string FileName = "behavior_graphs.json";
        public const int Version = 1;

        private const string MeshesPrefix = "meshes/";

        private sealed record Document(int Version, SortedDictionary<string, string> Models);

        /// <summary>Reads every NIF below <paramref name="stagedMeshes"/> (the staged Meshes folder), in parallel.</summary>
        public static BehaviorGraphModelIndexResult Build(string stagedMeshes, int degreeOfParallelism, CancellationToken ct)
        {
            ArgumentException.ThrowIfNullOrEmpty(stagedMeshes);

            var models = new ConcurrentDictionary<string, string>(StringComparer.Ordinal);
            var problems = new ConcurrentBag<string>();
            string[] nifs = NifConverter.EnumerateNifs(stagedMeshes);
            var options = new ParallelOptions { MaxDegreeOfParallelism = degreeOfParallelism, CancellationToken = ct };
            Parallel.ForEach(nifs, options, nif => Index(nif, stagedMeshes, models, problems));

            return new BehaviorGraphModelIndexResult(
                models.OrderBy(entry => entry.Key, StringComparer.Ordinal).ToDictionary(entry => entry.Key, entry => entry.Value),
                nifs.Length, [.. problems.Order(StringComparer.Ordinal)]);
        }

        /// <summary>Replaces the index file; the keys are written in ordinal order, so the same models always give the same bytes.</summary>
        public static void Write(string path, IReadOnlyDictionary<string, string> models) =>
            AtomicPublish.File(path, HavokJson.Serialize(new Document(Version, new SortedDictionary<string, string>(models.ToDictionary(), StringComparer.Ordinal))));

        /// <summary>The model's path as the index keys it: relative to the meshes folder, lower case (like the database's model paths), '/' separated.</summary>
        public static string ModelKey(string stagedMeshes, string nifPath) => Normalize(Path.GetRelativePath(stagedMeshes, nifPath));

        /// <summary>A graph project path as a NIF writes it, in the index's form; a leading Meshes folder, which some files name, is dropped.</summary>
        public static string ProjectKey(string graphFile)
        {
            string path = Normalize(graphFile).TrimStart('/');
            return path.StartsWith(MeshesPrefix, StringComparison.Ordinal) ? path[MeshesPrefix.Length..] : path;
        }

        private static string Normalize(string path) => path.Trim().Replace('\\', '/').ToLowerInvariant();

        private static void Index(string nif, string stagedMeshes, ConcurrentDictionary<string, string> models, ConcurrentBag<string> problems)
        {
            string key = ModelKey(stagedMeshes, nif);
            IReadOnlyList<string> graphFiles;
            try
            {
                graphFiles = NifBehaviorGraphReader.Read(nif);
            }
            catch (Exception e) when (e is NifBehaviorGraphException or IOException or UnauthorizedAccessException)
            {
                problems.Add($"{key}: unreadable, {e.Message}");
                return;
            }

            var projects = graphFiles.Select(ProjectKey).Where(project => project.Length > 0).Distinct(StringComparer.Ordinal).ToList();
            if (projects.Count == 0)
            {
                if (graphFiles.Count > 0) problems.Add($"{key}: its behavior graph extra data names no project file");
                return;
            }
            if (projects.Count > 1)
                problems.Add($"{key}: names {projects.Count} behavior graphs ({string.Join(", ", projects)}); the first is indexed");
            models[key] = projects[0];
        }
    }
}
