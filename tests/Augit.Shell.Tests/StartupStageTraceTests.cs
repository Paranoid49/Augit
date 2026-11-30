using System.Text.Json;

namespace Augit.Shell.Tests;

[TestClass]
public sealed class StartupStageTraceTests
{
    [TestMethod]
    public async Task 关闭诊断不记录也不创建输出()
    {
        StartupStageTrace trace = new(null);
        trace.Record("main-entry");
        Assert.HasCount(0, trace.Snapshot());
        await trace.ExportAsync();
    }

    [TestMethod]
    public async Task 有效诊断限制容量并只导出一次有序快照()
    {
        string directory = Path.Combine(Path.GetTempPath(), "Augit-startup-trace-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(directory);
        try
        {
            StartupStageTrace trace = new(directory);
            for (int i = 0; i < 50; i++) trace.Record("stage");
            Assert.HasCount(32, trace.Snapshot());
            await trace.ExportAsync();
            trace.Record("late");
            await trace.ExportAsync();
            string[] files = Directory.GetFiles(directory);
            Assert.HasCount(1, files);
            using JsonDocument data = JsonDocument.Parse(await File.ReadAllTextAsync(files[0]));
            Assert.AreEqual(Environment.ProcessId, data.RootElement.GetProperty("processId").GetInt32());
            long origin = data.RootElement.GetProperty("originTimestamp").GetInt64();
            foreach (var sample in data.RootElement.GetProperty("samples").EnumerateArray())
            {
                long timestamp = sample.GetProperty("Timestamp").GetInt64();
                Assert.IsGreaterThanOrEqualTo(origin, timestamp);
                origin = timestamp;
            }
        }
        finally { Directory.Delete(directory, true); }
    }
}
