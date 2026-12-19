namespace AssetConverter.Abc
{
    /// <summary>
    /// Reads the <c>addFrameScript(frameIndex, method, ...)</c> calls of a timeline class's constructor into the method each one-based
    /// frame runs. Registrations that are conditional, unpaired, repeated or that name no method of the class give a problem instead:
    /// the timeline's frame scripts are then not fixed by the data.
    /// </summary>
    internal static class AbcFrameScriptRegistrations
    {
        public const string Register = "addFrameScript";

        public static (IReadOnlyDictionary<int, string>? Scripts, string? Problem) Read(IReadOnlyList<AbcOwnCall> registrations, IReadOnlySet<string> methods)
        {
            if (registrations.FirstOrDefault(r => !r.Unconditional) is not null)
                return (null, $"{Register} is called conditionally");
            if (registrations.FirstOrDefault(r => r.Arguments.Count % 2 != 0) is { } unpaired)
                return (null, $"{Register} is called with {unpaired.Arguments.Count} arguments, which pair no frame with a method");

            var scripts = new SortedDictionary<int, string>();
            foreach (AbcCallArgument[] pair in registrations.SelectMany(r => r.Arguments.Chunk(2)))
            {
                if (ProblemWith(pair[0], pair[1], methods, scripts) is { } problem)
                    return (null, problem);
                scripts.Add(((int)pair[0].Literal!) + 1, pair[1].Description);
            }
            return (scripts, null);
        }

        private static string? ProblemWith(AbcCallArgument frame, AbcCallArgument method, IReadOnlySet<string> methods, SortedDictionary<int, string> scripts)
        {
            if (frame.Literal is not int index || index < 0)
                return $"{Register} names the frame '{frame.Description}', which is not a frame index";
            if (!methods.Contains(method.Description))
                return $"{Register} names '{method.Description}' for frame {index + 1}, which is not a method of the class";
            return scripts.ContainsKey(index + 1) ? $"{Register} registers frame {index + 1} twice" : null;
        }
    }
}
