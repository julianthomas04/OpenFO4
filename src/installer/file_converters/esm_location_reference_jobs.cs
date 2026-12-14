using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;

namespace AssetConverter
{
    internal sealed record LocationRefEntryRow(
        string List, int Ord, int? IsActor, string? Ref, string? RefType, string? AtLocation, int? GridX, int? GridY, string? ActorBase);

    /// <summary>
    /// The reference lists of a location. The actor-cell (AC..) and location-cell (LC..) lists carry a cell grid or an actor along with
    /// the reference; the reference-cell (RC..) lists are bare links. <c>IsActor</c> tells the three apart: 1, 0 and null.
    /// </summary>
    internal static class LocationRefEntries
    {
        public const string StaticList = "static";
        public const string UniqueList = "unique";
        public const string PersistentList = "persistent";

        public static IReadOnlyList<LocationRefEntryRow> Rows(ILocationGetter location)
        {
            var rows = new List<LocationRefEntryRow>();
            rows.AddRange(StaticRows(location.ActorCellStaticReferences, isActor: 1));
            rows.AddRange(StaticRows(location.LocationCellStaticReferences, isActor: 0));
            rows.AddRange(Bare(StaticList, location.ReferenceCellStaticReferences, (link, ord) => new(StaticList, ord, null, link, null, null, null, null, null)));
            rows.AddRange(UniqueRows(location.ActorCellUniques, isActor: 1));
            rows.AddRange(UniqueRows(location.LocationCellUniques, isActor: 0));
            rows.AddRange(Bare(UniqueList, location.ReferenceCellUnique, (link, ord) => new(UniqueList, ord, null, null, null, null, null, null, link)));
            rows.AddRange(PersistentRows(location.ActorCellPersistentReferences, isActor: 1));
            rows.AddRange(PersistentRows(location.LocationCellPersistentReferences, isActor: 0));
            rows.AddRange(Bare(PersistentList, location.ReferenceCellPersistentReferences, (link, ord) => new(PersistentList, ord, null, link, null, null, null, null, null)));
            return rows;
        }

        private static IEnumerable<LocationRefEntryRow> StaticRows(IReadOnlyList<ILocationCellStaticReferenceGetter>? entries, int isActor) =>
            (entries ?? []).Select((entry, ord) => new LocationRefEntryRow(
                StaticList, ord, isActor, LinkKey.Text(entry.Marker), LinkKey.Text(entry.LocationRefType), LinkKey.Text(entry.Location),
                entry.Grid.X, entry.Grid.Y, null));

        private static IEnumerable<LocationRefEntryRow> UniqueRows(IReadOnlyList<ILocationCellUniqueGetter>? entries, int isActor) =>
            (entries ?? []).Select((entry, ord) => new LocationRefEntryRow(
                UniqueList, ord, isActor, LinkKey.Text(entry.Ref), null, LinkKey.Text(entry.Location), null, null, LinkKey.Text(entry.Actor)));

        private static IEnumerable<LocationRefEntryRow> PersistentRows(IReadOnlyList<ILocationReferenceGetter>? entries, int isActor) =>
            (entries ?? []).Select((entry, ord) => new LocationRefEntryRow(
                PersistentList, ord, isActor, LinkKey.Text(entry.Actor), null, LinkKey.Text(entry.Location), entry.Grid.X, entry.Grid.Y, null));

        private static IEnumerable<LocationRefEntryRow> Bare(string list, IEnumerable<IFormLinkGetter>? links, Func<string?, int, LocationRefEntryRow> row) =>
            (links ?? []).Select((link, ord) => row(LinkKey.Text(link), ord));
    }

    public partial class ESMLoader
    {
        /// <summary>
        /// The XLRT list of every placed reference the cell load keeps. The job owns no records rows and no record type, so a reload of
        /// its table does not run the cell scan that fills <c>cells</c> and <c>placed_objects</c>.
        /// </summary>
        internal static RecordJob PlacedLocationRefTypesJob() => new(["placed_location_ref_types"], [],
            (loader, context, conn, transaction) =>
            {
                BatchInsert.Execute(conn, transaction, "placed_location_ref_types", ["ref", "ord", "ref_type"],
                    PlacedLocationRefTypeRows(context.File, loader.ReadFailures));
                return Task.CompletedTask;
            });

        internal static IReadOnlyList<object?[]> PlacedLocationRefTypeRows(IFallout4ModGetter file, ReadFailureTally readFailures)
        {
            var batches = file.Worldspaces.Select(worldspace => WorldspaceCells(worldspace, readFailures)).Append(TopLevelCells(file, readFailures));
            return batches.SelectMany(cells => cells)
                .SelectMany(cell => (cell.Persistent ?? []).Concat(cell.Temporary ?? []))
                .Where(PlacedReferences.IsKept)
                .SelectMany(placed => LocationRefTypes(placed).Select((refType, ord) => new object?[]
                {
                    placed.FormKey.ToString(),
                    ord,
                    LinkKey.Text(refType) ?? throw new UnsupportedEsmDataException($"Placed reference {placed.FormKey}: location reference type {ord} is a null link."),
                }))
                .ToList();
        }

        private static IReadOnlyList<IFormLinkGetter> LocationRefTypes(IPlacedGetter placed) => placed switch
        {
            IPlacedObjectGetter placedObject => placedObject.LocationRefTypes?.ToList<IFormLinkGetter>() ?? [],
            IPlacedNpcGetter placedNpc => placedNpc.LocationRefTypes?.ToList<IFormLinkGetter>() ?? [],
            _ => throw new InvalidOperationException($"Placed reference {placed.FormKey} of type {placed.GetType().Name} is neither an object nor an actor reference."),
        };
    }
}
