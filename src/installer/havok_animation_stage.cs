using System.Diagnostics;
using System.Globalization;
using AssetConverter.Havok;
using AssetConverter.Pipeline;
using AssetConverter.Progress;
using SharpBSABA2.BA2Util;

namespace AssetConverter
{
    /// <summary>
    /// Havok animation install stage: extracts every .hkx file from Animations.ba2 into staging, then converts every skeleton unit under
    /// staging\Meshes\Actors (archive casing) into glTF skeleton + clip packs under assets\meshes\Actors, every skeleton-less behavior
    /// graph unit elsewhere below staging\Meshes into JSON at the mirrored path under assets\meshes, and indexes which graph each
    /// staged model names.
    /// </summary>
    public static class HavokAnimationStage
    {
        public const string ArchiveName = "Fallout4 - Animations.ba2";

        private const string ArchiveMeshesFolder = "Meshes";
        private const int OpaqueClassesListed = 12;
        private const int ProblemsListed = 20;

        /// <summary>
        /// Names the extraction of all .hkx files, not the actor ones an earlier installer staged under the plain "extracted-hkx" marker:
        /// an install that carries only that marker has no non-actor .hkx files staged, so it extracts the archive again.
        /// </summary>
        internal const string HkxMarkerSuffix = "extracted-all-hkx";

        public sealed record Summary(
            int Creatures, int CreaturesFailed, int Skeletons, int ClipsOk, int ClipsFailed, int NonAnimationFiles,
            int TracksDropped, int ReferenceFramesRejected, int Packs, long Bytes, TimeSpan Elapsed, int BehaviorsConverted, int BehaviorsFailed,
            int NonBehaviorFiles, IReadOnlyDictionary<string, int> OpaqueClasses, int GraphUnits);

        /// <summary>The .hkx files of the animation archive, as the staging extraction takes them; the archive's text files are left out.</summary>
        internal static StagingSource HkxSource { get; } = new(ArchiveName, $".{ArchiveName}.{HkxMarkerSuffix}", IsHkx)
        {
            MissingArchiveMessage = path => $"ERROR: {path} not found; .hkx files were not extracted and no animations can be converted.",
        };

        /// <summary>Extracts the .hkx files; the marker is only written when every entry extracted cleanly.</summary>
        internal static void ExtractHkx(InstallLocations paths, MemoryBudget memory, int progressPhase = -1, CancellationToken ct = default)
        {
            using var extraction = StagingExtraction.Open(paths.GameDataDirectory, paths.StagingRoot, [HkxSource], memory);
            InstallProgress.AddTotal(progressPhase, extraction.WrittenFiles.Count);
            extraction.Run(progressPhase, ct);
        }

        /// <summary>
        /// The staged NIFs whose converted GLBs are the render skeletons the units bind to: the only NIF output <see cref="Convert"/> needs.
        /// Works from the staged .hkx files alone, before any GLB exists.
        /// </summary>
        public static IReadOnlyList<string> RenderSkeletonSources(string stagingRoot, string meshesOut)
        {
            string actorsSource = ActorsSource(stagingRoot);
            string actorsOutput = ActorsOutput(meshesOut);
            return HavokSkeletonUnits.Discover(actorsSource, actorsOutput)
                .Select(unit => HavokSkeletonUnits.RenderSkeletonSource(unit, actorsSource, actorsOutput))
                .Distinct(StringComparer.OrdinalIgnoreCase)
                .ToList();
        }

        private static string ActorsSource(string stagingRoot) => Path.Combine(stagingRoot, ArchiveMeshesFolder, HavokPaths.ActorsFolder);

        private static string ActorsOutput(string meshesOut) => Path.Combine(meshesOut, HavokPaths.ActorsFolder);

        private static string MeshesSource(string stagingRoot) => Path.Combine(stagingRoot, ArchiveMeshesFolder);

