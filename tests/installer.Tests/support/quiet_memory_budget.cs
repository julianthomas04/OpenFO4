using AssetConverter.Pipeline;

namespace InstallerTests
{
    /// <summary>
    /// Budgets for tests that are not about reclaiming or logging: a waiter blocked on such a budget must not run a real compacting
    /// collection of the shared test process or write to its console.
    /// </summary>
    internal static class QuietMemoryBudget
    {
        public static MemoryBudget OfCapacity(long capacity) => new(capacity)
        {
            Reclaim = () => { },
            ReclaimableBytes = () => 0,
            Log = _ => { },
        };
    }
}
