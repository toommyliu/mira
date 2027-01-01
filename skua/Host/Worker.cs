using System.Buffers;
using System.Buffers.Binary;
using System.Collections.Concurrent;
using System.Runtime.InteropServices;
using System.Text.Json;
using Microsoft.Win32.SafeHandles;
using Mira.Skua.Protocol;

namespace Mira.Skua;

static partial class Worker
{
    public const int ProtocolVersion = 1;
    private const int MaxFrame = 16 << 20;
    // Inventory replies can exceed 150 KiB. All scripts share this receive buffer.
    private const int MaxRetained = 256 << 10;
    private const int Channel = 3;
    private const int Interrupted = 4;

    [LibraryImport("libc", EntryPoint = "write", SetLastError = true)]
    private static partial nint WriteChannel(int fd, ref byte buffer, nint count);

    public static int Run()
    {
        RunContext.ContainFaults();
        Listen(Channel);
        Environment.Exit(0);
        return 0;
    }

    internal static void Listen(int channel)
    {
        var host = new Host(channel);
        host.Send(json =>
        {
            json.WriteString("type", "ready");
            json.WriteNumber("protocol", ProtocolVersion);
        });
        host.Listen();
    }

    private sealed class Host(int channel)
    {
        private static readonly TimeSpan Closing = TimeSpan.FromSeconds(5);

        [ThreadStatic]
        private static (ArrayBufferWriter<byte>? Buffer, Utf8JsonWriter? Writer) spare;

        private readonly object writing = new();
        private readonly ConcurrentDictionary<long, Session> runs = new();
        public readonly Unloads Unloads = new();
        private long calls;
        private bool closed;

        public long NextCall() => Interlocked.Increment(ref calls);

        public void Send(Action<Utf8JsonWriter> write)
        {
            var (body, json) = spare;
            spare = default;
            body ??= new ArrayBufferWriter<byte>();
            json ??= new Utf8JsonWriter(body);
            json.WriteStartObject();
            write(json);
            json.WriteEndObject();
            json.Flush();
            if (body.WrittenCount > MaxFrame)
                throw new MiraException("The script sent a message larger than 16 MiB.");
            // Most requests fit in 256 bytes with their header.
            Span<byte> frame = stackalloc byte[256];
            BinaryPrimitives.WriteInt32BigEndian(frame, body.WrittenCount);
            lock (writing)
            {
                if (closed)
                    return;
                try
                {
                    if (body.WrittenSpan.TryCopyTo(frame[4..]))
                        Write(frame[..(4 + body.WrittenCount)]);
                    else
                    {
                        Write(frame[..4]);
                        Write(body.WrittenSpan);
                    }
                }
                catch (IOException)
                {
                    closed = true;
                }
            }
            if (body.Capacity <= frame.Length)
            {
                body.Clear();
                json.Reset();
                spare = (body, json);
            }
        }

        public void Listen()
        {
            var handle = new SafeFileHandle(channel, ownsHandle: false);
            // FileStream skips read-ahead on non-seekable descriptors.
            using var input = new BufferedStream(new FileStream(handle, FileAccess.Read, bufferSize: 0), 8 << 10);
            byte[] buffer = [];
            while (ReadSize(input) is { } size)
            {
                if (buffer.Length < size)
                    buffer = new byte[size];
                var body = buffer.AsMemory(0, size);
                if (!Fill(input, body.Span))
                    break;
                using var document = JsonDocument.Parse(body);
                var frame = document.RootElement;
                var run = frame.TryGetProperty("run", out var number) ? number.GetInt64() : 0;
                switch (frame.TryGetProperty("type", out var type) ? type.GetString() : null)
                {
                    case "start":
                        var started = new Session(this, Parse(frame));
                        if (runs.TryAdd(run, started))
                            started.Begin();
                        break;
                    case "reply" when runs.TryGetValue(run, out var replied):
                        replied.Reply(frame);
                        break;
                    case "stop" when runs.TryGetValue(run, out var stopped):
                        _ = stopped.StopAsync();
                        break;
                }
                if (buffer.Length > MaxRetained)
                    buffer = [];
            }
            foreach (var run in runs.Values)
                _ = run.StopAsync();
            SpinWait.SpinUntil(() => runs.IsEmpty, Closing);
        }

