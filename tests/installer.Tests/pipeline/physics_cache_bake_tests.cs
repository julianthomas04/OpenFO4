using System.Diagnostics;
using AssetConverter;
using AssetConverter.Pipeline;
using AssetConverter.Progress;
using InstallerTests.Support;
using Xunit;

namespace InstallerTests.Pipeline
{
    /// <summary>
    /// Runs the bake against batch files that print what the engine prints instead of the game. Drives the process-wide InstallProgress
    /// and the console, so it runs serially with the other tests that do.
    /// </summary>
    [Collection("Console redirection")]
    public sealed class PhysicsCacheBakeTests : IDisposable
    {
        private const string Step = InstallSteps.BakePhysicsCache;

        private static readonly TimeSpan Patience = TimeSpan.FromSeconds(30);

        private readonly StringWriter _output = new();
        private readonly StringWriter _errors = new();
        private readonly TempDirectory _root = new();
        private readonly IDisposable _redirectOut;
        private readonly IDisposable _redirectError;
        private readonly int _phase;

        public PhysicsCacheBakeTests()
        {
            _redirectOut = FlowConsole.RedirectOut(_output);
            _redirectError = FlowConsole.RedirectError(_errors);
            InstallProgress.Start([new StepDefinition(Step, "cells")]);
            _phase = InstallProgress.BeginPhase(Step, null, "cells");
        }

        public void Dispose()
        {
            _redirectError.Dispose();
            _redirectOut.Dispose();
            InstallProgress.Stop();
            _root.Dispose();
        }

        private static CancellationToken Ct => TestContext.Current.CancellationToken;

        private static StepSnapshot Snapshot() => InstallProgress.Model!.GetSnapshot().Steps.Single(s => s.Name == Step);

        private static void RequireWindows() => Assert.SkipUnless(OperatingSystem.IsWindows(), "The fake bakes are Windows batch files.");

        private ProcessStartInfo FakeBake(params string[] lines)
        {
            string script = Path.Combine(_root.Path, "bake.cmd");
            File.WriteAllLines(script, ["@echo off", .. lines]);
            return new ProcessStartInfo(script) { RedirectStandardOutput = true, RedirectStandardError = true, UseShellExecute = false, CreateNoWindow = true };
        }

        [Fact]
        public void TheStartInfoRunsTheBakeInTheInstallRootAndNamesTheInstallInItsEnvironment()
        {
            var startInfo = PhysicsCacheBake.CreateStartInfo(@"C:\install\openfo4.exe", @"C:\install");

            Assert.Equal(@"C:\install\openfo4.exe", startInfo.FileName);
            Assert.Equal("--bake-physics-cache", Assert.Single(startInfo.ArgumentList));
            Assert.Equal(@"C:\install", startInfo.WorkingDirectory);
            Assert.Equal(@"C:\install", startInfo.Environment["OPENFO4_INSTALL_DIR"]);
            Assert.True(startInfo.RedirectStandardOutput);
            Assert.True(startInfo.RedirectStandardError);
            Assert.False(startInfo.UseShellExecute);
            Assert.True(startInfo.CreateNoWindow);
        }

