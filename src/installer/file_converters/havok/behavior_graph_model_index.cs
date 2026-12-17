using System.Runtime.ExceptionServices;

namespace AssetConverter.Havok
{
    /// <param name="Models">Model path to the behavior graph project paths the model names, in block order without repeats; see <see cref="BehaviorGraphModelIndex"/> for the form of both.</param>
    /// <param name="NifsRead">NIFs whose header was read.</param>
    /// <param name="UnreadableModels">Model keys (see <see cref="BehaviorGraphModelIndex"/>) of the NIFs whose header or graph block could not be read, in ordinal order.</param>
    /// <param name="ModelsWithSeveralGraphs">Models in <paramref name="Models"/> that name more than one distinct graph project.</param>
    /// <param name="Problems">One line per NIF that could not be read or whose graph reference is unusable.</param>
    public sealed record BehaviorGraphModelIndexResult(
        IReadOnlyDictionary<string, IReadOnlyList<string>> Models, int NifsRead, IReadOnlyList<string> UnreadableModels, int ModelsWithSeveralGraphs, IReadOnlyList<string> Problems)
    {
        public int Unreadable => UnreadableModels.Count;
    }

    /// <summary>
    /// Which behavior graphs each model runs: the BSBehaviorGraphExtraData of the staged NIFs, written as one JSON file below the converted
    /// meshes. The converted model carries no trace of its graphs, so this is the only link from a model to the graph unit the
    /// <see cref="HavokGraphUnits"/> conversion wrote.
    /// <para>
    /// The file is <c>{"version": 1, "models": {"&lt;model&gt;": ["&lt;project&gt;", ...]}}</c>. A model key is the NIF's path relative to the meshes
    /// folder, lower case, '/' separated, with the ".nif" extension. A project value is the project file as the NIF names it, in the same
    /// form (lower case, '/' separated, a leading "meshes/" dropped) with the ".hkx" extension kept; its folder is the graph unit's folder
    /// below the converted meshes, and the converted project is the value with ".hkx" replaced by ".project.json". Values are always an array,
    /// in block order without repeats, one entry for the usual model with one graph. Keys are in ordinal order, so equal models give equal bytes.
    /// The lower case is the form of the database's model paths, not the on-disk spelling: the converted folders keep the archive's casing,
    /// so a reader finds them by comparing without regard to case.
    /// </para>
    /// </summary>
    public static class BehaviorGraphModelIndex
    {
        public const string FileName = "behavior_graphs.json";
        public const int Version = 1;

        /// <summary>
        /// Model keys that may be unreadable without failing the index; any other unreadable NIF refuses it, because an index built from the rest
        /// would silently lack that model. Empty, and the limit is zero, on a measurement: a real run on 17 December 2026 read all 159,866 staged
        /// base-game NIFs and found 0 unreadable. A model that a later game version or archive makes unreadable is named here once it is known to be harmless.
        /// </summary>
        public static readonly IReadOnlySet<string> UnreadableModelExceptions = new HashSet<string>(StringComparer.Ordinal);

        private const string MeshesPrefix = "meshes/";

        private sealed record Document(int Version, SortedDictionary<string, string[]> Models);

        private sealed record Outcome(string Key, IReadOnlyList<string> Projects, string? Problem = null, bool Unreadable = false);

        /// <summary>Reads every NIF below <paramref name="stagedMeshes"/> (the staged Meshes folder), in parallel.</summary>
        /// <exception cref="DirectoryNotFoundException"><paramref name="stagedMeshes"/> does not exist.</exception>
        /// <exception cref="OperationCanceledException">The scan was cancelled.</exception>
        public static BehaviorGraphModelIndexResult Build(string stagedMeshes, int degreeOfParallelism, CancellationToken ct) =>
            Build(stagedMeshes, degreeOfParallelism, NifBehaviorGraphReader.Read, ct);

