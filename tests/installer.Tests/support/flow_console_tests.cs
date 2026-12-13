using AssetConverter.Logging;
using Xunit;

namespace InstallerTests.Support
{
    /// <summary>
    /// Deliberately outside the "Console redirection" collection: these tests run next to the others, which is the situation
    /// <see cref="FlowConsole"/> exists for, and every flow here only ever redirects its own execution context.
    /// </summary>
    public sealed class FlowConsoleTests
    {
        private static readonly TimeSpan Patience = TimeSpan.FromSeconds(30);

        private static void Rendezvous(Barrier barrier) => Assert.True(barrier.SignalAndWait(Patience), "the other flow never arrived");

        private static Task InFlow(Action work) => Task.Run(work, TestContext.Current.CancellationToken);

        private static Task InFlow(Func<Task> work) => Task.Run(work, TestContext.Current.CancellationToken);

        private static Task<T> InFlow<T>(Func<T> work) => Task.Run(work, TestContext.Current.CancellationToken);

        private static string Line(string text) => text + Environment.NewLine;

        [Fact]
        public async Task ConcurrentFlowsEachCaptureOnlyTheirOwnOutput()
        {
            using var barrier = new Barrier(2);
            Task<string> Flow(string text) => InFlow(() =>
            {
                var captured = new StringWriter();
                using (FlowConsole.RedirectOut(captured))
                {
                    Rendezvous(barrier);
                    Console.WriteLine(text);
                    Rendezvous(barrier);
                }

                return captured.ToString();
            });

            var first = Flow("from the first flow");
            var second = Flow("from the second flow");

            Assert.Equal(Line("from the first flow"), await first.WithTimeout());
            Assert.Equal(Line("from the second flow"), await second.WithTimeout());
        }

        [Fact]
        public async Task OutputAndErrorAreRedirectedIndependently()
        {
            var output = new StringWriter();
            var error = new StringWriter();

            await InFlow(() =>
            {
                using var redirectOut = FlowConsole.RedirectOut(output);
                using var redirectError = FlowConsole.RedirectError(error);
                Console.WriteLine("to out");
                Console.Error.WriteLine("to error");
            }).WithTimeout();

            Assert.Equal(Line("to out"), output.ToString());
            Assert.Equal(Line("to error"), error.ToString());
        }

        [Fact]
        public async Task AWriteOutsideTheRedirectedFlowDoesNotReachTheCapture()
        {
            var captured = new StringWriter();
            var redirected = new TaskCompletionSource();
            var foreignWritten = new TaskCompletionSource();
            var capturingFlow = InFlow(async () =>
            {
                using var redirect = FlowConsole.RedirectOut(captured);
                redirected.SetResult();
                await foreignWritten.Task;
                Console.WriteLine("own line");
            });

            await redirected.Task.WithTimeout();
            Console.WriteLine("foreign line");
            foreignWritten.SetResult();
            await capturingFlow.WithTimeout();

            Assert.Equal(Line("own line"), captured.ToString());
        }

        [Fact]
        public async Task WorkThatTheRedirectedFlowStartsIsCapturedToo()
        {
            var captured = new StringWriter();

            await InFlow(async () =>
            {
                using var redirect = FlowConsole.RedirectOut(captured);
                await Task.Run(() => Console.WriteLine("from a child task"), TestContext.Current.CancellationToken);
                var thread = new Thread(() => Console.WriteLine("from a child thread"));
                thread.Start();
                thread.Join();
                await Task.Run(() => Parallel.For(0, 1, _ => Console.WriteLine("from a parallel loop")), TestContext.Current.CancellationToken);
            }).WithTimeout();

            Assert.Equal(Line("from a child task") + Line("from a child thread") + Line("from a parallel loop"), captured.ToString());
        }

        [Fact]
        public async Task DisposingARedirectRestoresTheWriterThatWasRedirectedBefore()
        {
            var outer = new StringWriter();
            var inner = new StringWriter();

            await InFlow(() =>
            {
                using var outerRedirect = FlowConsole.RedirectOut(outer);
                Console.WriteLine("1");
                using (FlowConsole.RedirectOut(inner)) Console.WriteLine("2");
                Console.WriteLine("3");
            }).WithTimeout();

            Assert.Equal(Line("1") + Line("3"), outer.ToString());
            Assert.Equal(Line("2"), inner.ToString());
        }

        [Fact]
        public async Task DisposingARedirectTwiceDoesNotUndoALaterRedirect()
        {
            var first = new StringWriter();
            var second = new StringWriter();

            await InFlow(() =>
            {
                var firstRedirect = FlowConsole.RedirectOut(first);
                firstRedirect.Dispose();
                using var secondRedirect = FlowConsole.RedirectOut(second);
                firstRedirect.Dispose();
                Console.WriteLine("kept");
            }).WithTimeout();

            Assert.Equal(Line("kept"), second.ToString());
            Assert.Equal("", first.ToString());
        }

