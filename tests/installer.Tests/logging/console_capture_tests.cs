using AssetConverter.Logging;
using InstallerTests.Support;
using Xunit;

namespace InstallerTests.Logging
{
    /// <summary>Replaces the process-wide console fallback of <see cref="FlowConsole"/>, so these tests never run in parallel with each other.</summary>
    [Collection("Console redirection")]
    public class ConsoleCaptureTests
    {
        [Fact]
        public void ConsoleOutputAndErrorReachTheSinkAndTheOriginalWritersThenTheOriginalsAreRestored()
        {
            var originalOut = FlowConsole.Process.Get(StandardStream.Output);
            var originalError = FlowConsole.Process.Get(StandardStream.Error);
            var fakeOut = new SharedStringWriter();
            var fakeError = new SharedStringWriter();
            FlowConsole.Process.Set(StandardStream.Output, fakeOut);
            FlowConsole.Process.Set(StandardStream.Error, fakeError);
            var buffer = new LogBuffer(100);
            try
            {
                using (ConsoleCapture.Start(buffer, FlowConsole.Process))
                {
                    Console.WriteLine("hello from out");
                    Console.Error.WriteLine("hello from error");
                    Console.Write("unterminated");
                }

                var lines = buffer.ReadAfter(0).Lines;
                Assert.Contains(lines, l => l.Text == "hello from out" && !l.IsError);
                Assert.Contains(lines, l => l.Text == "hello from error" && l.IsError);
                Assert.Contains(lines, l => l.Text.StartsWith("unterminated", StringComparison.Ordinal));
                Assert.Contains("hello from out", fakeOut.Text, StringComparison.Ordinal);
                Assert.Contains("hello from error", fakeError.Text, StringComparison.Ordinal);

                Console.WriteLine("after capture");
                Assert.DoesNotContain(buffer.ReadAfter(0).Lines, l => l.Text == "after capture");
                Assert.Contains("after capture", fakeOut.Text, StringComparison.Ordinal);
            }
            finally
            {
                FlowConsole.Process.Set(StandardStream.Output, originalOut);
                FlowConsole.Process.Set(StandardStream.Error, originalError);
            }
        }

        [Fact]
        public void DisposingTwiceIsHarmless()
        {
            var originalOut = FlowConsole.Process.Get(StandardStream.Output);
            var originalError = FlowConsole.Process.Get(StandardStream.Error);
            try
            {
                var capture = ConsoleCapture.Start(new LogBuffer(10), FlowConsole.Process);
                capture.Dispose();
                capture.Dispose();

                Assert.Same(originalOut, FlowConsole.Process.Get(StandardStream.Output));
                Assert.Same(originalError, FlowConsole.Process.Get(StandardStream.Error));
            }
            finally
            {
                FlowConsole.Process.Set(StandardStream.Output, originalOut);
                FlowConsole.Process.Set(StandardStream.Error, originalError);
            }
        }
    }
}
