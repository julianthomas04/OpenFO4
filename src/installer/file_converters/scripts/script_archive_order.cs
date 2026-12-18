using Mutagen.Bethesda;
using Mutagen.Bethesda.Plugins;

namespace AssetConverter.Scripts
{
    /// <summary>
    /// The order in which the game's archives override each other for the compiled scripts, the game's own rule: an archive belongs to the
    /// plugin whose name (without extension) followed by <c>" - "</c> starts the archive's name, and archives load in the order of their plugins.
    /// The plugins are the Bethesda ones only, as the installer reads no mods: <c>Fallout4.esm</c> and the official DLC masters in their fixed order,
    /// then the Creation Club plugins in the order of the game's <c>Fallout4.ccc</c>. Archives of one plugin load in ordinal name order; archives
    /// that belong to none of them load last, in ordinal name order. A later archive wins.
    /// </summary>
    internal static class ScriptArchiveOrder
    {
        public const string CreationClubListFileName = "Fallout4.ccc";
        private const string ArchiveSeparator = " - ";

        /// <summary>The Bethesda plugins of the game at <paramref name="fo4Location"/> in load order, whether or not they are installed.</summary>
        /// <exception cref="IOException">The Creation Club list exists but cannot be read.</exception>
        public static IReadOnlyList<string> PluginOrder(string fo4Location)
        {
            var implicits = Implicits.Get(GameRelease.Fallout4).Listings.Select(modKey => modKey.FileName.String);
            string creationClubList = Path.Combine(fo4Location, CreationClubListFileName);
            var creationClub = File.Exists(creationClubList)
                ? File.ReadAllLines(creationClubList).Select(line => line.Trim()).Where(line => line.Length > 0)
                : [];
            return [.. implicits.Concat(creationClub).Distinct(StringComparer.OrdinalIgnoreCase)];
        }

        /// <summary><paramref name="archiveFileNames"/> in override order, the winning archive last.</summary>
        public static IReadOnlyList<string> Sort(IEnumerable<string> archiveFileNames, IReadOnlyList<string> pluginOrder)
        {
            var prefixes = pluginOrder.Select(plugin => Path.GetFileNameWithoutExtension(plugin) + ArchiveSeparator).ToList();
            int RankOf(string archive)
            {
                int plugin = prefixes.FindIndex(prefix => archive.StartsWith(prefix, StringComparison.OrdinalIgnoreCase));
                return plugin < 0 ? prefixes.Count : plugin;
            }
            return [.. archiveFileNames.OrderBy(RankOf).ThenBy(archive => archive, StringComparer.OrdinalIgnoreCase)];
        }
    }
}
