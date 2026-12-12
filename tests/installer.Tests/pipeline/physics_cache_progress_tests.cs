using AssetConverter.Pipeline;
using AssetConverter.Progress;
using Xunit;

namespace InstallerTests.Pipeline
{
    // Drives the process-wide InstallProgress, so it runs serially with the other tests that use it.
    [Collection("Console redirection")]
    public sealed class PhysicsCacheProgressTests : IDisposable
    {
        private const string Step = InstallSteps.BakePhysicsCache;

        private readonly List<string> _warnings = [];

        public PhysicsCacheProgressTests() => InstallProgress.Start([new StepDefinition(Step, "cells")]);

        public void Dispose() => InstallProgress.Stop();

        private static StepSnapshot Snapshot() => InstallProgress.Model!.GetSnapshot().Steps.Single(s => s.Name == Step);

        private PhysicsCacheProgress Begin() => new(InstallProgress.BeginPhase(Step, null, "cells"), _warnings.Add);

        [Fact]
        public void TheStepIsPreparingUntilTheBakeAnnouncesItsTotal()
        {
            var progress = Begin();

            Assert.True(Snapshot().IsPreparing);
            progress.Handle("physics-cache: total 50");

            Assert.False(Snapshot().IsPreparing);
            Assert.Equal(50, Snapshot().Total);
            Assert.Equal(0, Snapshot().Completed);
        }

        [Fact]
        public void EachProgressLineTicksTheUnitsSinceThePreviousOne()
        {
            var progress = Begin();
            progress.Handle("physics-cache: total 50");

            progress.Handle("physics-cache: progress 10");
            progress.Handle("physics-cache: progress 35");

            Assert.Equal(35, Snapshot().Completed);
        }

        [Fact]
        public void ProgressBeyondTheTotalOrBehindEarlierProgressChangesNothing()
        {
            var progress = Begin();
            progress.Handle("physics-cache: total 10");
            progress.Handle("physics-cache: progress 8");

            progress.Handle("physics-cache: progress 3");
            Assert.Equal(8, Snapshot().Completed);

            progress.Handle("physics-cache: progress 400");
            Assert.Equal(10, Snapshot().Completed);
        }

        [Fact]
        public void AProgressLineBeforeTheTotalIsIgnoredWithAWarning()
        {
            var progress = Begin();

            progress.Handle("physics-cache: progress 5");
            progress.Handle("physics-cache: total 10");

            Assert.Equal(0, Snapshot().Completed);
            Assert.Single(_warnings);
            Assert.Contains("before the total", _warnings[0], StringComparison.Ordinal);
        }

        [Fact]
        public void ASecondTotalIsIgnoredWithAWarning()
        {
            var progress = Begin();
            progress.Handle("physics-cache: total 10");

            progress.Handle("physics-cache: total 99");

            Assert.Equal(10, Snapshot().Total);
            Assert.Single(_warnings);
        }

        [Fact]
        public void CompletingTheBakeTicksTheUnitsAfterItsLastProgressLine()
        {
            var progress = Begin();
            progress.Handle("physics-cache: total 40");
            progress.Handle("physics-cache: progress 25");

            progress.Complete();

            Assert.Equal(40, Snapshot().Completed);
        }

        [Fact]
        public void CompletingABakeThatNeverAnnouncedATotalTicksNothingAndWarnsOfNothing()
        {
            var progress = Begin();
            progress.Handle("physics-cache: up to date");

            progress.Complete();

            Assert.Equal(0, Snapshot().Completed);
            Assert.Empty(_warnings);
        }

        [Fact]
        public void LinesThatAreNotProtocolMessagesAreIgnored()
        {
            var progress = Begin();
            progress.Handle("physics-cache: total 10");

            progress.Handle("loading data.db");
            progress.Handle("physics-cache: progress many");
            progress.Handle("");

            Assert.Equal(0, Snapshot().Completed);
            Assert.Equal(10, Snapshot().Total);
            Assert.Empty(_warnings);
            Assert.Null(progress.Summary);
        }

        [Fact]
        public void TheDoneLineBecomesTheSummary()
        {
            var progress = Begin();

            progress.Handle("physics-cache: done built=120 reused=4 bytes=73400320 secs=41.5");

            Assert.Contains("built 120", progress.Summary, StringComparison.Ordinal);
            Assert.Contains("reused 4", progress.Summary, StringComparison.Ordinal);
        }

        [Fact]
        public void TheUpToDateLineBecomesTheSummary()
        {
            var progress = Begin();

            progress.Handle("physics-cache: up to date");

            Assert.Equal("already up to date", progress.Summary);
        }
    }
}
