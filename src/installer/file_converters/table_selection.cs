namespace AssetConverter
{
    /// <summary>How an ESM table reload ended: nothing committed, committed but a post-step failed, or finished.</summary>
    internal enum EsmReloadOutcome
    {
        Failed,
        CommittedWithFailedPostStep,
        Complete,
    }

    /// <summary>
    /// The tables named for <c>esm-only --tables</c>, checked as a whole: the ones the ESM fills (<see cref="Esm"/>, null when none is named)
    /// and the ones filled from the game's archives (<see cref="Archive"/>).
    /// </summary>
    internal sealed record TableSelection(TableReloadPlan? Esm, IReadOnlyList<string> Archive)
    {
        /// <exception cref="TableSelectionException">No table is named, or a name is neither an ESM nor an archive table.</exception>
        public static TableSelection Create(IEnumerable<string> requested)
        {
            var (esmTables, archiveTables) = ArchiveTables.Split(requested);
            bool onlyArchiveTables = esmTables.Count == 0 && archiveTables.Count > 0;
            return new(onlyArchiveTables ? null : TableReloadPlan.Create(esmTables), archiveTables);
        }

        /// <summary>
        /// Reads and checks every archive table first, then stages the inputs of the ESM reload and reloads the ESM tables, then writes the archive tables last. A table that cannot
        /// be read or an ESM reload that fails therefore leaves the database as the failed step found it; a write that fails reports on
        /// <paramref name="error"/> what the steps before it already committed. Stops at the first failure; each step reports its own failure and sets the exit code, so the method returns nothing.
        /// </summary>
        /// <param name="stageEsmInputs">Makes ready what the ESM reload reads; runs only when ESM tables are selected, after the archive tables were read.</param>
        /// <param name="prepareArchiveTable">Reads one archive table and returns its write, or null after reporting why it cannot.</param>
        public void Refill(Action stageEsmInputs, Func<string, Func<bool>?> prepareArchiveTable, Func<TableReloadPlan, EsmReloadOutcome> reloadEsm, TextWriter error)
        {
            var writes = new List<(string Table, Func<bool> Write)>();
            foreach (string table in Archive)
            {
                var write = prepareArchiveTable(table);
                if (write is null) return;
                writes.Add((table, write));
            }

            if (Esm is not null)
            {
                stageEsmInputs();
                var outcome = reloadEsm(Esm);
                if (outcome == EsmReloadOutcome.CommittedWithFailedPostStep) ReportUnwrittenArchiveTables(error);
                if (outcome != EsmReloadOutcome.Complete) return;
            }

            var committed = new List<string>();
            if (Esm is not null) committed.Add($"ESM tables {string.Join(", ", Esm.Tables)}");
            foreach (var (table, write) in writes)
            {
                if (!write())
                {
                    ReportCommitted(committed, error);
                    return;
                }
                committed.Add($"archive table {table}");
            }
        }

        private void ReportUnwrittenArchiveTables(TextWriter error)
        {
            if (Archive.Count > 0)
                error.WriteLine($"The ESM tables {string.Join(", ", Esm!.Tables)} were committed; these archive tables were not written: {string.Join(", ", Archive)}.");
        }

        private static void ReportCommitted(IReadOnlyList<string> committed, TextWriter error)
        {
            if (committed.Count > 0)
                error.WriteLine($"Already committed before this failure: {string.Join("; ", committed)}.");
        }
    }
}