        public void Ended(Session run, Outcome outcome)
        {
            runs.TryRemove(run.Id, out _);
            try
            {
                Finish(outcome);
            }
            catch (MiraException)
            {
                static string? Shorten(string? text) => text is { Length: > 4096 } ? text[..4096] + "…" : text;
                var message = $"The script's error report exceeded 16 MiB. {Shorten(outcome.Message)}";
                Finish(new Outcome("failed", message, Shorten(outcome.Stack)));
            }

            void Finish(Outcome result) => Send(json =>
            {
                json.WriteString("type", "ended");
                json.WriteNumber("run", run.Id);
                json.WriteStartObject("outcome");
                json.WriteString("kind", result.Kind);
                json.WriteString("message", result.Message);
                json.WriteString("stack", result.Stack);
                json.WriteEndObject();
            });
        }

        private static Start Parse(JsonElement frame) => new(
            frame.GetProperty("run").GetInt64(),
            frame.GetProperty("assembly").GetString()!,
            frame.TryGetProperty("core", out var core) ? core.GetString() : null,
            frame.GetProperty("class").GetString()!,
            frame.GetProperty("script").GetString()!,
            frame.TryGetProperty("options", out var options) && options.ValueKind == JsonValueKind.Object
                ? JsonMarshal.GetRawUtf8Value(options).ToArray()
                : "{}"u8.ToArray());

        private static int? ReadSize(Stream input)
        {
            Span<byte> length = stackalloc byte[4];
            if (!Fill(input, length))
                return null;
            var size = BinaryPrimitives.ReadInt32BigEndian(length);
            if (size is < 0 or > MaxFrame)
                throw new InvalidDataException($"A frame of {size} bytes is out of range.");
            return size;
        }

        private void Write(ReadOnlySpan<byte> buffer)
        {
            while (!buffer.IsEmpty)
            {
                var count = WriteChannel(channel, ref MemoryMarshal.GetReference(buffer), buffer.Length);
                if (count < 0 && Marshal.GetLastPInvokeError() == Interrupted)
                    continue;
                if (count <= 0)
                    throw new IOException($"Couldn't write to Mira (errno {Marshal.GetLastPInvokeError()}).");
                buffer = buffer[(int)count..];
            }
        }

        private static bool Fill(Stream input, Span<byte> buffer)
        {
            try
            {
                return input.ReadAtLeast(buffer, buffer.Length, throwOnEndOfStream: false) == buffer.Length;
            }
            catch (IOException)
            {
                return false;
            }
        }
    }

    private sealed class Unloads
    {
        // The script thread and finalizers can keep the context alive after Unload.
        private const int IntervalMs = 250;
        // A script can leave a thread running indefinitely.
        private const int MaxPasses = 12;
        private readonly List<(WeakReference Context, int Until)> pending = [];
        private readonly Timer timer;
        private int pass;

        public Unloads() => timer = new Timer(Collect);

        public void Track(RunContext context)
        {
            lock (pending)
            {
                pending.Add((new WeakReference(context), pass + MaxPasses));
                if (pending.Count == 1)
                    timer.Change(IntervalMs, Timeout.Infinite);
            }
        }

        private void Collect(object? state)
        {
            lock (pending)
            {
                pending.RemoveAll(run => run.Until == pass || !run.Context.IsAlive);
                if (pending.Count == 0)
                    return;
                pass++;
            }
            GC.Collect(GC.MaxGeneration, GCCollectionMode.Forced, blocking: false);
            timer.Change(IntervalMs, Timeout.Infinite);
        }
    }

    private sealed class Session(Host host, Start start) : IConnection
    {
        private readonly CancellationTokenSource stopping = new();
        private readonly ConcurrentDictionary<long, PendingCall> pending = new();
        private readonly object sending = new();
        private bool ended;

        public long Id => start.Run;

