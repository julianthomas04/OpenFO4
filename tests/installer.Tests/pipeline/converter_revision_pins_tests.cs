using AssetConverter;
using AssetConverter.Audio;
using AssetConverter.Havok;
using AssetConverter.Pipeline;
using AssetConverter.ShaderTranslation;
using AssetConverter.UiLayout;
using AssetConverter.Video;
using Xunit;

namespace InstallerTests.Pipeline
{
    /// <summary>
    /// Developer guard: ties each converter's own version constant to the revision of the asset group it produces. Changing a constant
    /// changes converted output, so the group's revision must be bumped with it, otherwise installs made earlier keep the stale output.
    /// </summary>
    public sealed class ConverterRevisionPinsTests
    {
        public static TheoryData<string, string, long, long, int> Pins() => new()
        {
            { AssetGroups.Id(AssetGroup.Shaders), nameof(ShaderTranslatorVersion), ShaderTranslatorVersion.Value, 2, 1 },
            { AssetGroups.Id(AssetGroup.Meshes), nameof(NifNodeExtras), NifNodeExtras.Version, 1, 1 },
            { AssetGroups.Id(AssetGroup.Meshes), nameof(ParticleSystemExtras), ParticleSystemExtras.Version, 1, 1 },
            { AssetGroups.Id(AssetGroup.Meshes), nameof(EffectMaterialExtras), EffectMaterialExtras.Version, 1, 1 },
            { AssetGroups.Id(AssetGroup.Collision), nameof(CollisionSidecars), CollisionSidecars.ExtractorVersion, 4, 3 },
            { AssetGroups.Id(AssetGroup.Audio), nameof(AudioConversion), AudioConversion.ConverterVersion, 1, 1 },
            { AssetGroups.Id(AssetGroup.Video), nameof(VideoConversion), VideoConversion.ConverterVersion, 1, 1 },
           { AssetGroups.Id(AssetGroup.Interface), nameof(FontExtractor), FontExtractor.ExtractorVersion, 1, 5 },
            { AssetGroups.Id(AssetGroup.Interface), nameof(PipboyArtExtractor), PipboyArtExtractor.ExtractorVersion, 6, 5 },
            { AssetGroups.Id(AssetGroup.Interface), nameof(UiDocumentHeader), UiDocumentHeader.ExtractorVersion, 9, 5 },
            // Revision 7: race subgraphs, armor addons and first-person weapon data are extracted. Revision 8: the script tables. Revision 9: the placed primitive volumes. Revision 10: the container, lock and leveled list data. Revision 11: the scene tables and the INFO order, flags, conditions and responses. Revision 12: the collision layer of the placed primitives. Revision 13: sound attenuation, category snapshots and category links. Revision 14: the terminal texts, menu items, body texts, holotapes and the conditions of menu items and body texts.
            { AssetGroups.Id(AssetGroup.TexturesDatabase), nameof(StringTables), StringTables.ExtractorVersion, 1, 14 },
        };

        [Theory]
        [MemberData(nameof(Pins))]
        public void AConverterVersionAndItsGroupRevisionChangeTogether(string groupId, string converter, long version, long pinnedVersion, int pinnedRevision)
        {
            Assert.True(AssetGroups.TryFromId(groupId, out var group));
            Assert.True(
                version == pinnedVersion && AssetGroups.CurrentRevisions[group] == pinnedRevision,
                $"{converter} is at version {version} (pinned {pinnedVersion}) and the '{AssetGroups.Id(group)}' group at revision {AssetGroups.CurrentRevisions[group]} (pinned {pinnedRevision}). " +
                $"A converter version change alters the converted output: bump the '{AssetGroups.Id(group)}' revision in AssetGroups and update this pin to the new version and revision.");
        }
    }
}
