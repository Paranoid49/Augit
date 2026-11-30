using System.Diagnostics;
using System.Text.Json;

namespace Augit.Shell;

// 默认关闭；只记录阶段名与单调时钟，诊断不参与窗口显示和启动成功判定。
internal sealed class StartupStageTrace
{
    internal sealed record Sample(string Stage, long Timestamp);
    private readonly List<Sample> _samples = [];
    private readonly long _origin = Stopwatch.GetTimestamp();
    private readonly string? _directory;
    private bool _exported;

    internal StartupStageTrace(string? directory)
    {
        if (!string.IsNullOrEmpty(directory) && Path.IsPathFullyQualified(directory) && Directory.Exists(directory))
            _directory = directory;
    }

    internal static StartupStageTrace Current { get; } = new(Environment.GetEnvironmentVariable("AUGIT_STARTUP_TRACE_DIRECTORY"));

    internal void Record(string stage)
    {
        if (_directory is not null && !_exported && _samples.Count < 32)
            _samples.Add(new(stage, Stopwatch.GetTimestamp()));
    }

    internal Sample[] Snapshot() => _samples.ToArray();

    internal async Task ExportAsync()
    {
        if (_directory is null || _exported) return;
        _exported = true;
        Sample[] samples = Snapshot();
        string file = Path.Combine(_directory, $"startup-{Environment.ProcessId}-{Guid.NewGuid():N}.json");
        try
        {
            await using FileStream stream = new(file, FileMode.CreateNew, FileAccess.Write, FileShare.Read, 4096, useAsync: true);
            await JsonSerializer.SerializeAsync(stream, new
            {
                processId = Environment.ProcessId,
                originTimestamp = _origin,
                frequency = Stopwatch.Frequency,
                samples,
                limitation = "Main之前的运行时加载不在单调时钟范围内；内容就绪不等于桌面像素首帧。"
            });
        }
        catch (Exception exception) when (exception is IOException or UnauthorizedAccessException or ArgumentException or NotSupportedException)
        {
            // 诊断写入失败不改变正常启动；调用方通过报告缺失识别失败。
        }
    }
}
