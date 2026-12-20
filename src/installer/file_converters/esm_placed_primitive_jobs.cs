using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    public partial class ESMLoader
    {
        /// <summary>
        /// The XPRM primitive of every placed reference the cell load keeps, with the reference's XTRI collision layer index (null without one).
        /// The job owns no records rows and no record type, so a reload of its table does not run the cell scan that fills <c>cells</c> and
        /// <c>placed_objects</c>.
        /// </summary>
        internal static RecordJob PlacedPrimitivesJob() => new(["placed_primitives"], [],
            (loader, context, conn, transaction) =>
            {
                BatchInsert.Execute(conn, transaction, "placed_primitives",
                    ["ref", "type", "bounds_x", "bounds_y", "bounds_z", "color_r", "color_g", "color_b", "unknown", "collision_layer"],
                    PlacedPrimitiveRows(context.File, loader.ReadFailures));
                return Task.CompletedTask;
            });

        internal static IReadOnlyList<object?[]> PlacedPrimitiveRows(IFallout4ModGetter file, ReadFailureTally readFailures) =>
            PlacedReferencesOf(file, readFailures)
                .OfType<IPlacedObjectGetter>()
                .Where(placed => placed.Primitive is not null)
                .Select(placed => PrimitiveRow(placed.FormKey.ToString(), placed.Primitive!, placed.CollisionLayer))
                .ToList();

        private static object?[] PrimitiveRow(string reference, IPlacedPrimitiveGetter primitive, uint? collisionLayer) =>
        [
            reference, (int)primitive.Type, primitive.Bounds.X, primitive.Bounds.Y, primitive.Bounds.Z,
            primitive.Color.R, primitive.Color.G, primitive.Color.B, primitive.Unknown, collisionLayer,
        ];
    }
}
