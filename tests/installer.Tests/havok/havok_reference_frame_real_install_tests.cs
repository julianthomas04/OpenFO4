using AssetConverter.Havok;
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

        private static readonly string[] AnimationClasses =
            ["hkaSplineCompressedAnimation", "hkaInterleavedUncompressedAnimation", "hkaLosslessCompressedAnimation"];

        private static readonly Lazy<Dictionary<string, byte[]>> FurnitureClips = new(ReadFurnitureClips);

        private static Dictionary<string, byte[]> ReadFurnitureClips() =>
            RealInstallArchives.ReadHkxFiles(Archive, path => path.Replace('/', '\\').StartsWith(FurnitureFolder, StringComparison.OrdinalIgnoreCase))
                .ToDictionary(file => file.Path.Replace('/', '\\'), file => file.Data, StringComparer.OrdinalIgnoreCase);

        private static bool IsPodExitClipName(string path) =>
            path.Contains(PodExitFolder, StringComparison.OrdinalIgnoreCase) && path.EndsWith(ExitClipFile, StringComparison.OrdinalIgnoreCase);

        private static byte[] PodExitClip() => FurnitureClips.Value.Single(clip => IsPodExitClipName(clip.Key)).Value;

        [Fact(Explicit = true)]
        public void PodExitClip_ExtractedMotionPointer_IsTheReferenceFrameObject()
        {
            var pack = HavokPackfile.Load(PodExitClip());
            var animation = Assert.Single(pack.Objects, obj => AnimationClasses.Contains(obj.ClassName));

            Assert.Equal(ReferenceFrameClass, pack.TryGetObjectAt(pack.ReadPointer(animation.Offset + ExtractedMotionField))?.ClassName);
        }

        [Fact(Explicit = true)]
        public void PodExitClip_ReferenceFrame_HasTheClipsDurationAndAsManyRowsAsFrames()
        {
            var animation = Assert.Single(HavokClipBuilder.ReadFile(PodExitClip()).Bindings).Animation;
            var frame = Assert.IsType<HavokReferenceFrame>(animation.ReferenceFrame);

            Assert.Equal(
                (true, true),
                (frame.Rows.Count == animation.FrameCount, HavokAnimationFileReader.DurationsAgree(frame.Duration, animation.Duration)));
        }

        [Fact(Explicit = true)]
        public void FirstPersonFurnitureClips_ReferenceFrames_AreAllReadWithoutRejection()
        {
            var clips = FurnitureClips.Value;
            Assert.NotEmpty(clips);
            Assert.Contains(clips.Keys, IsPodExitClipName);

            var animations = ReadAnimations(clips).ToList();

            Assert.NotEmpty(animations);
            Assert.Contains(animations, clip => clip.Animation.ReferenceFrame is not null);
            Assert.Empty(animations.Where(clip => clip.Animation.ReferenceFrameProblem is not null).Select(clip => $"{clip.Path}: {clip.Animation.ReferenceFrameProblem}"));
        }

        private static IEnumerable<(string Path, HavokAnimation Animation)> ReadAnimations(IReadOnlyDictionary<string, byte[]> clips)
        {
            foreach (var (path, data) in clips)
            {
                if (!HavokClipBuilder.TryReadFile(data, out var file))
                    continue;
                foreach (var binding in file.Bindings)
                    yield return (path, binding.Animation);
            }
        }
    }
}
