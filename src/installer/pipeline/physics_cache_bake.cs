using System.ComponentModel;
using System.Diagnostics;
using AssetConverter.Progress;

namespace AssetConverter.Pipeline
{
    /// <summary>
    /// Runs the installed game once as <c>openfo4.exe --bake-physics-cache</c>, which builds the engine's physics cache in the install's
    /// <c>cache</c> folder (the installer never writes there), as a child process at below-normal priority inside a job. Its stdout is
    /// read as step progress (<see cref="PhysicsCacheProtocol"/>), its stderr goes to the install log, and cancelling ends it. The bake
    /// holds <see cref="MemoryEstimates.PhysicsCacheBakeBytes"/> of the <see cref="MemoryBudget"/> for as long as it runs.
    /// </summary>
    internal static class PhysicsCacheBake
    {
        private const int StderrTailLines = 20;

        /// <param name="phase">The progress phase of <see cref="InstallSteps.BakePhysicsCache"/>, begun without a total.</param>
        /// <exception cref="FileNotFoundException">The install has no game executable to run.</exception>
        /// <exception cref="InvalidOperationException">The bake could not be started, crashed or exited with an error code; the message ends with the tail of its stderr.</exception>
        /// <exception cref="OperationCanceledException"><paramref name="ct"/> was cancelled; the bake is killed.</exception>
        public static void Run(InstallLocations paths, int phase, MemoryBudget memory, CancellationToken ct)
        {
            string executable = paths.GameExecutable;
            if (!File.Exists(executable))
                throw new FileNotFoundException($"Cannot bake the physics cache: the install has no {GameFiles.ExecutableName} (build the engine and install it with the game).", executable);

            using var lease = memory.Reserve(MemoryEstimates.PhysicsCacheBakeBytes, ct);
            using var covered = lease.CoverChildProcesses();
            Run(CreateStartInfo(executable, paths.InstallRoot), phase, ct);
        }

        internal static ProcessStartInfo CreateStartInfo(string executable, string installRoot)
        {
            var startInfo = new ProcessStartInfo
            {
                FileName = executable,
                WorkingDirectory = installRoot,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                UseShellExecute = false,
                CreateNoWindow = true,
            };
            startInfo.ArgumentList.Add(PhysicsCacheProtocol.Argument);
            startInfo.Environment[PhysicsCacheProtocol.InstallDirVariable] = installRoot;
            return startInfo;
        }

        internal static void Run(ProcessStartInfo startInfo, int phase, CancellationToken ct)
        {
            Console.WriteLine();
            Console.WriteLine($"Baking the physics cache ({Path.GetFileName(startInfo.FileName)} {PhysicsCacheProtocol.Argument})…");
            var elapsed = Stopwatch.StartNew();
            var progress = new PhysicsCacheProgress(phase);
            var stderrTail = new LineTail(StderrTailLines);
            using var process = new Process { StartInfo = startInfo, EnableRaisingEvents = true };
            process.OutputDataReceived += (_, e) =>
            {
                if (e.Data == null) return;
                Console.WriteLine($"  {e.Data}");
                progress.Handle(e.Data);
            };
            process.ErrorDataReceived += (_, e) =>
            {
                if (e.Data == null) return;
                Console.Error.WriteLine($"  {e.Data}");
                stderrTail.Add(e.Data);
            };

            try
            {
                process.Start();
            }
            catch (Exception ex) when (ex is Win32Exception or InvalidOperationException)
            {
                throw new InvalidOperationException($"Cannot bake the physics cache: {startInfo.FileName} could not be started: {ex.Message}", ex);
            }

            using var job = WorkerProcesses.TryContainInJob(process);
            try
            {
                WorkerProcesses.AttachToCoveringLease(process, job);
                WorkerProcesses.LowerPriority(process);
                process.BeginOutputReadLine();
                process.BeginErrorReadLine();
            }
            catch
            {
                WorkerProcesses.Terminate(job, process);
                throw;
            }

            WorkerProcesses.WaitForWorker(process, () => WorkerProcesses.Terminate(job, process), ct);
            elapsed.Stop();
            RequireSuccess(process.ExitCode, elapsed.Elapsed, stderrTail);
            if (progress.Summary is not { } summary)
                throw new InvalidOperationException(
                    $"The physics cache bake failed: {GameFiles.ExecutableName} exited 0 without reporting completion (no 'done' or 'up to date' line); it may be a build that does not know {PhysicsCacheProtocol.Argument}.");
            progress.Complete();
            InstallProgress.SetDetail(phase, summary);
            Console.WriteLine($"Physics cache {summary}.");
        }

        private static void RequireSuccess(int exitCode, TimeSpan elapsed, LineTail stderrTail)
        {
            if (exitCode == 0) return;
            string tail = stderrTail.Text();
            throw new InvalidOperationException(
                $"The physics cache bake failed: {GameFiles.ExecutableName} exited with code {exitCode} (0x{(uint)exitCode:X8}) after {elapsed:mm\\:ss}."
                + (tail.Length == 0 ? " It printed nothing to stderr." : $" Its last stderr lines:{Environment.NewLine}{tail}"));
        }

        /// <summary>The last lines added, kept for the error message of a failed run.</summary>
        private sealed class LineTail(int capacity)
        {
            private readonly Queue<string> _lines = new();

            public void Add(string line)
            {
                lock (_lines)
                {
                    _lines.Enqueue(line);
                    while (_lines.Count > capacity)
                        _lines.Dequeue();
                }
            }

            public string Text()
            {
                lock (_lines) return string.Join(Environment.NewLine, _lines);
            }
        }
    }
}
