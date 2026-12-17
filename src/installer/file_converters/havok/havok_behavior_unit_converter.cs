using AssetConverter.Havok.Behavior;

namespace AssetConverter.Havok
{
    /// <param name="Converted">Files written.</param>
    /// <param name="Failed">Files that could not be converted or written; each has a line in <paramref name="Errors"/>.</param>
    /// <param name="NotBehaviorFiles">Havok files that hold no project, character or behavior graph.</param>
    /// <param name="UnsupportedClasses">Objects kept as opaque nodes across all files, by Havok class name.</param>
    public sealed record HavokBehaviorReport(
        int Converted, int Failed, int NotBehaviorFiles, IReadOnlyDictionary<string, int> UnsupportedClasses, IReadOnlyList<string> Errors,
        IReadOnlyList<string> Warnings, long BytesWritten)
    {
        public static HavokBehaviorReport None { get; } =
            new(0, 0, 0, new Dictionary<string, int>(), Array.Empty<string>(), Array.Empty<string>(), 0);
    }

    /// <summary>
    /// Converts the project, character and behavior files of one <see cref="HavokSkeletonUnit"/> to JSON next to the unit's source
    /// layout: Behaviors\X.hkx becomes Behaviors\X.behavior.json, Characters\X.hkx becomes Characters\X.character.json and a project
    /// file beside CharacterAssets becomes X.project.json. A file that fails is reported and skipped; it never fails the unit.
    /// </summary>
    public static class HavokBehaviorUnitConverter
    {
        public const string BehaviorsFolder = "Behaviors";
        public const string CharactersFolder = "Characters";
        public const string BehaviorSuffix = ".behavior.json";
        public const string CharacterSuffix = ".character.json";
        public const string ProjectSuffix = ".project.json";

        private const string SourcePattern = "*.hkx";

        private static readonly IReadOnlyDictionary<HavokBehaviorFileKind, string> SuffixesByKind = new Dictionary<HavokBehaviorFileKind, string>
        {
            [HavokBehaviorFileKind.Behavior] = BehaviorSuffix,
            [HavokBehaviorFileKind.Character] = CharacterSuffix,
            [HavokBehaviorFileKind.Project] = ProjectSuffix,
        };

        /// <param name="boneNames">The unit's animation skeleton in Havok bone order.</param>
        public static HavokBehaviorReport Convert(HavokSkeletonUnit unit, IReadOnlyList<string> boneNames, CancellationToken ct)
        {
            ArgumentNullException.ThrowIfNull(unit);
            ArgumentNullException.ThrowIfNull(boneNames);
            if (unit.BehaviorSourceDir is not { } sourceDir || unit.BehaviorOutputDir is not { } outputDir)
                return HavokBehaviorReport.None;
            return Convert(sourceDir, outputDir, boneNames, ct);
        }

        /// <summary>Converts the behavior files of the folder <paramref name="sourceDir"/> to the same layout below <paramref name="outputDir"/>.</summary>
        public static HavokBehaviorReport Convert(string sourceDir, string outputDir, IReadOnlyList<string> boneNames, CancellationToken ct)
        {
            ArgumentException.ThrowIfNullOrEmpty(sourceDir);
            ArgumentException.ThrowIfNullOrEmpty(outputDir);
            ArgumentNullException.ThrowIfNull(boneNames);

            int converted = 0, failed = 0, notBehavior = 0;
            long bytes = 0;
            var errors = new List<string>();
            var warnings = new List<string>();
            var unsupported = new SortedDictionary<string, int>(StringComparer.Ordinal);
            foreach (string path in EnumerateSources(sourceDir))
            {
                ct.ThrowIfCancellationRequested();
                string relative = Path.GetRelativePath(sourceDir, path).Replace('\\', '/');
                try
                {
                    var pack = HavokPackfile.Load(File.ReadAllBytes(path));
                    if (HavokBehaviorConverter.DetectKind(pack) is null)
                    {
                        notBehavior++;
                        continue;
                    }

                    var conversion = HavokBehaviorConverter.Convert(pack, relative, boneNames, BehaviorDecoderRegistry.Default);
                    bytes += Write(outputDir, relative, conversion);
                    converted++;
                    warnings.AddRange(conversion.DataWarnings.Select(warning => $"{relative}: {warning}"));
                    foreach (var (className, count) in conversion.UnsupportedClasses)
                        unsupported[className] = unsupported.GetValueOrDefault(className) + count;
                }
                catch (Exception e) when (e is HavokException or IOException or UnauthorizedAccessException)
                {
                    failed++;
                    errors.Add($"{relative}: {e.GetType().Name}: {e.Message}");
                }
            }
            return new HavokBehaviorReport(converted, failed, notBehavior, unsupported, errors, warnings, bytes);
        }