        public CancellationToken Stopping => stopping.Token;

        public void Begin() => new Thread(Body) { Name = $"mira-skua-run-{Id}", IsBackground = true }.Start();

        public async Task StopAsync()
        {
            // Script callbacks can block. The reader must keep serving other tabs.
            try
            {
                await stopping.CancelAsync();
            }
            catch (AggregateException error)
            {
                var cause = error.GetBaseException();
                if (cause is not OperationCanceledException)
                    Log("warn", $"The script's cancellation handler failed: {cause.Message}");
            }
        }

        private void Body()
        {
            var context = new RunContext($"run-{Id}", start.Core);
            Outcome outcome;
            try
            {
                outcome = context.Runner().Run(start, this);
            }
            catch (Exception error)
            {
                outcome = Outcome.Failed(error);
            }
            lock (sending)
                ended = true;
            foreach (var call in pending.Values)
                call.Cancel();
            host.Ended(this, outcome);
            context.Unload();
            host.Unloads.Track(context);
        }

        public ArraySegment<byte> Call(byte[] request, CancellationToken cancel, ReplyBuffer? buffer) =>
            Wait("call", request, cancel, buffer);

        public byte[]? Ask(byte[] dialog, CancellationToken cancel) => Wait("ask", dialog, cancel, null).Array;

        public void Log(string level, string text) => host.Send(json =>
        {
            json.WriteString("type", "log");
            json.WriteNumber("run", Id);
            json.WriteString("level", level);
            json.WriteString("text", text);
        });

        public void Reply(JsonElement frame)
        {
            if (!pending.TryRemove(frame.GetProperty("id").GetInt64(), out var call))
                return;
            if (frame.TryGetProperty("error", out var error) && error.GetString() is { } message)
                call.Fail(message);
            else
                call.Answer(frame.TryGetProperty("ok", out var ok) ? ok : default);
        }

        private ArraySegment<byte> Wait(string type, byte[] request, CancellationToken cancel, ReplyBuffer? buffer)
        {
            var id = host.NextCall();
            var call = new PendingCall(buffer);
            try
            {
                lock (sending)
                {
                    if (ended)
                        throw new OperationCanceledException();
                    cancel.ThrowIfCancellationRequested();
                    pending[id] = call;
                    host.Send(json =>
                    {
                        json.WriteString("type", type);
                        json.WriteNumber("run", Id);
                        json.WriteNumber("id", id);
                        json.WritePropertyName("request");
                        json.WriteRawValue(request, skipInputValidation: true);
                    });
                }
                call.Wait(cancel);
            }
            catch (Exception error)
            {
                if (pending.TryRemove(id, out _) && error is OperationCanceledException)
                    host.Send(json =>
                    {
                        json.WriteString("type", "cancel");
                        json.WriteNumber("run", Id);
                        json.WriteNumber("id", id);
                    });
                throw;
            }
            return call.Result(cancel);
        }
    }

    private sealed class PendingCall(ReplyBuffer? buffer)
    {
        private readonly ManualResetEventSlim settled = new(false, 0);
        private int state;
        private ArraySegment<byte> answer;
        private string? error;
        private bool canceled;

        public void Answer(JsonElement value) => Settle(() =>
        {
            if (value.ValueKind == JsonValueKind.Undefined)
                return;
            var bytes = JsonMarshal.GetRawUtf8Value(value);
            answer = buffer?.Copy(bytes) ?? bytes.ToArray();
        });

        public void Fail(string message) => Settle(() => error = message);

        public void Cancel() => Settle(() => canceled = true);

        public void Wait(CancellationToken cancel)
        {
            if (!settled.IsSet)
                settled.Wait(cancel);
        }

        public ArraySegment<byte> Result(CancellationToken cancel) =>
            canceled ? throw new OperationCanceledException(cancel)
            : error is not null ? throw new MiraException(error)
            : answer;

        private void Settle(Action set)
        {
            if (Interlocked.Exchange(ref state, 1) != 0)
                return;
            set();
            settled.Set();
        }
    }
}
