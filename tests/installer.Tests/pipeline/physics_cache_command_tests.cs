using AssetConverter;
using AssetConverter.Pipeline;
using InstallerTests.Support;
using Xunit;

namespace InstallerTests.Pipeline
{
    [Collection("Console redirection")]
    public sealed class PhysicsCacheCommandTests : IDisposable
    {
        private const string MarkerContent = "1.0.0\naudio=1\n";

        private readonly IDisposable _redirectOut = FlowConsole.RedirectOut(new StringWriter());
        private readonly StringWriter _errors = new();
        private readonly TempDirectory _root = new();

        public PhysicsCacheCommandTests()
        {
            Directory.CreateDirectory(Locations.InstallRoot);
            File.WriteAllText(Locations.OwnershipMarker, MarkerContent);
        }

        public void Dispose()
        {
            _redirectOut.Dispose();
            _root.Dispose();
        }

        private InstallLocations Locations => new(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"));

        private string BuiltExecutable()
        {
            string path = Path.Combine(_root.Path, "built", GameFiles.ExecutableName);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(path, "new exe");
            return path;
        }

        private int Run(IPipelineStages stages, GameFiles game) => PhysicsCacheCommand.Run(stages, game, _errors);

        /// <summary>Stages whose game install is the real one and whose bake only writes the cache file the engine would.</summary>
        private RecordingStages StagesWithRealInstall(GameFiles game, Action? bake = null)
        {
            var stages = new RecordingStages(Locations);
            var real = new PipelineStages(Locations, MemoryBudget.Unlimited(), CancellationToken.None);
            stages.OnCall("InstallGame", () => real.InstallGame(game));
            stages.OnCall("BakePhysicsCache", bake ?? (() =>
            {
                Directory.CreateDirectory(Path.Combine(Locations.InstallRoot, "cache", "physics"));
                File.WriteAllText(Path.Combine(Locations.InstallRoot, "cache", "physics", "baked.bin"), "cache");
            }));
            return stages;
        }

        [Fact]
        public void TheGameIsInstalledThenTheCacheIsBakedAndTheCommandSucceeds()
        {
            var game = new GameFiles([BuiltExecutable()], Required: false);
            var stages = StagesWithRealInstall(game);

            int exitCode = Run(stages, game);

            Assert.Equal(InstallSession.ExitSucceeded, exitCode);
            Assert.Equal(["InstallGame", "BakePhysicsCache"], stages.Calls);
            Assert.Equal("new exe", File.ReadAllText(Locations.GameExecutable));
            Assert.True(File.Exists(Path.Combine(Locations.InstallRoot, "cache", "physics", "baked.bin")));
            Assert.Equal("", _errors.ToString());
        }

        [Fact]
        public void TheOwnershipMarkerStaysByteIdentical()
        {
            var game = new GameFiles([BuiltExecutable()], Required: false);
            byte[] before = File.ReadAllBytes(Locations.OwnershipMarker);

            Run(StagesWithRealInstall(game), game);

            Assert.Equal(before, File.ReadAllBytes(Locations.OwnershipMarker));
        }

        [Fact]
        public void AFailedBakeFailsTheCommandWithItsMessageAndTheMarkerStaysUntouched()
        {
            var game = new GameFiles([BuiltExecutable()], Required: false);
            var stages = StagesWithRealInstall(game, bake: () => throw new InvalidOperationException("The physics cache bake failed: openfo4.exe exited with code 3."));
            byte[] before = File.ReadAllBytes(Locations.OwnershipMarker);

            int exitCode = Run(stages, game);

            Assert.Equal(InstallSession.ExitFailed, exitCode);
            Assert.Equal($"ERROR: The physics cache bake failed: openfo4.exe exited with code 3.{Environment.NewLine}", _errors.ToString());
            Assert.Equal(before, File.ReadAllBytes(Locations.OwnershipMarker));
        }

        [Fact]
        public void WithoutABuiltEngineTheCommandFailsAndNeitherStageRuns()
        {
            var stages = new RecordingStages(Locations);

            int exitCode = Run(stages, GameFiles.None);

            Assert.Equal(InstallSession.ExitFailed, exitCode);
            Assert.Empty(stages.Calls);
            Assert.StartsWith("ERROR: There is no built openfo4.exe to install", _errors.ToString(), StringComparison.Ordinal);
        }

        [Fact]
        public void TheUsageNamesTheFolderOptionsLikeTheOtherDevCommands()
        {
            Assert.Equal("Usage: physics-cache-only [--install-dir <folder>] [--game-dir <folder>]", PhysicsCacheCommand.Usage);
        }

        [Fact]
        public void AnInstallThatCannotTakeTheGameFailsTheCommandBeforeTheBake()
        {
            var stages = new RecordingStages(Locations);
            stages.OnCall("InstallGame", () => throw new IOException("Cannot install openfo4.exe (is the game running?)"));

            int exitCode = Run(stages, new GameFiles([BuiltExecutable()], Required: false));

            Assert.Equal(InstallSession.ExitFailed, exitCode);
            Assert.Equal(["InstallGame"], stages.Calls);
            Assert.Contains("is the game running?", _errors.ToString(), StringComparison.Ordinal);
        }
    }
}
