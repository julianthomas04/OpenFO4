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

        // Tests outside the collection write to the console without redirecting it, and that lands in whatever the fallback is, so
        // every claim here is about unique lines being present or absent, never about the whole content.
        private static string Unique(string name) => $"{name} {Guid.NewGuid():N}";

        private static string[] Texts(LogBuffer buffer) => buffer.ReadAfter(0).Lines.Select(l => l.Text).ToArray();

        [Fact]
        public void AWriteOutsideAnyRedirectGoesToTheWriterTheBindingReplaced()
        {
            var probe = new SharedStringWriter();
            FlowConsole.Process.Set(StandardStream.Output, probe);
            string outside = Unique("outside");

            Console.WriteLine(outside);

            Assert.Contains(Line(outside), probe.Text);
            Assert.Same(probe, FlowConsole.Process.Get(StandardStream.Output));
        }

        [Fact]
        public void AProcessWideCaptureKeepsTheRouterInPlaceAndPassesTheLinesToThePreviousFallback()
        {
            var probe = new SharedStringWriter();
            FlowConsole.Process.Set(StandardStream.Output, probe);
            var consoleOut = Console.Out;
            var buffer = new LogBuffer(1000);
            string captured = Unique("captured");
            string afterCapture = Unique("after capture");

            using (ConsoleCapture.Start(buffer, FlowConsole.Process))
            {
                Console.WriteLine(captured);
                Assert.Same(consoleOut, Console.Out);
            }

            Console.WriteLine(afterCapture);
            Assert.Contains(captured, Texts(buffer));
            Assert.DoesNotContain(afterCapture, Texts(buffer));
            string passedOn = probe.Text;
            Assert.Contains(Line(captured), passedOn);
            Assert.Contains(Line(afterCapture), passedOn);
            Assert.True(passedOn.IndexOf(captured, StringComparison.Ordinal) < passedOn.IndexOf(afterCapture, StringComparison.Ordinal));
            Assert.Same(probe, FlowConsole.Process.Get(StandardStream.Output));
        }

        [Fact]
        public void ARedirectMadeAroundAProcessWideCaptureNeverMakesTheRouterItsOwnFallback()
        {
            var probe = new SharedStringWriter();
            FlowConsole.Process.Set(StandardStream.Output, probe);
            var consoleOut = Console.Out;
            string redirected = Unique("redirected");
            string redirectedAgain = Unique("redirected again");
            string outside = Unique("outside");

            using (ConsoleCapture.Start(new LogBuffer(10), FlowConsole.Process))
            {
                using (FlowConsole.RedirectOut(new StringWriter())) Console.WriteLine(redirected);
            }

            using (FlowConsole.RedirectOut(new StringWriter())) Console.WriteLine(redirectedAgain);
            Console.WriteLine(outside);

            Assert.Same(probe, FlowConsole.Process.Get(StandardStream.Output));
            Assert.Same(consoleOut, Console.Out);
            string reached = probe.Text;
            Assert.Contains(Line(outside), reached);
            Assert.DoesNotContain(redirected, reached);
            Assert.DoesNotContain(redirectedAgain, reached);
        }
    }

    /// <summary>The routers of these tests sit in front of a stand-in for the console, so nothing here touches the real one that parallel tests write to.</summary>
    public sealed class FlowConsoleRouterTests : IDisposable
    {
        private TextWriter _console = new StringWriter();

        public void Dispose() => _console.Dispose();

        private FlowConsole.Router InstalledRouter()
        {
            var router = new FlowConsole.Router(StandardStream.Output, () => _console, writer => _console = TextWriter.Synchronized(writer));
            router.Install();
            return router;
        }

        [Fact]
        public void TheFallbackCannotBeTheRouterOrTheConsoleWrapperAroundIt()
        {
            var router = InstalledRouter();

            Assert.Throws<ArgumentException>(() => router.Fallback = router);
            Assert.Throws<ArgumentException>(() => router.Fallback = _console);
            var other = new StringWriter();
            router.Fallback = other;
            Assert.Same(other, router.Fallback);
        }

        [Fact]
        public void AReplacedConsoleFailsTheNextRedirectNamingTheProblemAndPutsTheRouterBack()
        {
            var router = InstalledRouter();
            var wrapper = _console;
            _console = new StringWriter();

            var ex = Assert.Throws<InvalidOperationException>(() => router.Redirect(new StringWriter()));

            Assert.Contains("Console.Out was replaced", ex.Message, StringComparison.Ordinal);
            Assert.Contains("FlowConsole.Process", ex.Message, StringComparison.Ordinal);
            Assert.NotSame(wrapper, _console);
            router.Redirect(new StringWriter());
        }

        [Fact]
        public void AReplacedConsoleFailsTheNextFallbackChange()
        {
            var router = InstalledRouter();
            _console = new StringWriter();

            Assert.Throws<InvalidOperationException>(() => router.Fallback = new StringWriter());
        }

        [Fact]
        public void AReplacementThatWasUndoneAgainIsStillReportedWhenItWroteThroughTheRouter()
        {
            var router = InstalledRouter();
            var wrapper = _console;
            _console = new StringWriter();
            router.WriteLine("written by the writer that replaced the console");
            _console = wrapper;

            Assert.Throws<InvalidOperationException>(() => router.Redirect(new StringWriter()));
            router.Redirect(new StringWriter());
        }

        [Fact]
        public void AnUndisturbedConsoleNeverFails()
        {
            var router = InstalledRouter();

            router.WriteLine("a line");
            router.Redirect(new StringWriter());
            router.Fallback = new StringWriter();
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