        public static Summary Convert(string stagingRoot, string meshesOut, MemoryBudget memory, CancellationToken ct = default)
        {
            var timer = Stopwatch.StartNew();
            string actorsSource = ActorsSource(stagingRoot);
            var units = HavokSkeletonUnits.Discover(actorsSource, ActorsOutput(meshesOut));
            var graphUnits = HavokGraphUnits.Discover(MeshesSource(stagingRoot), meshesOut);
            ReportNothingToConvert(actorsSource, units);
            var orphanClips = CountOrphanClips(actorsSource, units);
            int dop = Math.Min(Environment.ProcessorCount, 12);

            var phase = InstallProgress.BeginPhase(InstallSteps.ConvertAnimations, units.Count + graphUnits.Count);
            var reports = new List<HavokCreatureReport>();
            int failedCreatures = 0;
            foreach (var unit in units)
            {
                ct.ThrowIfCancellationRequested();
                InstallProgress.SetDetail(phase, unit.Label);
                var report = ConvertUnit(unit, dop, memory, ct);
                if (report is null) failedCreatures++; else reports.Add(report);
                InstallProgress.Tick(phase);
            }
            var graphReports = new List<HavokBehaviorReport>();
            foreach (var unit in graphUnits)
            {
                ct.ThrowIfCancellationRequested();
                InstallProgress.SetDetail(phase, unit.Label);
                graphReports.Add(ConvertGraphUnit(unit, ct));
                InstallProgress.Tick(phase);
            }
            InstallProgress.EndPhase(phase);
            var behaviorReports = reports.Select(r => r.Behaviors).Concat(graphReports).ToList();

            foreach (var (label, count) in orphanClips)
                Console.Error.WriteLine($"  ERROR {label}: no skeleton unit covers this Animations folder; {count} clip file(s) skipped");

            timer.Stop();
            var summary = new Summary(
                Creatures: units.Count, CreaturesFailed: failedCreatures, Skeletons: reports.Count,
                ClipsOk: reports.Sum(r => r.ClipsOk), ClipsFailed: reports.Sum(r => r.ClipsFailed) + orphanClips.Sum(o => o.Count),
                NonAnimationFiles: reports.Sum(r => r.NonAnimationFiles), TracksDropped: reports.Sum(r => r.TracksDropped),
                ReferenceFramesRejected: reports.Sum(r => r.ReferenceFramesRejected), Packs: reports.Sum(r => r.Packs),
                Bytes: reports.Sum(r => r.BytesWritten), Elapsed: timer.Elapsed,
                BehaviorsConverted: behaviorReports.Sum(r => r.Converted), BehaviorsFailed: behaviorReports.Sum(r => r.Failed),
                NonBehaviorFiles: behaviorReports.Sum(r => r.NotBehaviorFiles), OpaqueClasses: SumOpaqueClasses(behaviorReports),
                GraphUnits: graphUnits.Count);
            Console.WriteLine(
                $"Havok animations: {summary.Creatures} creatures ({summary.CreaturesFailed} failed), {summary.Skeletons} skeletons, " +
                $"{summary.ClipsOk} clips ok / {summary.ClipsFailed} failed, {summary.NonAnimationFiles} non-animation files skipped, {summary.TracksDropped} out-of-skeleton tracks dropped, " +
                $"{summary.ReferenceFramesRejected} reference frames rejected, {summary.Packs} packs, {ByteFormat.Format(summary.Bytes)}, {summary.Elapsed.TotalSeconds.ToString("F1", CultureInfo.InvariantCulture)}s");
            Console.WriteLine(
                $"Havok behaviors: {summary.BehaviorsConverted} files converted ({summary.GraphUnits} graph-only units without a skeleton), {summary.BehaviorsFailed} failed, {summary.NonBehaviorFiles} other .hkx files skipped, " +
                $"{summary.OpaqueClasses.Values.Sum()} objects of {summary.OpaqueClasses.Count} classes kept opaque{OpaqueClassList(summary.OpaqueClasses)}");
            return summary;
        }

        /// <summary>
        /// Writes the index of which behavior graph each staged model names, next to the converted meshes. Reads every staged NIF, so it runs
        /// once all mesh archives are extracted.
        /// </summary>
        /// <exception cref="DirectoryNotFoundException">The staged meshes do not exist.</exception>
        /// <exception cref="InvalidOperationException">The scan did not produce a usable index (see <see cref="BehaviorGraphModelIndex.RequireUsable"/>); none is written.</exception>
        public static BehaviorGraphModelIndexResult IndexBehaviorGraphModels(string stagingRoot, string meshesOut, CancellationToken ct = default)
        {
            var timer = Stopwatch.StartNew();
            string stagedMeshes = MeshesSource(stagingRoot);
            if (!Directory.Exists(stagedMeshes))
                throw new DirectoryNotFoundException($"The staged meshes '{stagedMeshes}' do not exist; the models' behavior graphs cannot be indexed.");

            var result = BehaviorGraphModelIndex.Build(stagedMeshes, Math.Min(Environment.ProcessorCount, 12), ct);

            foreach (string problem in result.Problems.Take(ProblemsListed))
                Console.Error.WriteLine($"  WARNING behavior graph index: {problem}");
            if (result.Problems.Count > ProblemsListed)
                Console.Error.WriteLine($"  WARNING behavior graph index: and {result.Problems.Count - ProblemsListed} more");
            Console.WriteLine(
                $"Behavior graph index: {result.Models.Count} of {result.NifsRead} staged NIFs name a graph " +
                $"({result.Models.Values.SelectMany(projects => projects).Distinct().Count()} projects, {result.ModelsWithSeveralGraphs} models with several graphs), " +
                $"{result.Unreadable} unreadable, {result.Problems.Count} problems, {timer.Elapsed.TotalSeconds.ToString("F1", CultureInfo.InvariantCulture)}s");

            BehaviorGraphModelIndex.RequireUsable(result);
            BehaviorGraphModelIndex.Write(Path.Combine(meshesOut, BehaviorGraphModelIndex.FileName), result.Models);
            return result;
        }

