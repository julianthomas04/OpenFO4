using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    // How the load and the work discovery read the same record groups and cell batches, so both see the same records.
    public partial class ESMLoader
    {
        private static bool IsUnknownRecordType(Exception ex) =>
            ex.Message.Contains("Unknown major record type") ||
            (ex.InnerException?.Message.Contains("Unknown major record type") ?? false);

        // Reads a record group; a record type Mutagen does not know is not a Fallout 4 record type and yields skipped.
        private static TResult ReadGroup<T, TResult>(IEnumerable<T> records, Func<IEnumerable<T>, TResult> read, TResult skipped)
        {
            try { return read(records); }
            catch (Exception ex) when (IsUnknownRecordType(ex)) { return skipped; }
        }

        private static List<ICellGetter> WorldspaceCells(IWorldspaceGetter worldspace, ReadFailureTally readFailures)
        {
            var cells = new List<ICellGetter>();
            if (worldspace.TopCell != null) cells.Add(worldspace.TopCell);
            if (worldspace.SubCells != null) ExtractCellsRecursive(worldspace.SubCells, cells, readFailures);
            return cells;
        }

        /// <summary>Every cell the cell load reads: the worldspace cells and the top-level interiors.</summary>
        internal static IEnumerable<ICellGetter> AllCells(IFallout4ModGetter file, ReadFailureTally readFailures) =>
            file.Worldspaces.SelectMany(worldspace => WorldspaceCells(worldspace, readFailures)).Concat(TopLevelCells(file, readFailures));

        /// <summary>The references the cell load turns into placed_objects rows, in cell order.</summary>
        internal static IEnumerable<IPlacedGetter> PlacedReferencesOf(IFallout4ModGetter file, ReadFailureTally readFailures) => AllCells(file, readFailures)
            .SelectMany(cell => (cell.Persistent ?? []).Concat(cell.Temporary ?? []))
            .Where(PlacedReferences.IsKept);

        private static List<ICellGetter> TopLevelCells(IFallout4ModGetter file, ReadFailureTally readFailures)
        {
            var cells = new List<ICellGetter>();
            if (file.Cells != null) ExtractCellsRecursive(file.Cells, cells, readFailures);
            return cells;
        }
    }
}
