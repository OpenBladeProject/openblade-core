using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Runtime.Remoting.Messaging;
using System.Runtime.Remoting.Proxies;
using System.Text;
using System.Windows;
using WixToolset.BootstrapperApplicationApi;
using Xunit;

namespace OpenBlade.Installer.UI.Tests;

// The button that moves damaged records: when it is there, what Burn runs for
// it and what the pages say. No bundle runs. The engine only records its calls.
public sealed class InstallerRecordsStepTests
{
    private static readonly string[] Packages = ["OpenBladeVcRuntime", "OpenBladeDotNetRuntime", "OpenBladeSetup", InstallerRecordsStep.Package];

    internal static string Wire(InstallerSetupProgressCode code, string argument) =>
        $"v1|{code}|{Convert.ToBase64String(Encoding.UTF8.GetBytes(argument))}";

    [Theory]
    [InlineData("NotAsked", true)]
    [InlineData("WaitsForRestart", true)]
    [InlineData("Restarted", true)]
    [InlineData("restarted", false)]
    [InlineData("1", false)]
    [InlineData("Restarted, NotAsked", false)]
    [InlineData("Anything", false)]
    [InlineData("", false)]
    public void OnlyAKnownStateIsReadFromSetup(string state, bool known) =>
        Assert.Equal(known, InstallerSetupProgress.TryParse(Wire(InstallerSetupProgressCode.RecordsDamaged, state), out _));

    [Theory]
    [InlineData(null, false, Display.Full, false)]
    [InlineData("NotAsked", false, Display.Full, true)]
    [InlineData("Restarted", false, Display.Full, true)]
    [InlineData("NotAsked", true, Display.Full, false)]
    [InlineData("NotAsked", false, Display.Passive, false)]
    [InlineData("NotAsked", false, Display.None, false)]
    public void TheStepStartsOnlyFromAPageThatOffersIt(string? state, bool applying, Display display, bool starts) =>
        Assert.Equal(starts, InstallerRecordsStep.CanStart(
            InstallerRecordsStep.TryReadState(state, out InstallerRecordsState known) ? known : null, applying, display));

    [Theory]
    [InlineData(0, false, "Moved")]
    [InlineData(3010, true, "RestartNeeded")]
    [InlineData(unchecked((int)0x800704C7), false, "Cancelled")]
    [InlineData(unchecked((int)0x80070001), false, "Failed")]
    [InlineData(unchecked((int)0x80070001), true, "Failed")]
    public void TheOutcomeComesFromSetupsExitCode(int status, bool restart, string expected) =>
        Assert.Equal(expected, InstallerRecordsStep.SelectOutcome(status, restart).ToString());

    [Fact]
    public void TheButtonRunsOnlyTheStepAndTheNextActionDoesNotRunIt()
    {
        var engine = new RecordingEngine();
        OpenBladeBootstrapperApplication application = engine.CreateApplication();
        try
        {
            application.MoveDamagedRecords();
            Assert.Empty(engine.Plans);

            engine.Report(application, Wire(InstallerSetupProgressCode.RecordsDamaged, "Restarted"));
            application.MoveDamagedRecords();
            Assert.Equal([LaunchAction.Install], engine.Plans);
            Assert.Equal(1L, engine.Numbers[InstallerRecordsStep.RunVariable]);
            Assert.Equal([RequestState.None, RequestState.None, RequestState.None, RequestState.Present], Packages.Select(package => engine.PlanPackage(application, package)));
            Assert.Equal((RequestState.None, RelatedBundlePlanType.None), engine.PlanRelatedBundle(application));
            engine.Report(application, Wire(InstallerSetupProgressCode.RecordsMoved, @"C:\kept"));
            Assert.Equal(@"C:\kept", RecordingEngine.Get(application, "recordsFolder"));

            // Another action clears the state and leaves Burn's own choices.
            RecordingEngine.Set(application, "dotNetDesktopRuntimeSufficient", true);
            application.StartAction(LaunchAction.Repair, purgeProfiles: false);
            Assert.Equal([LaunchAction.Install, LaunchAction.Repair], engine.Plans);
            Assert.Equal(0L, engine.Numbers[InstallerRecordsStep.RunVariable]);
            Assert.All(Packages, package => Assert.Equal(RequestState.Present, engine.PlanPackage(application, package)));
            Assert.Equal((RequestState.Absent, RelatedBundlePlanType.Upgrade), engine.PlanRelatedBundle(application));
            application.MoveDamagedRecords();
            Assert.Equal(2, engine.Plans.Count);
        }
        finally { application.Close(); }
    }