        /// <summary>Removes the behavior outputs of an earlier run, including temporary files a crash left behind, so a file that no longer converts leaves nothing stale behind.</summary>
        public static void DeleteStaleOutputs(HavokSkeletonUnit unit)
        {
            ArgumentNullException.ThrowIfNull(unit);
            if (unit.BehaviorOutputDir is { } outputDir) DeleteStaleOutputs(outputDir);
        }

        /// <summary>The same removal for a behavior output folder that belongs to no <see cref="HavokSkeletonUnit"/>.</summary>
        public static void DeleteStaleOutputs(string outputDir)
        {
            ArgumentException.ThrowIfNullOrEmpty(outputDir);
            if (!Directory.Exists(outputDir)) return;

            foreach (string folder in new[] { BehaviorsFolder, CharactersFolder })
            {
                string dir = Path.Combine(outputDir, folder);
                if (!Directory.Exists(dir)) continue;
                foreach (string stale in Directory.EnumerateFiles(dir, "*.json*", SearchOption.AllDirectories).Where(IsBehaviorOutput))
                    File.Delete(stale);
            }
            foreach (string stale in Directory.EnumerateFiles(outputDir, "*" + ProjectSuffix + "*", SearchOption.TopDirectoryOnly).Where(IsProjectOutput))
                File.Delete(stale);
        }

        private static bool IsBehaviorOutput(string path)
        {
            string output = WithoutTemporarySuffix(path);
            return output.EndsWith(BehaviorSuffix, StringComparison.OrdinalIgnoreCase) || output.EndsWith(CharacterSuffix, StringComparison.OrdinalIgnoreCase);
        }

        private static bool IsProjectOutput(string path) => WithoutTemporarySuffix(path).EndsWith(ProjectSuffix, StringComparison.OrdinalIgnoreCase);

        private static string WithoutTemporarySuffix(string path) =>
            path.EndsWith(AtomicPublish.TemporarySuffix, StringComparison.OrdinalIgnoreCase) ? path[..^AtomicPublish.TemporarySuffix.Length] : path;

        /// <summary>The unit's Behaviors and Characters folders (with their subfolders) and the .hkx files beside them.</summary>
        private static IEnumerable<string> EnumerateSources(string sourceDir)
        {
            var paths = new List<string>();
            foreach (string folder in new[] { BehaviorsFolder, CharactersFolder })
            {
                string dir = Path.Combine(sourceDir, folder);
                if (Directory.Exists(dir)) paths.AddRange(Directory.EnumerateFiles(dir, SourcePattern, SearchOption.AllDirectories));
            }
            if (Directory.Exists(sourceDir)) paths.AddRange(Directory.EnumerateFiles(sourceDir, SourcePattern, SearchOption.TopDirectoryOnly));
            return paths.Order(StringComparer.Ordinal);
        }

        /// <summary>Writes the document at the source's relative path with the suffix of its kind; returns the bytes written.</summary>
        private static long Write(string outputDir, string relativeSource, HavokBehaviorConversion conversion)
        {
            string target = Path.Combine(outputDir, Path.ChangeExtension(relativeSource, null) + SuffixesByKind[conversion.Kind]);
            AtomicPublish.File(target, conversion.ToJson());
            return new FileInfo(target).Length;
        }
    }
}
