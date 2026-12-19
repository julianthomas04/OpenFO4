using AssetConverter;
using AssetConverter.Pipeline;
using AssetConverter.Progress;
using InstallerTests.Support;
using Xunit;

namespace InstallerTests.Pipeline
{
    /// <summary>What happens to the staging folder once the lanes that do the install have ended.</summary>
    [Collection("Console redirection")]
    public sealed class InstallPipelineCompletionTests : IDisposable
    {
        private readonly IDisposable _redirectOut;
        private readonly IDisposable _redirectError;
        private readonly StringWriter _output = new();
        private readonly StringWriter _errors = new();
        private readonly TempDirectory _root = new();
        private readonly CancellationTokenSource _cancel = new();

        public InstallPipelineCompletionTests()
        {
            _redirectOut = FlowConsole.RedirectOut(_output);
            _redirectError = FlowConsole.RedirectError(_errors);
        }

        public void Dispose()
        {
            _redirectOut.Dispose();
            _redirectError.Dispose();
            InstallProgress.Stop();
            _cancel.Dispose();
            _root.Dispose();
        }

        private InstallLocations Locations => new(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"));

        private string Marker => Path.Combine(Locations.StagingRoot, ".Fallout4 - Meshes.ba2.extracted");

        private string StagedNif => Path.Combine(Locations.StagedMeshes, "a.nif");

        private InstallPipeline Pipeline(InstallOptions options)
        {
            InstallProgress.Start(InstallSteps.Planned(options.KeepStaging));
            Locations.CreateOutputDirectories();
            Directory.CreateDirectory(Locations.StagedMeshes);
            File.WriteAllText(StagedNif, "nif");
            File.WriteAllText(Marker, "");
            return new InstallPipeline(Locations, options, MemoryBudget.Unlimited(), _cancel.Token);
        }

        private static StepSnapshot RemovalStep() => InstallProgress.Model!.GetSnapshot().Steps.Single(s => s.Name == InstallSteps.RemoveStaging);

        [Fact]
        public async Task AfterASuccessfulInstallTheStagingFolderIsRemovedAndTheStepSaysSo()
        {
            var pipeline = Pipeline(new InstallOptions());

            await pipeline.CompleteAsync([Task.CompletedTask, Task.CompletedTask]);

            Assert.False(Directory.Exists(Locations.StagingRoot));
            Assert.Equal(StepStatus.Done, RemovalStep().Status);
            Assert.Matches(@"Removed temporary files: 2 files and 2 folders in ", _output.ToString());
            Assert.Matches(@"Raw staging\s+removed", _output.ToString());
        }

        [Fact]
        public async Task TheInstalledOutputIsNotTouchedByTheRemoval()
        {
            var pipeline = Pipeline(new InstallOptions());
            Directory.CreateDirectory(Locations.DataOut);
            File.WriteAllText(Locations.DatabasePath, "db");

            await pipeline.CompleteAsync([Task.CompletedTask]);

            Assert.True(File.Exists(Locations.DatabasePath));
        }

        [Fact]
        public async Task WhenToldToKeepThemTheTemporaryFilesStayAndThereIsNoStepForThem()
        {
            var pipeline = Pipeline(new InstallOptions(KeepStaging: true));

            await pipeline.CompleteAsync([Task.CompletedTask]);

            Assert.True(File.Exists(StagedNif));
            Assert.True(File.Exists(Marker));
            Assert.DoesNotContain(InstallProgress.Model!.GetSnapshot().Steps, step => step.Name == InstallSteps.RemoveStaging);
            Assert.DoesNotContain("Removed temporary files", _output.ToString(), StringComparison.Ordinal);
        }

        [Fact]
        public async Task AFailedInstallKeepsTheTemporaryFilesAndTheStepNeverStarts()
        {
            var pipeline = Pipeline(new InstallOptions());
            var failure = new InvalidOperationException("converter exploded");

            var thrown = await Assert.ThrowsAsync<InvalidOperationException>(() => pipeline.CompleteAsync([Task.CompletedTask, Task.FromException(failure)]));

            Assert.Same(failure, thrown);
            Assert.True(File.Exists(StagedNif));
            Assert.True(File.Exists(Marker));
            Assert.Equal(StepStatus.Pending, RemovalStep().Status);
        }

        [Fact]
        public async Task ACancelledInstallKeepsTheTemporaryFiles()
        {
            var pipeline = Pipeline(new InstallOptions());
            await _cancel.CancelAsync();

            await Assert.ThrowsAnyAsync<OperationCanceledException>(() => pipeline.CompleteAsync([Task.FromCanceled(_cancel.Token)]));

            Assert.True(File.Exists(StagedNif));
            Assert.True(File.Exists(Marker));
        }

        [Fact]
        public async Task AnInstallThatSucceededButCannotRemoveEverythingStillCompletesWithAWarning()
        {
            var pipeline = Pipeline(new InstallOptions());
            using var holder = new FileStream(StagedNif, FileMode.Open, FileAccess.Read, FileShare.None);

            await pipeline.CompleteAsync([Task.CompletedTask]);

            Assert.True(File.Exists(StagedNif));
            Assert.False(File.Exists(Marker));
            Assert.Equal(StepStatus.Done, RemovalStep().Status);
            Assert.Contains("WARNING: 3 temporary files or folders could not be removed", _errors.ToString(), StringComparison.Ordinal);
            Assert.Contains(Locations.StagingRoot, _errors.ToString(), StringComparison.Ordinal);
            Assert.Matches(@"Raw staging\s+1 files", _output.ToString());
        }

        [Fact]
        public async Task TheCompletionLeavesTheMarkerToTheGroupsThatRecordedThemselvesAndVouchesForNoOther()
        {
            var pipeline = Pipeline(new InstallOptions(AssetVersion: "3.1.4-alpha"));
            Locations.MarkGroupComplete(AssetGroup.Audio, "3.1.4-alpha", null);

            await pipeline.CompleteAsync([Task.CompletedTask]);

            var recorded = AssetVersionMarker.Read(Locations.OwnershipMarker)!;
            Assert.Equal([AssetGroup.Audio], recorded.Revisions.Keys);
        }
    }
}