    // The question of the step has its own way to cancel.
    [Fact]
    public void WhileTheStepRunsTheWindowStaysAndNothingIsCancelled()
    {
        var engine = new RecordingEngine();
        OpenBladeBootstrapperApplication application = engine.CreateApplication();
        try
        {
            engine.Report(application, Wire(InstallerSetupProgressCode.RecordsDamaged, "NotAsked"));
            application.MoveDamagedRecords();
            RecordingEngine.Set(application, "applying", true);
            Assert.False(application.CanClose());
            Assert.Equal(false, RecordingEngine.Get(application, "cancellationRequested"));
        }
        finally
        {
            RecordingEngine.Set(application, "applying", false);
            application.Close();
        }
    }

    [Theory]
    [InlineData("en-US")]
    [InlineData("ru-RU")]
    [InlineData("zh-CN")]
    [InlineData("qps-ploc")]
    public void TheFailurePageOffersTheStepOnlyWhenSetupDoes(string culture) =>
        InstallerWindowTests.RunWithUiCulture(culture, () =>
        {
            var window = new InstallerWindow(new OpenBladeBootstrapperApplication(), "1.2.3");
            window.ShowFailure("Expected", "setup.log", offerMoveRecords: true);
            Assert.Equal(Visibility.Visible, window.MoveRecordsButton.Visibility);
            InstallerWindowTests.AssertUniqueAccessKeys(window.MoveRecordsButton, window.OpenLogButton, window.FailureCloseButton);
            window.ShowFailure("Expected", "setup.log");
            Assert.Equal(Visibility.Collapsed, window.MoveRecordsButton.Visibility);
            window.ShowProgress(LaunchAction.Install, moveRecords: true);
            Assert.Equal(Visibility.Collapsed, window.ProgressCancelButton.Visibility);
            window.ShowProgress(LaunchAction.Install);
            Assert.Equal(Visibility.Visible, window.ProgressCancelButton.Visibility);
        });

    [Fact]
    public void SetupsTextIsTheWholeNextStep()
    {
        Assert.True(InstallerSetupProgress.TryParse(InstallerFailureTests.Wire("ReadInstallState", "", "OpenBlade is off."), out InstallerSetupProgress? progress));
        Assert.Equal("OpenBlade is off.\n\nError code: 0x80070001",
            OpenBladeBootstrapperApplication.DescribeFailure(unchecked((int)0x80070001), progress!.Failure, null, null, false, InstallerRecordsState.WaitsForRestart));
    }

    [Fact]
    public void TheEndPageSaysWhereTheRecordsAreAndWhatComesNext() =>
        InstallerWindowTests.RunWithUiCulture("en-US", () =>
        {
            var window = new InstallerWindow(new OpenBladeBootstrapperApplication(), "1.2.3");
            window.ShowRecordsOutcome(InstallerRecordsOutcome.Moved, @"C:\kept");
            Assert.Equal("The damaged records are now in this folder: C:\\kept\n\nNothing was deleted. OpenBlade is still off. To turn it on, run this installer again.", window.SuccessMessage.Text);
            window.ShowRecordsOutcome(InstallerRecordsOutcome.RestartNeeded, null);
            Assert.Equal("Restart needed", window.SuccessHeading.Text);
            Assert.Contains("Use Restart, not Shut down. Then run this installer again.", window.SuccessMessage.Text, StringComparison.Ordinal);
            window.ShowRecordsOutcome(InstallerRecordsOutcome.Cancelled, null);
            Assert.Equal("Damaged records not moved", window.SuccessHeading.Text);
            Assert.Equal(Visibility.Collapsed, window.LaunchButton.Visibility);
        });

    private sealed class RecordingEngine : RealProxy
    {
        private const BindingFlags Members = BindingFlags.Instance | BindingFlags.NonPublic | BindingFlags.Public | BindingFlags.FlattenHierarchy;

