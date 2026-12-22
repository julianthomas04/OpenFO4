using Dapper;
using Microsoft.Data.Sqlite;
using Xunit;

namespace InstallerTests
{
    /// <summary>
    /// Checks the structure of the terminal condition tables in the converted database of the install named by <c>OPENFO4_INSTALL_DIR</c>
    /// (<c>assets/data/data.db</c>, opened read-only; no game file is read). Explicit: run with <c>-- xUnit.Explicit=only</c>; it never runs
    /// in the regular suite.
    /// </summary>
    public sealed class EsmTerminalConditionsRealInstallTests : IDisposable
    {
        readonly SqliteConnection _connection;

        public EsmTerminalConditionsRealInstallTests()
        {
            string? install = Environment.GetEnvironmentVariable("OPENFO4_INSTALL_DIR");
            Assert.SkipWhen(string.IsNullOrEmpty(install), "OPENFO4_INSTALL_DIR names no converted install.");
            _connection = new SqliteConnection(new SqliteConnectionStringBuilder
            {
                DataSource = Path.Combine(install!, "assets", "data", "data.db"),
                Mode = SqliteOpenMode.ReadOnly,
                Pooling = false,
            }.ToString());
            _connection.Open();
        }

        public void Dispose() => _connection.Dispose();

        [Theory(Explicit = true)]
        [InlineData("terminal_menu_item_conditions", "item_ord", "terminal_menu_items")]
        [InlineData("terminal_body_text_conditions", "body_ord", "terminal_body_texts")]
        public void EveryConditionBelongsToAnEntryOfItsTerminal(string conditions, string ownerOrd, string entries)
        {
            long orphans = _connection.QuerySingle<long>(
                $@"SELECT COUNT(*) FROM {conditions} c
                   LEFT JOIN {entries} e ON e.terminal = c.terminal AND e.ord = c.{ownerOrd}
                   WHERE e.terminal IS NULL");

            Assert.Equal(0, orphans);
        }

        [Theory(Explicit = true)]
        [InlineData("terminal_menu_item_conditions", "item_ord")]
        [InlineData("terminal_body_text_conditions", "body_ord")]
        public void TheConditionsOfEachEntryAreNumberedFromZeroWithoutGaps(string conditions, string ownerOrd)
        {
            long irregular = _connection.QuerySingle<long>(
                $@"SELECT COUNT(*) FROM (
                       SELECT terminal, {ownerOrd} FROM {conditions}
                       GROUP BY terminal, {ownerOrd}
                       HAVING MIN(ord) <> 0 OR MAX(ord) + 1 <> COUNT(*))");

            Assert.Equal(0, irregular);
        }

        [Theory(Explicit = true)]
        [InlineData("terminal_menu_item_conditions")]
        [InlineData("terminal_body_text_conditions")]
        public void EveryConditionOwnerIsAStoredTerminal(string conditions)
        {
            long orphans = _connection.QuerySingle<long>(
                $"SELECT COUNT(*) FROM {conditions} c LEFT JOIN terminals t ON t.form_key = c.terminal WHERE t.form_key IS NULL");

            Assert.Equal(0, orphans);
        }
    }
}