        [Fact]
        public void AnInstallWithoutAGameExecutableFailsTheBakeNamingTheMissingFile()
        {
            var paths = new InstallLocations(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"));
            Directory.CreateDirectory(paths.InstallRoot);

            var thrown = Assert.Throws<FileNotFoundException>(() => PhysicsCacheBake.Run(paths, _phase, MemoryBudget.Unlimited(), Ct));

            Assert.Contains("openfo4.exe", thrown.Message, StringComparison.Ordinal);
            Assert.Equal(paths.GameExecutable, thrown.FileName);
        }

        [Fact]
        public void AnExecutableThatCannotBeStartedFailsTheBakeWithTheReason()
        {
            var startInfo = new ProcessStartInfo(Path.Combine(_root.Path, "not-a-program.exe")) { RedirectStandardOutput = true, RedirectStandardError = true, UseShellExecute = false };

            var thrown = Assert.Throws<InvalidOperationException>(() => PhysicsCacheBake.Run(startInfo, _phase, Ct));

            Assert.Contains("could not be started", thrown.Message, StringComparison.Ordinal);
            Assert.NotNull(thrown.InnerException);
        }

        [Fact]
        public void ABakeThatReportsItsProgressAndExitsCleanlyCompletesTheStep()
        {
            RequireWindows();
            var startInfo = FakeBake(
                "echo physics-cache: total 4",
                "echo physics-cache: progress 1",
                "echo physics-cache: progress 3",
                "echo physics-cache: done built=3 reused=1 bytes=2048 secs=0.5");

            PhysicsCacheBake.Run(startInfo, _phase, Ct);

            Assert.Equal(4, Snapshot().Total);
            Assert.Equal(4, Snapshot().Completed);
            Assert.Contains("built 3", Snapshot().Detail, StringComparison.Ordinal);
            Assert.Contains("physics-cache: progress 3", _output.ToString(), StringComparison.Ordinal);
        }

        [Fact]
        public void ABakeThatFindsTheCacheUpToDateCompletesTheStepWithThatDetail()
        {
            RequireWindows();
            var startInfo = FakeBake("echo physics-cache: up to date");

            PhysicsCacheBake.Run(startInfo, _phase, Ct);

            Assert.Equal("already up to date", Snapshot().Detail);
        }

        [Fact]
        public void ABakeThatExitsWithAnErrorCodeFailsWithTheCodeAndTheTailOfItsStderr()
        {
            RequireWindows();
            var startInfo = FakeBake(
                "echo physics-cache: total 10",
                ">&2 echo first problem",
                ">&2 echo data.db is missing",
                "exit /b 3");

            var thrown = Assert.Throws<InvalidOperationException>(() => PhysicsCacheBake.Run(startInfo, _phase, Ct));

            Assert.Contains("exited with code 3", thrown.Message, StringComparison.Ordinal);
            Assert.Contains("data.db is missing", thrown.Message, StringComparison.Ordinal);
            Assert.Contains("first problem", thrown.Message, StringComparison.Ordinal);
        }

        [Fact]
        public void OnlyTheLastLinesOfStderrAreKeptInTheErrorMessageButAllAreRelayed()
        {
            RequireWindows();
            var startInfo = FakeBake(
                "for /l %%i in (1,1,30) do >&2 echo stderr line %%i",
                "exit /b 1");

            var thrown = Assert.Throws<InvalidOperationException>(() => PhysicsCacheBake.Run(startInfo, _phase, Ct));

            Assert.Contains("stderr line 30", thrown.Message, StringComparison.Ordinal);
            Assert.DoesNotContain("stderr line 1" + Environment.NewLine, thrown.Message, StringComparison.Ordinal);
            Assert.Contains("stderr line 1" + Environment.NewLine, _errors.ToString(), StringComparison.Ordinal);
        }

        [Fact]
        public void ABakeThatExitsZeroWithoutReportingCompletionFails()
        {
            RequireWindows();
            var startInfo = FakeBake("echo physics-cache: total 4", "echo physics-cache: progress 4");

            var thrown = Assert.Throws<InvalidOperationException>(() => PhysicsCacheBake.Run(startInfo, _phase, Ct));

            Assert.Contains("exited 0 without reporting completion", thrown.Message, StringComparison.Ordinal);
        }

        [Fact]
        public void ABakeThatExitsZeroAndPrintsNothingFails()
        {
            RequireWindows();
            var startInfo = FakeBake("rem an exe that ignores the flag");

            Assert.Throws<InvalidOperationException>(() => PhysicsCacheBake.Run(startInfo, _phase, Ct));
        }

        [Fact]
        public void ACrashExitCodeIsAlsoReportedInHex()
        {
            RequireWindows();
            var startInfo = FakeBake("exit /b -1073741819");

            var thrown = Assert.Throws<InvalidOperationException>(() => PhysicsCacheBake.Run(startInfo, _phase, Ct));

            Assert.Contains("code -1073741819 (0xC0000005)", thrown.Message, StringComparison.Ordinal);
        }

        [Fact]
        public void ABakeThatFailsWithoutAnyStderrSaysSo()
        {
            RequireWindows();
            var startInfo = FakeBake("exit /b 9");

            var thrown = Assert.Throws<InvalidOperationException>(() => PhysicsCacheBake.Run(startInfo, _phase, Ct));

            Assert.Contains("exited with code 9", thrown.Message, StringComparison.Ordinal);
            Assert.Contains("printed nothing to stderr", thrown.Message, StringComparison.Ordinal);
        }

        [Fact]
        public void TheStderrOfTheBakeEndsUpInTheInstallLog()
        {
            RequireWindows();
            var startInfo = FakeBake(">&2 echo warning from the engine", "echo physics-cache: up to date");

            PhysicsCacheBake.Run(startInfo, _phase, Ct);

            Assert.Contains("warning from the engine", _errors.ToString(), StringComparison.Ordinal);
        }

        [Fact]
        public void CancellingKillsTheRunningBakeAndEndsTheRunWithACancellation()
        {
            RequireWindows();
            string probeName = "bakeprobe" + Guid.NewGuid().ToString("N");
            File.Copy(Path.Combine(Environment.SystemDirectory, "ping.exe"), Path.Combine(_root.Path, probeName + ".exe"));
            var startInfo = FakeBake("echo physics-cache: total 10", $"\"%~dp0{probeName}.exe\" -n 120 127.0.0.1 >nul");
            using var cancel = CancellationTokenSource.CreateLinkedTokenSource(Ct);
            var run = Task.Run(() => PhysicsCacheBake.Run(startInfo, _phase, cancel.Token), CancellationToken.None);
            Assert.True(SpinWait.SpinUntil(() => Snapshot().Total == 10 && Process.GetProcessesByName(probeName).Length > 0, Patience));

            cancel.Cancel();

            Assert.ThrowsAny<OperationCanceledException>(() => run.WaitAsync(Patience, Ct).GetAwaiter().GetResult());
            Assert.DoesNotContain("did not exit within", _errors.ToString(), StringComparison.Ordinal);
            Assert.True(SpinWait.SpinUntil(() => Process.GetProcessesByName(probeName).Length == 0, Patience), "the process the bake started is still running");
        }

        [Fact]
        public void AFailedBakeReleasesTheMemoryItReserved()
        {
            RequireWindows();
            var paths = new InstallLocations(Path.Combine(_root.Path, "game"), Path.Combine(_root.Path, "install"));
            Directory.CreateDirectory(paths.InstallRoot);
            File.Copy(Path.Combine(Environment.SystemDirectory, "ping.exe"), paths.GameExecutable);
            var budget = QuietMemoryBudget.OfCapacity(4 * MemoryEstimates.PhysicsCacheBakeBytes);

            Assert.Throws<InvalidOperationException>(() => PhysicsCacheBake.Run(paths, _phase, budget, Ct));

            Assert.Equal(0, budget.ReservedBytes);
        }
    }
}