        internal RecordingEngine() : base(typeof(IEngine)) { }

        internal List<LaunchAction> Plans { get; } = [];
        internal Dictionary<string, long> Numbers { get; } = [];

        internal OpenBladeBootstrapperApplication CreateApplication()
        {
            var application = new OpenBladeBootstrapperApplication();
            typeof(BootstrapperApplication).GetField("engine", Members)!.SetValue(application, GetTransparentProxy());
            Set(application, "command", new Command().GetTransparentProxy());
            return application;
        }

        internal static void Set(object target, string field, object value) => target.GetType().GetField(field, Members)!.SetValue(target, value);
        internal static object? Get(object target, string field) => target.GetType().GetField(field, Members)!.GetValue(target);

        internal void Report(OpenBladeBootstrapperApplication application, string wire)
        {
            Assert.True(InstallerSetupProgress.TryParse(wire, out InstallerSetupProgress? progress));
            Invoke(application, "AddPipeDetail", progress!);
        }

        internal RequestState PlanPackage(OpenBladeBootstrapperApplication application, string package)
        {
            var e = Create<PlanPackageBeginEventArgs>(package);
            Invoke(application, "OnPlanPackageBegin", null, e);
            return e.State;
        }

        internal (RequestState, RelatedBundlePlanType) PlanRelatedBundle(OpenBladeBootstrapperApplication application)
        {
            var bundle = Create<PlanRelatedBundleEventArgs>("{RELATED}");
            var type = Create<PlanRelatedBundleTypeEventArgs>("{RELATED}");
            Invoke(application, "OnPlanRelatedBundle", null, bundle);
            Invoke(application, "OnPlanRelatedBundleType", null, type);
            return (bundle.State, type.Type);
        }

        // Burn recommends to install every package and to replace the bundle.
        private static T Create<T>(string id)
        {
            ConstructorInfo constructor = typeof(T).GetConstructors(Members).Single();
            object?[] values = [.. constructor.GetParameters().Select(parameter =>
                parameter.ParameterType == typeof(string) ? id
                : parameter.ParameterType == typeof(RequestState) ? typeof(T) == typeof(PlanRelatedBundleEventArgs) ? RequestState.Absent : RequestState.Present
                : parameter.ParameterType == typeof(RelatedBundlePlanType) ? RelatedBundlePlanType.Upgrade
                : Activator.CreateInstance(parameter.ParameterType))];
            return (T)constructor.Invoke(values);
        }

        private static void Invoke(object target, string method, params object?[] arguments) =>
            typeof(OpenBladeBootstrapperApplication).GetMethods(Members | BindingFlags.DeclaredOnly)
                .Single(candidate => candidate.Name == method && candidate.GetParameters().Length == arguments.Length)
                .Invoke(target, arguments);

        public override IMessage Invoke(IMessage message)
        {
            var call = (IMethodCallMessage)message;
            object? result = null;
            switch (call.MethodName)
            {
                case nameof(IEngine.Plan): Plans.Add((LaunchAction)call.Args[0]); break;
                case nameof(IEngine.SetVariableNumeric): Numbers[(string)call.Args[0]] = (long)call.Args[1]; break;
                case nameof(IEngine.ContainsVariable): result = true; break;
                case nameof(IEngine.GetVariableString):
                case nameof(IEngine.FormatString): result = "01234567-89ab-cdef-0123-456789abcdef"; break;
            }
            return new ReturnMessage(result, null, 0, call.LogicalCallContext, call);
        }
    }

    // The bundle was started by a double-click.
    private sealed class Command : RealProxy
    {
        internal Command() : base(typeof(IBootstrapperCommand)) { }
        public override IMessage Invoke(IMessage message)
        {
            var call = (IMethodCallMessage)message;
            Type result = ((MethodInfo)call.MethodBase).ReturnType;
            return new ReturnMessage(call.MethodName == "get_Display" ? Display.Full : call.MethodName == "get_Relation" ? RelationType.None
                : result.IsValueType && result != typeof(void) ? Activator.CreateInstance(result) : null, null, 0, call.LogicalCallContext, call);
        }
    }
}