        private static Dictionary<string, int> SumOpaqueClasses(IEnumerable<HavokBehaviorReport> reports) =>
            reports.SelectMany(r => r.UnsupportedClasses).GroupBy(e => e.Key, StringComparer.Ordinal)
                .ToDictionary(g => g.Key, g => g.Sum(e => e.Value), StringComparer.Ordinal);

        /// <summary>": Name xN, ..." with the most frequent classes first; empty when none.</summary>
        private static string OpaqueClassList(IReadOnlyDictionary<string, int> classes)
        {
            if (classes.Count == 0) return "";
            var top = classes.OrderByDescending(e => e.Value).ThenBy(e => e.Key, StringComparer.Ordinal).Take(OpaqueClassesListed).ToList();
            string more = classes.Count > top.Count ? $", and {classes.Count - top.Count} more" : "";
            return ": " + string.Join(", ", top.Select(e => $"{e.Key} x{e.Value}")) + more;
        }

        private static void ReportNothingToConvert(string actorsSource, IReadOnlyCollection<HavokSkeletonUnit> units)
        {
            if (!Directory.Exists(actorsSource))
                Console.Error.WriteLine($"ERROR: staging folder '{actorsSource}' does not exist; no creatures converted (actor .hkx extraction missing or failed).");
            else if (units.Count == 0)
                Console.Error.WriteLine($"ERROR: no {HavokCreatureConverter.AssetsFolder}/{HavokCreatureConverter.SkeletonSourceName} under '{actorsSource}'; no creatures converted.");
        }

        internal static bool IsHkx(string archivePath) => ArchivePath.Matches(archivePath, "", HavokPaths.HkxExtension);

        private static HavokBehaviorReport ConvertGraphUnit(HavokGraphUnit unit, CancellationToken ct)
        {
            try
            {
                var report = HavokGraphUnits.Convert(unit, ct);
                foreach (string warning in report.Warnings)
                    Console.Error.WriteLine($"  WARNING {unit.Label}/{warning}");
                foreach (string error in report.Errors)
                    Console.Error.WriteLine($"  ERROR {unit.Label}/{error}");
                return report;
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException)
            {
                Console.Error.WriteLine($"  ERROR {unit.Label}: graph unit skipped: {e.GetType().Name}: {e.Message}");
                return HavokBehaviorReport.None with { Failed = 1 };
            }
        }

        private static HavokCreatureReport? ConvertUnit(HavokSkeletonUnit unit, int dop, MemoryBudget memory, CancellationToken ct)
        {
            try
            {
                var report = HavokCreatureConverter.Convert(unit, dop, memory, ct);
                foreach (string warning in report.Warnings)
                    Console.Error.WriteLine($"  WARNING {unit.Label}/{warning}");
                foreach (string error in report.Errors)
                    Console.Error.WriteLine($"  ERROR {unit.Label}/{error}");
                return report;
            }
            catch (HavokException e)
            {
                Console.Error.WriteLine($"  ERROR {unit.Label}: creature skipped: {e.GetType().Name}: {e.Message}");
                return null;
            }
            catch (Exception e) when (e is IOException or UnauthorizedAccessException)
            {
                Console.Error.WriteLine($"  ERROR {unit.Label}: creature skipped: {e.GetType().Name}: {e.Message}");
                return null;
            }
        }

        /// <summary>Animations folders holding clip files that no unit converts (a unit covers its own Animations folder and everything below it).</summary>
        private static List<(string Label, int Count)> CountOrphanClips(string actorsSource, IReadOnlyCollection<HavokSkeletonUnit> units)
        {
            var orphans = new List<(string, int)>();
            if (!Directory.Exists(actorsSource)) return orphans;

            var covered = units.Select(u => Path.TrimEndingDirectorySeparator(Path.GetFullPath(u.AnimationsDir))).ToList();
            foreach (string animations in Directory.EnumerateDirectories(actorsSource, HavokCreatureConverter.AnimationsFolder, SearchOption.AllDirectories)
                         .Order(StringComparer.OrdinalIgnoreCase))
            {
                int count = Directory.EnumerateFiles(Path.GetFullPath(animations), HavokPaths.HkxPattern, SearchOption.AllDirectories)
                    .Count(file => !covered.Any(root => IsUnder(file, root)));
                if (count == 0) continue;
                orphans.Add((Path.GetRelativePath(actorsSource, animations).Replace('\\', '/'), count));
            }
            return orphans;
        }

        private static bool IsUnder(string path, string root) =>
            path.StartsWith(root + Path.DirectorySeparatorChar, StringComparison.OrdinalIgnoreCase);
    }
}
