using AssetConverter;
using Xunit;

namespace InstallerTests
{
    public sealed class TableSelectionTests
    {
        [Fact]
        public void ArchiveTablesAloneNeedNoEsmReload()
        {
            var selection = TableSelection.Create(["voice_files"]);

            Assert.Null(selection.Esm);
            Assert.Equal(["voice_files"], selection.Archive);
        }

        [Fact]
        public void EsmAndArchiveTablesAreBothPlanned()
        {
            var selection = TableSelection.Create(["voice_files", "keywords"]);

            Assert.Equal(["keywords"], selection.Esm?.Tables);
            Assert.Equal(["voice_files"], selection.Archive);
        }

        [Theory]
        [InlineData("nope", "voice_files")]
        [InlineData("voice_files", "nope")]
        [InlineData("keywords", "nope")]
        public void AnUnknownNameFailsTheWholeSelectionNamingIt(params string[] requested)
        {
            var error = Assert.Throws<TableSelectionException>(() => TableSelection.Create(requested));

            Assert.Contains("Unknown table(s): nope.", error.Message);
        }

        [Theory]
        [InlineData("nope", "voice_files")]
        [InlineData("keywords", "nope", "voice_files")]
        public void AnUnknownNameInAMixedListIsRejectedBeforeAnythingIsStagedReadOrReloaded(params string[] requested)
        {
            var steps = new Steps();

            Assert.Throws<TableSelectionException>(() => steps.Refill(TableSelection.Create(requested)));

            Assert.Empty(steps.Calls);
        }

        [Fact]
        public void NoTableFailsTheSelection() =>
            Assert.Throws<TableSelectionException>(() => TableSelection.Create([]));

        sealed class Steps(IReadOnlySet<string>? failing = null)
        {
            public List<string> Calls { get; } = [];
            public StringWriter Error { get; } = new();

            bool Fails(string step) => failing?.Contains(step) == true;

            public void Refill(TableSelection selection) => selection.Refill(
                () => Calls.Add("stage"),
                table =>
                {
                    Calls.Add($"read {table}");
                    if (Fails($"read {table}")) return null;
                    return () => { Calls.Add($"write {table}"); return !Fails($"write {table}"); };
                },
                _ =>
                {
                    Calls.Add("esm");
                    if (Fails("esm")) return EsmReloadOutcome.Failed;
                    return Fails("esm post-step") ? EsmReloadOutcome.CommittedWithFailedPostStep : EsmReloadOutcome.Complete;
                },
                Error);
        }

        static Steps Failing(params string[] steps) => new(steps.ToHashSet());

        [Fact]
        public void EveryArchiveTableIsReadBeforeTheEsmReloadAndWrittenAfterIt()
        {
            var steps = new Steps();

            steps.Refill(TableSelection.Create(["keywords", "voice_files"]));

            Assert.Equal(["read voice_files", "stage", "esm", "write voice_files"], steps.Calls);
            Assert.Empty(steps.Error.ToString());
        }

        [Fact]
        public void AnArchiveTableAloneNeverReloadsTheEsm()
        {
            var steps = new Steps();

            steps.Refill(TableSelection.Create(["voice_files"]));

            Assert.Equal(["read voice_files", "write voice_files"], steps.Calls);
        }

        [Fact]
        public void AnArchiveTableThatCannotBeReadStopsBeforeAnythingIsReloadedOrWritten()
        {
            var steps = Failing("read second");

            steps.Refill(new TableSelection(TableReloadPlan.Create(["keywords"]), ["first", "second"]));

            Assert.Equal(["read first", "read second"], steps.Calls);
            Assert.Empty(steps.Error.ToString());
        }

        [Fact]
        public void AFailedEsmReloadWritesNoArchiveTableAndReportsNothingCommitted()
        {
            var steps = Failing("esm");

            steps.Refill(TableSelection.Create(["keywords", "voice_files"]));

            Assert.Equal(["read voice_files", "stage", "esm"], steps.Calls);
            Assert.Empty(steps.Error.ToString());
        }

        [Fact]
        public void AnEsmPostStepFailingAfterTheCommitWritesNoArchiveTableAndNamesWhatWasCommittedAndWhatWasNot()
        {
            var steps = Failing("esm post-step");

            steps.Refill(new TableSelection(TableReloadPlan.Create(["keywords"]), ["first", "second"]));

            Assert.Equal(["read first", "read second", "stage", "esm"], steps.Calls);
            Assert.Contains("The ESM tables keywords were committed; these archive tables were not written: first, second.", steps.Error.ToString());
        }

        [Fact]
        public void AnEsmPostStepFailingWithNoArchiveTableSelectedAddsNoMessage()
        {
            var steps = Failing("esm post-step");

            steps.Refill(TableSelection.Create(["keywords"]));

            Assert.Empty(steps.Error.ToString());
        }

        [Fact]
        public void AFailedArchiveWriteNamesTheEsmTablesAndTheArchiveTablesAlreadyCommitted()
        {
            var steps = Failing("write second");

            steps.Refill(new TableSelection(TableReloadPlan.Create(["keywords"]), ["first", "second", "third"]));

            Assert.Equal(["read first", "read second", "read third", "stage", "esm", "write first", "write second"], steps.Calls);
            Assert.Contains("Already committed before this failure: ESM tables keywords; archive table first.", steps.Error.ToString());
        }

        [Fact]
        public void AFailedFirstArchiveWriteOfAnArchiveOnlySelectionReportsNothingCommitted()
        {
            var steps = Failing("write voice_files");

            steps.Refill(TableSelection.Create(["voice_files"]));

            Assert.Empty(steps.Error.ToString());
        }
    }
}
