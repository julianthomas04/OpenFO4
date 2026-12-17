namespace AssetConverter.Havok
{
    /// <summary>
    /// A model folder outside Meshes\Actors that holds a behavior graph project and no skeleton: furniture, generic behavior sets.
    /// Both paths are absolute; the output mirrors the source's path below the meshes folder, which is where the engine looks for a unit.
    /// </summary>
    /// <param name="Label">The folder's path below the meshes folder, with forward slashes.</param>
    public sealed record HavokGraphUnit(string Label, string SourceDir, string OutputDir);

    /// <summary>
    /// Finds and converts the units that are only a behavior graph. Their graphs run on the skeleton of the model that names them, so
    /// the conversion reads no skeleton and writes no clips: only the project, character and behavior files become JSON.
    /// Folders below Meshes\Actors are the creature units of <see cref="HavokSkeletonUnits"/>.
    /// </summary>
    public static class HavokGraphUnits
    {
        private const string ActorsFolder = "Actors";
        private const string ProjectPattern = "*.hkx";

        /// <summary>Units in label order: every folder below <paramref name="meshesSource"/> (outside Actors) with a Behaviors folder and a .hkx file beside it.</summary>
        public static List<HavokGraphUnit> Discover(string meshesSource, string meshesOutput)
        {
            ArgumentException.ThrowIfNullOrEmpty(meshesSource);
            ArgumentException.ThrowIfNullOrEmpty(meshesOutput);

            var units = new List<HavokGraphUnit>();
            if (!Directory.Exists(meshesSource)) return units;

            foreach (string behaviors in Directory.EnumerateDirectories(meshesSource, HavokBehaviorUnitConverter.BehaviorsFolder, SearchOption.AllDirectories))
            {
                string unitDir = Path.GetDirectoryName(behaviors)
                    ?? throw new InvalidOperationException($"Behaviors folder '{behaviors}' has no parent directory.");
                string relative = Path.GetRelativePath(meshesSource, unitDir);
                if (relative == "." || IsInActors(relative) || !HoldsProject(unitDir)) continue;
                units.Add(new HavokGraphUnit(relative.Replace('\\', '/'), unitDir, Path.Combine(meshesOutput, relative)));
            }
            return units.OrderBy(unit => unit.Label, StringComparer.OrdinalIgnoreCase).ToList();
        }

        /// <summary>Replaces the unit's earlier JSON output with a fresh conversion; a file that fails is in the report and never fails the unit.</summary>
        public static HavokBehaviorReport Convert(HavokGraphUnit unit, CancellationToken ct)
        {
            ArgumentNullException.ThrowIfNull(unit);
            HavokBehaviorUnitConverter.DeleteStaleOutputs(unit.OutputDir);
            return HavokBehaviorUnitConverter.Convert(unit.SourceDir, unit.OutputDir, Array.Empty<string>(), ct);
        }

        private static bool IsInActors(string relative) =>
            relative.Split(Path.DirectorySeparatorChar, 2)[0].Equals(ActorsFolder, StringComparison.OrdinalIgnoreCase);

        private static bool HoldsProject(string unitDir) =>
            Directory.EnumerateFiles(unitDir, ProjectPattern, SearchOption.TopDirectoryOnly).Any();
    }
}