        [Fact]
        public async Task ConsoleCaptureThroughTheBindingSeesOnlyItsOwnFlow()
        {
            using var barrier = new Barrier(2);
            Task<(string[] Own, string Passed)> Flow(string text) => InFlow(() =>
            {
                var passedThrough = new StringWriter();
                var buffer = new LogBuffer(10);
                using (FlowConsole.RedirectOut(passedThrough))
                using (ConsoleCapture.Start(buffer, FlowConsole.Binding))
                {
                    Rendezvous(barrier);
                    Console.WriteLine(text);
                    Rendezvous(barrier);
                }

                return (buffer.ReadAfter(0).Lines.Select(l => l.Text).ToArray(), passedThrough.ToString());
            });

            var first = Flow("first");
            var second = Flow("second");

            Assert.Equal(["first"], (await first.WithTimeout()).Own);
            Assert.Equal(["second"], (await second.WithTimeout()).Own);
        }

        [Fact]
        public async Task ConsoleCaptureThroughTheBindingPassesTheLinesOnAndRestoresTheFlow()
        {
            var passedThrough = new StringWriter();
            var buffer = new LogBuffer(10);

            await InFlow(() =>
            {
                using var redirect = FlowConsole.RedirectOut(passedThrough);
                using (ConsoleCapture.Start(buffer, FlowConsole.Binding)) Console.WriteLine("captured");
                Console.WriteLine("after capture");
            }).WithTimeout();

            Assert.Equal(["captured"], buffer.ReadAfter(0).Lines.Select(l => l.Text));
            Assert.Equal(Line("captured") + Line("after capture"), passedThrough.ToString());
        }
    }

    /// <summary>
    /// The fallback is replaced process-wide, which every other test sees at once, so these tests share the collection of the other tests that do:
    /// two of them replacing it at the same time would restore each other's writers.
    /// </summary>
    [Collection("Console redirection")]
    public sealed class FlowConsoleProcessBindingTests : IDisposable
    {
        private readonly TextWriter _originalOut = FlowConsole.Process.Get(StandardStream.Output);
        private readonly TextWriter _originalError = FlowConsole.Process.Get(StandardStream.Error);

        public void Dispose()
        {
            FlowConsole.Process.Set(StandardStream.Output, _originalOut);
            FlowConsole.Process.Set(StandardStream.Error, _originalError);
        }

        private static string Line(string text) => text + Environment.NewLine;

        [Fact]
        public void AWriteOutsideAnyRedirectGoesToTheWriterTheBindingReplaced()
        {
            var probe = new StringWriter();
            FlowConsole.Process.Set(StandardStream.Output, probe);

            Console.WriteLine("outside");

            Assert.Equal(Line("outside"), probe.ToString());
            Assert.Same(probe, FlowConsole.Process.Get(StandardStream.Output));
        }

        [Fact]
        public void AProcessWideCaptureKeepsTheRouterInPlaceAndPassesTheLinesToThePreviousFallback()
        {
            var probe = new StringWriter();
            FlowConsole.Process.Set(StandardStream.Output, probe);
            var consoleOut = Console.Out;
            var buffer = new LogBuffer(10);

            using (ConsoleCapture.Start(buffer, FlowConsole.Process))
            {
                Console.WriteLine("captured");
                Assert.Same(consoleOut, Console.Out);
            }

            Console.WriteLine("after capture");
            Assert.Equal(["captured"], buffer.ReadAfter(0).Lines.Select(l => l.Text));
            Assert.Equal(Line("captured") + Line("after capture"), probe.ToString());
            Assert.Same(probe, FlowConsole.Process.Get(StandardStream.Output));
        }

        [Fact]
        public void ARedirectMadeAroundAProcessWideCaptureNeverMakesTheRouterItsOwnFallback()
        {
            var probe = new StringWriter();
            FlowConsole.Process.Set(StandardStream.Output, probe);
            var consoleOut = Console.Out;

            using (ConsoleCapture.Start(new LogBuffer(10), FlowConsole.Process))
            {
                using (FlowConsole.RedirectOut(new StringWriter())) Console.WriteLine("redirected");
            }

            using (FlowConsole.RedirectOut(new StringWriter())) Console.WriteLine("redirected again");
            Console.WriteLine("outside");

            Assert.Same(probe, FlowConsole.Process.Get(StandardStream.Output));
            Assert.Same(consoleOut, Console.Out);
            Assert.Equal(Line("outside"), probe.ToString());
        }
    }

    /// <summary>The conversion of every console test depends on this: a redirect made in the constructor must be the one in force in the test method and in Dispose.</summary>
    public sealed class FlowConsoleTestLifecycleTests : IDisposable
    {
        private readonly StringWriter _captured = new();
        private readonly IDisposable _redirect;

        public FlowConsoleTestLifecycleTests() => _redirect = FlowConsole.RedirectOut(_captured);

        public void Dispose() => _redirect.Dispose();

        [Fact]
        public void ARedirectMadeInTheConstructorIsInForceInTheTestMethod()
        {
            Console.WriteLine("in the test method");

            Assert.Equal("in the test method" + Environment.NewLine, _captured.ToString());
        }
    }
}
