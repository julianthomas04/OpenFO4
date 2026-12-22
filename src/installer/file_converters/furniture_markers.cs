using Mutagen.Bethesda.Fallout4;

namespace AssetConverter
{
    internal sealed record MarkerOffset(float X, float Y, float Z);

    /// <summary>One furniture marker (SNAM) as furniture and terminal records both carry it.</summary>
    internal sealed record FurnitureMarker(MarkerOffset Offset, float RotationZ, string? Keyword, int EntryTypes)
    {
        public static FurnitureMarker Of(IFurnitureMarkerParametersGetter marker) => new(
            new MarkerOffset(marker.Offset.X, marker.Offset.Y, marker.Offset.Z),
            marker.RotationZ,
            LinkKey.Text(marker.Keyword),
            (int)marker.EntryTypes);
    }

    /// <summary>The markers JSON of the furniture table, which has never held the entry types.</summary>
    internal sealed record FurnitureMarkerJson(MarkerOffset Offset, float RotationZ, string? Keyword)
    {
        public static FurnitureMarkerJson Of(FurnitureMarker marker) => new(marker.Offset, marker.RotationZ, marker.Keyword);
    }
}
