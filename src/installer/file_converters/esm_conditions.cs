using Dapper;
using Microsoft.Data.Sqlite;
using Mutagen.Bethesda.Fallout4;
using Mutagen.Bethesda.Plugins;
using Noggog;

namespace AssetConverter
{
    internal static class LinkKey
    {
        /// <summary>The form key of a link as the tables store it; NULL for a null link.</summary>
        public static string? Text(IFormLinkGetter link) => link.IsNull ? null : link.FormKey.ToString();
    }

    internal static class DistinctKeys
    {
        /// <summary>Rejects a record whose sub-items repeat an id the database keys them by, so no row silently replaces another.</summary>
        public static void Require<T>(IEnumerable<T> ids, string subject, string what) where T : notnull
        {
            var repeated = ids.GroupBy(id => id).FirstOrDefault(group => group.Count() > 1);
            if (repeated is not null)
                throw new UnsupportedEsmDataException($"{subject}: the {what} id {repeated.Key} appears {repeated.Count()} times, and the database keys each {what} by its id.");
        }
    }

    /// <summary>One condition as table columns. <see cref="Ord"/> locates it under its owner and is set by <see cref="ConditionTable"/>.</summary>
    internal sealed record ConditionRow(
        int Function, int CompareOperator, bool OrFlag, int Flags, double? CompareValue, string? CompareGlobal, int RunOn, string? Reference,
        int Param1Number, string? Param1Record, string? Param1String,
        int Param2Number, string? Param2Record, string? Param2String,
        int Param3)
    {
        public int Ord { get; init; }
    }

    /// <summary>One record condition as database columns; shapes with no column (non-function data, no comparison value) are an error, never dropped.</summary>
    internal static class ConditionMapper
    {
        public static ConditionRow Map(IConditionGetter condition, string subject)
        {
            if (condition.Data is not IFunctionConditionDataGetter data)
                throw new UnsupportedEsmDataException($"{subject}: a {condition.Data?.GetType().Name ?? "missing"} condition is not a function condition, which is the only shape the database stores.");

            (double? value, string? global) = condition switch
            {
                IConditionFloatGetter literal => ((double?)literal.ComparisonValue, (string?)null),
                IConditionGlobalGetter byGlobal when !byGlobal.ComparisonValue.IsNull => ((double?)null, byGlobal.ComparisonValue.FormKey.ToString()),
                _ => throw new UnsupportedEsmDataException($"{subject}: a {condition.GetType().Name} condition has no comparison value the database can store."),
            };

            var (firstType, secondType, _) = Condition.GetParameterTypes(data.Function);
            return new ConditionRow(
                (int)data.Function, (int)condition.CompareOperator, condition.Flags.HasFlag(Condition.Flag.OR), (int)(condition.Flags & ~Condition.Flag.OR), value, global,
                (int)data.RunOnType, LinkKey.Text(data.Reference),
                data.ParameterOneNumber, FormParameter(firstType, data.ParameterOneRecord), data.ParameterOneString,
                data.ParameterTwoNumber, FormParameter(secondType, data.ParameterTwoRecord), data.ParameterTwoString,
                data.Unknown3);
        }

        /// <summary>
        /// A parameter is a record link only when the function's parameter type says so. Mutagen reads the same four bytes into the link
        /// of every parameter, so for a number (a stage, a packed event member) the link names no record and is not stored.
        /// </summary>
        private static string? FormParameter(Condition.ParameterType type, IFormLinkGetter<IFallout4MajorRecordGetter> link) =>
            NamesARecord(type) ? LinkKey.Text(link) : null;

        /// <summary>
        /// Mutagen files the actor value and the equipment type under numbers, as the older games store them as enum indices. Fallout 4
        /// stores both as the form id of an AVIF and an EQUP record (xEdit's Fallout 4 definitions: wbActorValue and ptEquipType).
        /// </summary>
        private static bool NamesARecord(Condition.ParameterType type) =>
            type.GetCategory() == Condition.ParameterCategory.Form
            || type is Condition.ParameterType.ActorValue or Condition.ParameterType.EquipType;
    }

    /// <summary>
    /// Writes the conditions of one owner into a condition table. The owner is one column (a form key or a row id) or several, for
    /// conditions nested in a record's sub-item (a scene phase, a start scene entry of a scene action).
    /// </summary>
    internal static class ConditionTable
    {
        public static Task InsertAsync(SqliteConnection conn, SqliteTransaction transaction, string table, string ownerColumn,
            object ownerKey, IReadOnlyList<IConditionGetter>? conditions, string subject) =>
            InsertAsync(conn, transaction, table, [(ownerColumn, ownerKey)], conditions, subject);

        public static Task InsertAsync(SqliteConnection conn, SqliteTransaction transaction, string table,
            IReadOnlyList<(string Column, object Key)> owner, IReadOnlyList<IConditionGetter>? conditions, string subject)
        {
            var rows = (conditions ?? [])
                .Select((condition, ord) =>
                {
                    var parameters = new DynamicParameters(ConditionMapper.Map(condition, $"{subject} condition {ord}") with { Ord = ord });
                    for (int position = 0; position < owner.Count; position++)
                        parameters.Add($"Owner{position}", owner[position].Key);
                    return parameters;
                })
                .ToList();
            string ownerColumns = string.Join(", ", owner.Select(part => part.Column));
            string ownerValues = string.Join(", ", owner.Select((_, position) => $"@Owner{position}"));
            return conn.ExecuteAsync(
                $@"INSERT OR REPLACE INTO {table}
                    ({ownerColumns}, ord, function, compare_op, or_flag, flags, compare_value, compare_global, run_on, reference,
                     param1_num, param1_record, param1_string, param2_num, param2_record, param2_string, param3)
                  VALUES ({ownerValues}, @Ord, @Function, @CompareOperator, @OrFlag, @Flags, @CompareValue, @CompareGlobal, @RunOn, @Reference,
                          @Param1Number, @Param1Record, @Param1String, @Param2Number, @Param2Record, @Param2String, @Param3)",
                rows, transaction);
        }
    }
}
