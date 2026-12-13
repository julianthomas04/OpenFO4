namespace AssetConverter.Pipeline
{
    /// <summary>
    /// The dev subcommand <c>physics-cache-only</c>: installs the built game into an existing install and bakes the physics cache with it, as the
    /// install's own stages do. The ownership marker is not touched: only <see cref="IPipelineStages.InstallGame"/> and
    /// <see cref="IPipelineStages.BakePhysicsCache"/> run, and neither records an asset group.
    /// </summary>
    internal static class PhysicsCacheCommand
    {
        public const string Name = "physics-cache-only";

        public static string Usage =>
            $"Usage: {Name} [{LaunchArguments.InstallDirectoryFlag} <folder>] [{LaunchArguments.GameDirectoryFlag} <folder>]";

        /// <summary>A built engine is always required, whatever <see cref="GameFiles.Required"/> says: the install stage alone would only warn about a checkout without one, and this command has nothing else to do.</summary>
        /// <param name="game">The game files the checkout has built.</param>
        /// <returns>The exit code of the command; the error is written to <paramref name="error"/>.</returns>
        public static int Run(IPipelineStages stages, GameFiles game, TextWriter error)
        {
            try
            {
                if (!game.HasExecutable)
                    throw new FileNotFoundException($"There is no built {GameFiles.ExecutableName} to install; build the engine first.");
                stages.InstallGame(game);
                stages.BakePhysicsCache();
                return InstallSession.ExitSucceeded;
            }
            catch (Exception ex) when (ex is IOException or InvalidOperationException)
            {
                error.WriteLine($"ERROR: {ex.Message}");
                return InstallSession.ExitFailed;
            }
        }
    }
}
