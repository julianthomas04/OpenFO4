using System.ComponentModel;
using System.Diagnostics;
using AssetConverter.Pipeline;

namespace AssetConverter
{
    /// <summary>What every long-running child process of the install shares (the collision worker, the physics cache bake): lowering its priority, containing it in a job, waiting for it and ending it.</summary>
    internal static class WorkerProcesses
    {
        private static readonly TimeSpan GraceAfterKill = TimeSpan.FromSeconds(10);

        /// <summary>
        /// Best-effort first line of defence, covering the worker's start-up: a worker that keeps normal priority still produces the same
        /// output, only slower for the other lanes, so a failure is a warning.
        /// </summary>
        internal static void LowerPriority(Process worker)
        {
            try
            {
                worker.PriorityClass = ProcessPriorityClass.BelowNormal;
            }
            catch (Exception ex) when (ex is InvalidOperationException or Win32Exception or NotSupportedException)
            {
                Console.Error.WriteLine($"WARNING: could not lower the priority of the worker process: {ex.Message}");
            }
        }

        /// <summary>
        /// Waits for the worker to exit and its output to end; cancelling <paramref name="ct"/> calls <paramref name="kill"/>, waits a
        /// bounded time for the exit and throws <see cref="OperationCanceledException"/>.
        /// </summary>
        internal static void WaitForWorker(Process worker, Action kill, CancellationToken ct)
        {
            try
            {
                worker.WaitForExitAsync(ct).GetAwaiter().GetResult();
            }
            catch (OperationCanceledException)
            {
                kill();
                if (!worker.WaitForExit((int)GraceAfterKill.TotalMilliseconds))
                    Console.Error.WriteLine($"WARNING: the worker process did not exit within {GraceAfterKill.TotalSeconds:0} s of being killed.");
                throw;
            }
        }

        /// <summary>Puts the worker's process tree in a job; without one, <see cref="Terminate"/> can only stop the tree as it is at that moment.</summary>
        internal static WorkerProcessJob? TryContainInJob(Process worker)
        {
            if (!OperatingSystem.IsWindows()) return null;
            try
            {
                return WorkerProcessJob.Contain(worker);
            }
            catch (Win32Exception ex)
            {
                Console.Error.WriteLine($"WARNING: could not put the worker process in a job object, so processes it starts late may outlive a cancellation: {ex.Message}");
                return null;
            }
        }

        /// <summary>Attaches the worker, as its job when it has one, to the memory lease covering the calling flow, if any.</summary>
        internal static void AttachToCoveringLease(Process worker, WorkerProcessJob? job)
        {
            if (OperatingSystem.IsWindows())
                MemoryLease.AttachToCovering(footprint => job?.Memory(footprint) ?? ChildProcessMemory.Of(worker, footprint));
        }

        /// <summary>Ends the worker and every process it started, including ones it starts while this runs.</summary>
        internal static void Terminate(WorkerProcessJob? job, Process worker)
        {
            if (job != null)
            {
                try
                {
                    job.Terminate();
                    return;
                }
                catch (Win32Exception ex)
                {
                    Console.Error.WriteLine($"WARNING: could not end the worker's job, stopping its process tree instead: {ex.Message}");
                }
            }
            KillWorker(worker);
        }

        internal static void KillWorker(Process worker)
        {
            try
            {
                worker.Kill(entireProcessTree: true);
            }
            catch (InvalidOperationException)
            {
                // Already exited: nothing left to kill.
            }
            catch (Exception ex) when (ex is Win32Exception or AggregateException or NotSupportedException)
            {
                Console.Error.WriteLine($"WARNING: could not stop the worker process tree: {ex.Message}");
            }
        }
    }
}
