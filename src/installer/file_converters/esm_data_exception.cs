using System.Runtime.ExceptionServices;

namespace AssetConverter
{
    /// <summary>
    /// A record holds data the importer cannot represent in the database (an unknown record variant, a condition shape without a column):
    /// the import stops and names the record instead of storing a guess.
    /// </summary>
    public sealed class UnsupportedEsmDataException(string message, Exception? inner = null) : ConversionStepException(message, inner)
    {
        /// <summary>Fails a record type's pass once, naming every record that failed, so one run lists all of them.</summary>
        public static void ThrowCollected(IReadOnlyList<UnsupportedEsmDataException> failures, string recordType)
        {
            if (failures.Count == 1)
                ExceptionDispatchInfo.Throw(failures[0]);
            if (failures.Count > 1)
                throw new UnsupportedEsmDataException(
                    $"{failures.Count} {recordType} records hold data the database cannot store:{Environment.NewLine}"
                    + string.Join(Environment.NewLine, failures.Select(failure => "  " + failure.Message)),
                    new AggregateException(failures));
        }
    }
}