        /// <param name="readGraphFiles">Reads the graph project paths a NIF names; an exception it throws other than the reader's own and I/O errors ends the scan with that exception.</param>
        internal static BehaviorGraphModelIndexResult Build(
            string stagedMeshes, int degreeOfParallelism, Func<string, IReadOnlyList<string>> readGraphFiles, CancellationToken ct)
        {
            ArgumentException.ThrowIfNullOrEmpty(stagedMeshes);

            string[] nifs = NifConverter.EnumerateNifs(stagedMeshes);
            var outcomes = new Outcome[nifs.Length];
            var options = new ParallelOptions { MaxDegreeOfParallelism = degreeOfParallelism, CancellationToken = ct };
            try
            {
                Parallel.For(0, nifs.Length, options, i => outcomes[i] = Index(nifs[i], stagedMeshes, readGraphFiles));
            }
            catch (AggregateException e)
            {
                ExceptionDispatchInfo.Capture(e.Flatten().InnerExceptions[0]).Throw();
            }

            var models = outcomes.Where(outcome => outcome.Projects.Count > 0).OrderBy(outcome => outcome.Key, StringComparer.Ordinal)
                .ToDictionary(outcome => outcome.Key, outcome => outcome.Projects);
            return new BehaviorGraphModelIndexResult(
                models, nifs.Length, [.. outcomes.Where(outcome => outcome.Unreadable).Select(outcome => outcome.Key).Order(StringComparer.Ordinal)],
                models.Values.Count(projects => projects.Count > 1),
                [.. outcomes.Where(outcome => outcome.Problem is not null).Select(outcome => $"{outcome.Key}: {outcome.Problem}").Order(StringComparer.Ordinal)]);
        }

        /// <summary>Fails when the result is not a usable index: NIFs were read, problems arose and none could be indexed, or a NIF outside <see cref="UnreadableModelExceptions"/> is unreadable.</summary>
        /// <exception cref="InvalidOperationException">The result must not be written as the index.</exception>
        public static void RequireUsable(BehaviorGraphModelIndexResult result) => RequireUsable(result, UnreadableModelExceptions);

        internal static void RequireUsable(BehaviorGraphModelIndexResult result, IReadOnlySet<string> unreadableExceptions)
        {
            ArgumentNullException.ThrowIfNull(result);
            ArgumentNullException.ThrowIfNull(unreadableExceptions);
            if (result.NifsRead > 0 && result.Models.Count == 0 && result.Problems.Count > 0)
                throw new InvalidOperationException($"None of the {result.NifsRead} staged NIFs could be indexed ({result.Problems.Count} problems, {result.Unreadable} unreadable); not writing an empty index.");
            var unexpected = result.UnreadableModels.Where(model => !unreadableExceptions.Contains(model)).ToList();
            if (unexpected.Count > 0)
                throw new InvalidOperationException(
                    $"{unexpected.Count} of {result.NifsRead} staged NIFs are unreadable and not listed as exceptions ({string.Join(", ", unexpected.Take(5))}{(unexpected.Count > 5 ? ", ..." : "")}); the index would lack their models.");
        }

        /// <summary>Replaces the index file; the keys are written in ordinal order, so the same models always give the same bytes.</summary>
        public static void Write(string path, IReadOnlyDictionary<string, IReadOnlyList<string>> models) =>
            AtomicPublish.File(path, HavokJson.Serialize(new Document(Version, new SortedDictionary<string, string[]>(
                models.ToDictionary(model => model.Key, model => model.Value.ToArray()), StringComparer.Ordinal))));

        /// <summary>The model's path as the index keys it; see the type's documentation.</summary>
        public static string ModelKey(string stagedMeshes, string nifPath) => Normalize(Path.GetRelativePath(stagedMeshes, nifPath));

        /// <summary>A graph project path as a NIF writes it, in the index's form; a leading Meshes folder, which some files name, is dropped.</summary>
        public static string ProjectKey(string graphFile)
        {
            string path = Normalize(graphFile).TrimStart('/');
            return path.StartsWith(MeshesPrefix, StringComparison.Ordinal) ? path[MeshesPrefix.Length..] : path;
        }

        private static string Normalize(string path) => path.Trim().Replace('\\', '/').ToLowerInvariant();

        private static Outcome Index(string nif, string stagedMeshes, Func<string, IReadOnlyList<string>> readGraphFiles)
        {
            string key = ModelKey(stagedMeshes, nif);
            IReadOnlyList<string> graphFiles;
            try
            {
                graphFiles = readGraphFiles(nif);
            }
            catch (Exception e) when (e is NifBehaviorGraphException or IOException or UnauthorizedAccessException)
            {
                return new Outcome(key, [], $"unreadable, {e.Message}", Unreadable: true);
            }

            var projects = graphFiles.Select(ProjectKey).Where(project => project.Length > 0).Distinct(StringComparer.Ordinal).ToList();
            return projects.Count == 0 && graphFiles.Count > 0
                ? new Outcome(key, [], "its behavior graph extra data names no project file")
                : new Outcome(key, projects);
        }
    }
}
