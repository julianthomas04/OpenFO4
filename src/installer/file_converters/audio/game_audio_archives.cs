using SharpBSABA2;
using SharpBSABA2.BA2Util;

namespace AssetConverter.Audio
{
    /// <summary>
    /// The game's audio archives (<see cref="AudioLayout.Archives"/>) opened for reading, with the conversion plan made over their listings:
    /// the entries each archive converts, so a reader of the archives sees the same files under the same keys as the conversion does.
    /// </summary>
    internal sealed class GameAudioArchives : IDisposable
    {
        private readonly List<BA2> _archives;

        private GameAudioArchives(List<BA2> archives, IReadOnlyList<IReadOnlyList<AudioEntry>> plan)
        {
            _archives = archives;
            Plan = plan;
        }

        /// <summary>For each archive, in the order of <see cref="AudioLayout.Archives"/>, the entries it converts.</summary>
        public IReadOnlyList<IReadOnlyList<AudioEntry>> Plan { get; }

        public IReadOnlyList<BA2> Archives => _archives;

        /// <exception cref="AudioConversionException">An archive is missing or cannot be opened, or the entries cannot be planned.</exception>
        public static GameAudioArchives Open(string gameDataDirectory)
        {
            AudioConversion.RequireArchives(gameDataDirectory);
            var opened = new List<BA2>();
            try
            {
                foreach (string name in AudioLayout.Archives)
                    opened.Add(OpenArchive(Path.Combine(gameDataDirectory, name)));
                var plan = AudioPlan.Build([.. opened.Select(archive => archive.Files.Select(file => file.FullPath))]);
                return new GameAudioArchives(opened, plan);
            }
            catch
            {
                foreach (var archive in opened) archive.Close();
                throw;
            }
        }

        /// <summary>The planned entries of <paramref name="archive"/> with their source files, in the order the data sits in the archive.</summary>
        public static IEnumerable<(AudioEntry Entry, ArchiveEntry Source)> Sources(BA2 archive, IReadOnlyList<AudioEntry> entries)
        {
            var files = new Dictionary<string, ArchiveEntry>(ArchivePath.Comparer);
            foreach (ArchiveEntry file in archive.Files) files[file.FullPath] = file;
            return entries.Select(entry => (entry, files[entry.Path])).OrderBy(pair => pair.Item2.Offset);
        }

        private static BA2 OpenArchive(string path)
        {
            try
            {
                return new BA2(path);
            }
            catch (Exception ex) when (ex is IOException or InvalidDataException or UnauthorizedAccessException)
            {
                throw new AudioConversionException($"Failed to open '{path}' (corrupt or locked).", ex);
            }
        }

        public void Dispose()
        {
            foreach (var archive in _archives) archive.Close();
        }
    }
}
