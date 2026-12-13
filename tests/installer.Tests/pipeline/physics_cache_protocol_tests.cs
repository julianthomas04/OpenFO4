using AssetConverter.Pipeline;
using Xunit;

namespace InstallerTests.Pipeline
{
    /// <summary>The lines the engine's <c>--bake-physics-cache</c> prints, as the installer reads them.</summary>
    public sealed class PhysicsCacheProtocolTests
    {
        [Theory]
        [InlineData("physics-cache: total 289", 289)]
        [InlineData("physics-cache: total 0", 0)]
        [InlineData("  physics-cache: total 12\r", 12)]
        public void ATotalLineGivesTheUnitsOfWork(string line, long units)
        {
            Assert.Equal(new PhysicsCacheMessage.Total(units), PhysicsCacheProtocol.Parse(line));
        }

        [Theory]
        [InlineData("physics-cache: progress 0", 0)]
        [InlineData("physics-cache: progress 17", 17)]
        [InlineData("physics-cache: progress 9223372036854775807", long.MaxValue)]
        public void AProgressLineGivesTheCompletedUnits(string line, long completed)
        {
            Assert.Equal(new PhysicsCacheMessage.Progress(completed), PhysicsCacheProtocol.Parse(line));
        }

        [Fact]
        public void TheUpToDateLineIsRecognised()
        {
            Assert.Equal(new PhysicsCacheMessage.UpToDate(), PhysicsCacheProtocol.Parse("physics-cache: up to date"));
        }

        [Fact]
        public void ADoneLineGivesTheCountsTheSizeAndTheSeconds()
        {
            var message = PhysicsCacheProtocol.Parse("physics-cache: done built=120 reused=4 bytes=73400320 secs=41.5");

            Assert.Equal(new PhysicsCacheMessage.Done(Built: 120, Reused: 4, Bytes: 73_400_320, Seconds: 41.5), message);
        }

        [Fact]
        public void ADoneLineMayListItsFieldsInAnyOrder()
        {
            var message = PhysicsCacheProtocol.Parse("physics-cache: done secs=2 bytes=10 reused=1 built=0");

            Assert.Equal(new PhysicsCacheMessage.Done(Built: 0, Reused: 1, Bytes: 10, Seconds: 2), message);
        }

        [Theory]
        [InlineData("")]
        [InlineData("   ")]
        [InlineData("Loading collision manifest")]
        [InlineData("physics-cache:")]
        [InlineData("physics-cache: total")]
        [InlineData("physics-cache: total5")]
        [InlineData("physics-cache: total many")]
        [InlineData("physics-cache: total -3")]
        [InlineData("physics-cache: total 1.5")]
        [InlineData("physics-cache: total 99999999999999999999999")]
        [InlineData("physics-cache: progress")]
        [InlineData("physics-cache: progress x")]
        [InlineData("physics-cache: up to date soon")]
        [InlineData("physics-cache: done")]
        [InlineData("physics-cache: done built=1 reused=2 bytes=3")]
        [InlineData("physics-cache: done built=a reused=2 bytes=3 secs=4")]
        [InlineData("physics-cache: done built=1 built=1 reused=2 bytes=3 secs=4")]
        [InlineData("physics-cache: done built=1 reused=2 bytes=3 secs=soon")]
        [InlineData("physics-cache: done built=1 reused=2 bytes=3 secs=4 extra")]
        [InlineData("[WARN] physics-cache: total 3")]
        [InlineData("PHYSICS-CACHE: TOTAL 3")]
        public void AnyOtherLineIsNotAMessage(string line)
        {
            Assert.Null(PhysicsCacheProtocol.Parse(line));
        }
    }
}
