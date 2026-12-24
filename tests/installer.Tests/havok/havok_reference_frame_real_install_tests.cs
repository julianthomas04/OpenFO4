using AssetConverter.Havok;
using SharpBSABA2;
using SharpBSABA2.BA2Util;
using Xunit;

namespace InstallerTests.Havok
{
    /// <summary>
    /// Reads the first-person furniture animations of the Fallout 4 install named by <c>OPENFO4_FO4_PATH</c> straight from its
    /// animations archive (no conversion run, nothing written) and checks their reference frames.
    /// Explicit: run with <c>-- xUnit.Explicit=only</c>.
    /// </summary>
    public sealed class HavokReferenceFrameRealInstallTests
    {
        private const string Archive = "Fallout4 - Animations.ba2";
        private const string FurnitureFolder = @"Meshes\Actors\Character\_1stPerson\Animations\Furniture\";
        private const string PodExitFolder = @"\CryoPodExit\";
        private const string ExitClipFile = @"\ExitToStand.hkx";
        private const string ReferenceFrameClass = "hkaDefaultAnimatedReferenceFrame";
        private const int ExtractedMotionField = 0x20;
        private const float DurationTolerance = 1e-5f;

        private static readonly string[] AnimationClasses =
            ["hkaSplineCompressedAnimation", "hkaInterleavedUncompressedAnimation", "hkaLosslessCompressedAnimation"];

        private static readonly Lazy<Dictionary<string, byte[]>> FurnitureClips = new(ReadFurnitureClips);

        private static Dictionary<string, byte[]> ReadFurnitureClips()
        {
            string? game = Environment.GetEnvironmentVariable("OPENFO4_FO4_PATH");
            Assert.SkipWhen(string.IsNullOrEmpty(game), "OPENFO4_FO4_PATH names no Fallout 4 install.");
            var ba2 = new BA2(Path.Combine(game!, "Data", Archive));
            try
            {
                var files = new Dictionary<string, byte[]>(StringComparer.OrdinalIgnoreCase);
                foreach (ArchiveEntry entry in ba2.Files)
                {
                    string path = entry.FullPath.Replace('/', '\\');
                    if (!path.StartsWith(FurnitureFolder, StringComparison.OrdinalIgnoreCase)
                        || !path.EndsWith(".hkx", StringComparison.OrdinalIgnoreCase))
                        continue;
                    using var data = entry.GetDataStream();
                    files.Add(path, data.ToArray());
                }
                return files;
            }
            finally
            {
                ba2.Close();
            }
        }

        private static byte[] PodExitClip() => FurnitureClips.Value
            .Single(clip => clip.Key.Contains(PodExitFolder, StringComparison.OrdinalIgnoreCase)
                && clip.Key.EndsWith(ExitClipFile, StringComparison.OrdinalIgnoreCase)).Value;

        [Fact(Explicit = true)]
        public void PodExitClip_ExtractedMotionPointer_IsTheReferenceFrameObject()
        {
            var pack = HavokPackfile.Load(PodExitClip());
            var animation = Assert.Single(pack.Objects.Where(obj => AnimationClasses.Contains(obj.ClassName)));

            Assert.Equal(ReferenceFrameClass, pack.TryGetObjectAt(pack.ReadPointer(animation.Offset + ExtractedMotionField))?.ClassName);
        }

        [Fact(Explicit = true)]
        public void PodExitClip_ReferenceFrame_HasTheClipsDurationAndAsManyRowsAsFrames()
        {
            var animation = Assert.Single(HavokClipBuilder.ReadFile(PodExitClip()).Bindings).Animation;
            var frame = Assert.IsType<HavokReferenceFrame>(animation.ReferenceFrame);

            Assert.Equal(
                (true, true),
                (frame.Rows.Count == animation.FrameCount, MathF.Abs(frame.Duration - animation.Duration) <= DurationTolerance * animation.Duration));
        }

        [Fact(Explicit = true)]
        public void FirstPersonFurnitureClips_ReferenceFrames_AreAllReadWithoutRejection()
        {
            Assert.Empty(FurnitureClips.Value.SelectMany(RejectedReferenceFrames));
        }

        private static IEnumerable<string> RejectedReferenceFrames(KeyValuePair<string, byte[]> clip)
        {
            if (!HavokClipBuilder.TryReadFile(clip.Value, out var file))
                yield break;
            foreach (var binding in file.Bindings.Where(binding => binding.Animation.ReferenceFrameProblem is not null))
                yield return $"{clip.Key}: {binding.Animation.ReferenceFrameProblem}";
        }
    }
}
