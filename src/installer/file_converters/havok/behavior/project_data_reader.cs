namespace AssetConverter.Havok.Behavior
{
    /// <summary>hkbProjectData with its hkbProjectStringData: the character files of a project.</summary>
    public static class ProjectDataReader
    {
        public const string ProjectClass = "hkbProjectData";
        private const string StringDataClass = "hkbProjectStringData";

        // hkbProjectData
        private const int StringData = 0x20;
        // hkbProjectStringData
        private const int BehaviorFilenames = 0x20;
        private const int CharacterFilenames = 0x30;

        public static ProjectFileDocument Read(HavokObject projectObject, string file, BehaviorDecodeContext context)
        {
            ArgumentNullException.ThrowIfNull(projectObject);
            ArgumentNullException.ThrowIfNull(context);
            var strings = context.RequireInline(context.Reader(projectObject), StringData, StringDataClass, "project string data");
            return new ProjectFileDocument(
                BehaviorJson.SchemaVersion, file,
                strings.StringArray(CharacterFilenames, "project character file names"),
                strings.StringArray(BehaviorFilenames, "project behavior file names"));
        }
    }
}
