using System.Text.Json.Serialization;
using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    internal sealed record MarkerOffset(float X, float Y, float Z);

    /// <summary>
    /// One furniture marker (SNAM) as furniture and terminal records both carry it. Furniture stores it as JSON, which has
    /// never held the entry types, so they stay out of it.
    /// </summary>
    internal sealed record FurnitureMarker(MarkerOffset Offset, float RotationZ, string? Keyword, [property: JsonIgnore] int EntryTypes)
    {
        public static FurnitureMarker Of(IFurnitureMarkerParametersGetter marker) => new(
            new MarkerOffset(marker.Offset.X, marker.Offset.Y, marker.Offset.Z),
            marker.RotationZ,
            LinkKey.Text(marker.Keyword),
            (int)marker.EntryTypes);
    }
}
