#if OPENBLADE_NATIVE_PACKAGE_TESTS
using System.Text;
using OpenBlade.Deployment.Tests;
using OpenBlade.NativeCustody;

namespace OpenBlade.Setup.Tests;

// What every run of Setup does in every state of damaged records. The cells say
// how the run ends, the start type of the Service, where the records are, and
// whether the request is still there.
public sealed class SetupRecordsAsideMatrixTests
{
    // refused: with the text about the records. moved, refused: the run moved
    // them, and what stopped it later is only a part of its text.
    private const string Expected = """
        no request
          install      refused | auto     | store
          repair       refused | auto     | store
          update       refused | auto     | store
          uninstall    done    | gone     | store
          remove all   done    | gone     | store, settings removed
          move         asks    | disabled | store, asked
          move, silent no one  | auto     | store
        request
          install      refused | disabled | store, asked
          repair       refused | disabled | store, asked
          update       refused | disabled | store, asked
          uninstall    done    | gone     | store
          remove all   done    | gone     | store, settings removed
          move         asks    | disabled | store, asked
          move, silent no one  | disabled | store, asked
        request after a restart
          install      refused | disabled | store, asked
          repair       refused | disabled | store, asked
          update       refused | disabled | store, asked
          uninstall    done    | gone     | store
          remove all   done    | gone     | store, settings removed
          move         moved   | disabled | kept
          move, silent no one  | disabled | store, asked
        begun
          install      moved, then went on | disabled | kept
          repair       moved, then went on | disabled | kept
          update       moved, then went on | disabled | kept
          uninstall    done    | gone     | kept
          remove all   done    | gone     | kept
          move         moved   | disabled | kept
          move, silent no one  | disabled | both, asked
        done
          install      went on | disabled | kept
          repair       went on | disabled | kept
          update       went on | disabled | kept
          uninstall    done    | gone     | kept
          remove all   done    | gone     | kept
          move         moved   | disabled | kept
          move, silent no one  | disabled | kept
        done, damaged note
          install      refused | disabled | kept
          repair       refused | disabled | kept
          update       refused | disabled | kept
          uninstall    done    | gone     | kept
          remove all   done    | gone     | kept
          move         refused | disabled | kept
          move, silent no one  | disabled | kept

        """;

    private static readonly string[] Commands = ["install", "repair", "update", "uninstall", "remove all", "move", "move, silent"];

    [Fact]
    public async Task EveryRunInEveryState()
    {
        var table = new StringBuilder();
        foreach (string state in (string[])["no request", "request", "request after a restart", "begun", "done", "done, damaged note"])
        {
            table.AppendLine(state);
            foreach (string command in Commands) { table.AppendLine($"  {command,-12} {await CellAsync(state, command, "moved owner")}"); }
        }
        Assert.True(Expected.ReplaceLineEndings() == table.ToString(), table.ToString());
    }

    // Every entry of the store is where a move can stop.
    [Theory]
    [InlineData("wrote set-aside.bin", "store, asked")]
    [InlineData("moved root.bin", "both, asked")]
    [InlineData("moved writer.lock", "kept, asked")]
    public async Task ABegunMoveIsFinishedFromEveryEntry(string step, string before)
    {
        Assert.EndsWith(before, await CellAsync("begun", "move, silent", step), StringComparison.Ordinal);
        foreach (string command in Commands[..^1]) { Assert.EndsWith("| kept", await CellAsync("begun", command, step), StringComparison.Ordinal); }
    }

    private static async Task<string> CellAsync(string state, string command, string crash)
    {
        using var computer = new RecordsAsideComputer();
        if (state != "no request")
        {
            Assert.Equal(SetupRecordsAside.RestartNeeded, await computer.RunAsync());
            if (state != "request") { computer.Restart(); }
        }
        if (state == "begun")
        {
            computer.CrashAfter = crash;
            await Assert.ThrowsAsync<RecordsAsideComputer.Crash>(() => computer.RunAsync());
            computer.Restart();
        }
        if (state.StartsWith("done", StringComparison.Ordinal)) { Assert.Equal(0, await computer.RunAsync()); }
        if (state == "done, damaged note") { File.WriteAllBytes(Path.Combine(RecordsAsideComputer.Store, NativeSetAsideNote.DoneFileName), [1]); }

        computer.BundleVersion = command switch { "install" => null, "update" => "0.79.0", _ => computer.OwnVersion };
        computer.CanAsk = command != "move, silent";
        string[] arguments = command switch
        {
            "uninstall" => ["uninstall", .. RecordsAsideComputer.Bundle],
            "remove all" => ["uninstall", .. RecordsAsideComputer.Bundle, "--purge"],
            "install" or "repair" or "update" => ["install", .. RecordsAsideComputer.Bundle],
            _ => ["set-records-aside"],
        };
        string end;
        try
        {
            end = await computer.RunAsync(arguments) switch
            {
                0 => command == "move" ? "moved" : "done",
                SetupRecordsAside.RestartNeeded => "asks",
                SetupRecordsAside.AnswerNeeded => "no one",
                var code => $"ended with {code}",
            };
        }
        catch (RecordsAsideComputer.FirstChange) { end = "went on"; }
        catch (SetupNativeRecordsRefusedException refused) { end = refused.InnerException is RecordsAsideComputer.FirstChange ? "moved, then went on" : "refused"; }
        catch (SetupRecordsAsideException) { end = "refused"; }

        // A silent run changes nothing.
        if (command == "move, silent") { Assert.Empty(computer.Steps); }
        string service = computer.Command is null ? "gone" : computer.StartType switch { 2 => "auto", 4 => "disabled", var other => $"{other}" };
        return $"{end,-7} | {service,-8} | {Where(computer)}{(File.Exists(RecordsAsideComputer.RequestPath) ? ", asked" : "")}";
    }

    // Nothing is ever lost, except that "remove all" removes OpenBlade's own
    // folder while nothing in it was asked to be kept.
    private static string Where(RecordsAsideComputer computer)
    {
        var records = computer.ReadRecords();
        bool settings = Directory.Exists(PrivateMachineData.Anchor), kept = computer.KeptFolders.Length == 1, store = File.Exists(Path.Combine(RecordsAsideComputer.Store, "writer.lock"));
        if (settings || kept) { Assert.Equal(computer.Records, records); }
        else { Assert.Equal(computer.Records.Where(record => File.Exists(Path.Combine(RecordsAsideComputer.Store, record.Key))), records); }
        bool any = kept && Directory.EnumerateFileSystemEntries(computer.KeptFolders[0]).Any();
        return (store, any) switch { (true, true) => "both", (true, false) => settings ? "store" : "store, settings removed", (false, true) => "kept", _ => "nowhere" };
    }
}
#endif
