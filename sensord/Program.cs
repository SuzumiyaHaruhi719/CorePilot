// sensord — CorePilot hardware sensor sidecar.
//
// Reads CPU/GPU power & temperature AND motherboard fans / temperatures / fan
// controls via LibreHardwareMonitorLib (MPL-2.0), emitting one compact JSON
// object per line to stdout (~1 Hz):
//   {"cpuPower":<W|null>,"cpuTemp":<C|null>,"gpuPower":<W|null>,"gpuTemp":<C|null>,
//    "fans":[{"id","name","rpm"}],"temps":[{"id","name","c"}],
//    "controls":[{"id","name","pct","controllable","hw","want","stuck"}],"repairs":n}
//
// It ALSO accepts one command per line on stdin to drive software fan control
// (this is the "FanXpert" engine's actuator):
//   set <controlId> <0..100>   -> IControl.SetSoftware(pct)
//   auto <controlId>           -> IControl.SetDefault()  (back to BIOS control)
//   autoall                    -> reset every control touched this session
//   forget <controlId>         -> stop tracking it WITHOUT resetting (its BIOS
//                                 default is unknown to this process; see Rust
//                                 fan::park_dirty_for_exit)
// `smu …` commands may end in `#<id>`; the smuReply line echoes it as "id".
//
// Opening the Computer loads a kernel driver to read MSRs / Super-I/O, which
// requires elevation. Every read is wrapped so a failure emits a null-ish line
// and the process keeps running rather than crashing. On shutdown (stdin EOF or
// process exit) every control we ever drove is returned to BIOS default so a fan
// is never left pinned if CorePilot exits.

using System.Diagnostics;
using System.Globalization;
using System.Runtime.Versioning;
using System.Text.Json;
using LibreHardwareMonitor.Hardware;
using Sensord.Smu;

namespace Sensord;

/// <summary>
/// Visitor that traverses hardware and its sub-hardware calling Update(), as
/// required by LibreHardwareMonitorLib before sensor values are valid.
/// </summary>
internal sealed class UpdateVisitor : IVisitor
{
    public void VisitComputer(IComputer computer) => computer.Traverse(this);

    public void VisitHardware(IHardware hardware)
    {
        hardware.Update();
        foreach (IHardware sub in hardware.SubHardware)
        {
            sub.Accept(this);
        }
    }

    public void VisitSensor(ISensor sensor) { }

    public void VisitParameter(IParameter parameter) { }
}

[SupportedOSPlatform("windows")]
internal static class Program
{
    private const int DefaultPollIntervalMs = 1000;
    private static int _pollIntervalMs = DefaultPollIntervalMs;
    private static int _reopens;
    private static int _updateMs;

    /// <summary>True unless <c>--no-gpu</c> was passed (skip LHM GPU subsystem when NVML is active).</summary>
    private static bool _enableGpu = true;

    /// <summary>When false (<c>deep 0</c>), skip <c>CollectCpuSensors</c> and emit <c>"cpu":[]</c>
    /// so hidden/gaming ticks cut JSON payload &amp; parse work by ~90%.</summary>
    private static volatile bool _emitCpuSensors = true;

    /// <summary>Signals the poll loop immediately on <c>interval</c> changes (resume from 0 or speedup).</summary>
    private static readonly ManualResetEventSlim PollWake = new(false);

    /// <summary>Serializes all LibreHardwareMonitor access (poll updates and
    /// control writes happen on different threads).</summary>
    private static readonly object Gate = new();

    /// <summary>Serializes stdout writes (the poll loop + async `smu` replies run
    /// on different threads), so reply lines never interleave with sample lines.</summary>
    private static readonly object StdoutGate = new();

    /// <summary>Lazily-loaded SMU write host (Curve Optimizer / PBO). Null until the
    /// first `smu` command; stays unloaded if PawnIO / the module is unavailable.</summary>
    private static RyzenSmuHost? _smu;

    /// <summary>controlId -> the controllable Control sensor (rebuilt each poll).</summary>
    private static Dictionary<string, ISensor> _controls = new();

    /// <summary>Controls we have driven via SetSoftware — reset to default on exit.</summary>
    private static readonly HashSet<string> _touched = new();
    private static readonly Dictionary<string, float> _drivenValues = new();

    /// <summary>Per driven control: consecutive re-writes that did not bring the chip's
    /// own duty readback to the driven value, and when the last one ran. LHM drops a
    /// write silently when the ISA-bus mutex is busy (HWiNFO, Armoury Crate) and then
    /// skips every later write of the same value, so a lost write was permanent; a
    /// board tool that takes the header back looked the same.</summary>
    private static readonly Dictionary<string, int> _repairs = new();
    private static readonly Dictionary<string, long> _lastRepairTick = new();
    /// <summary>Driven ids whose control was missing when the `set` arrived (a reopen that
    /// came back without the Super-I/O, or a command before the first sample): written as
    /// soon as the control is there.</summary>
    private static readonly HashSet<string> _unapplied = new();
    /// <summary>Repair writes this session, reported as <c>repairs</c> so the parent's log
    /// shows how often the board lost a duty.</summary>
    private static int _repairWrites;
    /// <summary>Readback within this many duty points of the driven value = followed
    /// (the 8-bit register rounds by up to 0.4).</summary>
    private const float FollowTolerancePct = 1.5f;
    /// <summary>Re-writes on consecutive polls before a control counts as stuck; after
    /// that one try per <see cref="SlowRepairMs"/> so a locked header is not hammered.</summary>
    private const int QuickRepairs = 5;
    private const int SlowRepairMs = 30_000;

    /// <summary>True once we've read a nonzero motherboard fan RPM — gates the
    /// re-open-on-stale logic so a fanless board doesn't thrash.</summary>
    private static bool _sawMoboFan;

    /// <summary>Reopen spacing while the bank is genuinely refreshing (fans spin,
    /// the read was merely stale) — roughly one poll interval, so a stale NCT6701D
    /// bank is refreshed promptly with no visible 0-RPM flicker.</summary>
    private const int LiveReopenCooldownMs = 1_500;

    /// <summary>Base reopen spacing after a reopen that stayed all-zero (genuine
    /// BIOS fan-stop). After 3 consecutive failed reopens, backs off exponentially
    /// up to <see cref="StaleReopenCooldownMaxMs"/> (5 min) so 0-RPM fan-stop
    /// boards never trigger a continuous DPC/SMBus storm.</summary>
    private const int StaleReopenCooldownBaseMs = 30_000;
    private const int StaleReopenCooldownBackoffStartMs = 60_000;
    private const int StaleReopenCooldownMaxMs = 300_000;

    /// <summary>Consecutive stale-bank reopens that stayed all-zero.</summary>
    private static int _consecutiveStaleReopens;

    /// <summary>Adaptive spacing between chip reopens: starts live, backs off
    /// whenever a reopen fails to restore any fan RPM.</summary>
    private static int _reopenCooldownMs = LiveReopenCooldownMs;

    /// <summary>Tick (ms) of the last chip reopen, for the cooldown above.</summary>
    private static long _lastReopenTick = -StaleReopenCooldownMaxMs;

    /// <summary>Cold-start recovery: the chip can power up (or be left by an abrupt
    /// prior exit) with an already-stale fan bank, so the very first reads are 0 and
    /// <see cref="_sawMoboFan"/> never flips — which would leave the normal reopen
    /// gate dormant forever. We allow a small bounded number of reopens BEFORE we've
    /// ever seen a spinning fan; a genuinely fanless / 0-RPM board exhausts these
    /// quickly and stops thrashing.</summary>
    private const int MaxColdStartReopens = 3;
    private static int _coldStartReopens;

    /// <summary>Lost-hardware recovery. OpenComputer() can return null (driver
    /// blocked for a moment), or a reopen can come back without the Super-I/O
    /// controls (LHM's ISA-bus mutex held by HWiNFO / Armoury Crate at that
    /// instant). Before, either state was permanent: NullLine or no board fans for
    /// the rest of the session, and still emitting lines so the parent never
    /// noticed. Retry with backoff instead.</summary>
    private const int RecoverBackoffMinMs = 2_000;
    private const int RecoverBackoffMaxMs = 60_000;
    private static int _recoverBackoffMs = RecoverBackoffMinMs;
    private static long _lastRecoverTick;
    /// <summary>Most controls seen at once this session (fewer now = some vanished).</summary>
    private static int _maxControlsSeen;

    private static readonly JsonSerializerOptions JsonOpts = new()
    {
        // Default options reject NaN/Infinity; we sanitize to null beforehand so
        // the emitted JSON is always strict and the Rust serde parser is happy.
    };

    private static int Main(string[] args)
    {
        // Diagnostic: enumerate motherboard Control/Fan/Temperature sensors to
        // determine whether software fan control is possible on this board.
        if (args.Length > 0 && args[0] == "--list")
        {
            return ListControls();
        }

        foreach (string a in args)
        {
            if (string.Equals(a, "--no-gpu", StringComparison.OrdinalIgnoreCase))
            {
                _enableGpu = false;
            }
        }

        StartParentDeathWatcher(args);
        var stdout = Console.Out;

        // One LHM Computer (CPU + GPU + Motherboard/Super-I/O). The Nuvoton
        // NCT6701D returns valid fan RPM only for the first few Update() calls
        // after Open(); its register bank then goes stale and every fan reads 0
        // (LHM caches the bank and never re-selects it). The fix: when the board
        // fans degrade to all-zero, Close()+Open() the Computer and rebuild the
        // sample INLINE so the consumer never sees the spurious 0. (Splitting the
        // motherboard into its own Computer does NOT work — the CPU/GPU bus access
        // dirties the Super-I/O read; a single coordinated LHM update is needed.)
        Computer? computer = OpenComputer();

        // Reset any controls we drove, on a clean or abrupt shutdown.
        AppDomain.CurrentDomain.ProcessExit += (_, _) => ResetTouched();

        // Command reader: applies fan control commands from stdin on its own
        // thread so the 1 Hz poll loop is never blocked waiting for input.
        var cmdThread = new Thread(() => CommandLoop(Console.In))
        {
            IsBackground = true,
            Name = "sensord-cmd",
        };
        cmdThread.Start();

        var visitor = new UpdateVisitor();

        while (true)
        {
            // Idle pause (`interval 0`): park with 0% CPU and 0 SMBus/PawnIO
            // sweeps until the parent sends `interval <ms>` (or closes stdin).
            if (Volatile.Read(ref _pollIntervalMs) <= 0)
            {
                PollWake.Reset();
                if (Volatile.Read(ref _pollIntervalMs) <= 0)
                {
                    PollWake.Wait();
                }
                continue;
            }

            string line;
            try
            {
                line = BuildSample(computer, visitor, out bool stale);

                // Stale NCT6701D bank: board fans read all-zero after having spun
                // this session. Reopen the chip PROMPTLY to refresh its register
                // bank, then rebuild the sample inline so the emitted line carries
                // real RPM (no 0-flicker). The cooldown is adaptive: after a reopen
                // that restores RPM we keep refreshing at the live cadence; repeated
                // all-zero reopens (genuine BIOS fan-stop) back off exponentially up
                // to 5 minutes so we never churn the kernel driver.
                // Close() restores controls to BIOS/default mode, so restore the
                // requested PWM here before the first post-reopen sample.
                long nowTick = Environment.TickCount64;
                // Reopen when the board has spun this session (normal stale-bank
                // refresh) OR during cold start (first reads already 0, so
                // _sawMoboFan hasn't flipped yet) — bounded so a fanless board stops.
                bool coldStart = !_sawMoboFan && _coldStartReopens < MaxColdStartReopens;
                if (stale
                    && (_sawMoboFan || coldStart)
                    && computer != null
                    && nowTick - _lastReopenTick >= _reopenCooldownMs)
                {
                    bool stillStale;
                    // One lock for the reopen AND its sample: a command that slipped in between
                    // would act on the closed chip's controls (still in `_controls`), e.g. an
                    // `auto` that clears our record while the new chip keeps the duty just
                    // re-applied to it.
                    lock (Gate)
                    {
                        try { computer.Close(); } catch { /* ignore */ }
                        computer = OpenComputer();
                        _reopens++;
                        ReapplyDrivenValues(computer);
                        line = BuildSample(computer, visitor, out stillStale);
                    }
                    _lastReopenTick = nowTick;
                    if (coldStart)
                    {
                        _coldStartReopens++;
                    }
                    // Cold-start retries stay quick (catch the fresh-read window);
                    // once fans are confirmed (or cold-start is exhausted), back off
                    // on consecutive failed reopens (30s -> 60s -> 120s -> 240s -> 300s).
                    if (!_sawMoboFan && _coldStartReopens < MaxColdStartReopens)
                    {
                        _reopenCooldownMs = LiveReopenCooldownMs;
                    }
                    else if (stillStale)
                    {
                        _consecutiveStaleReopens++;
                        if (_consecutiveStaleReopens < 3)
                        {
                            _reopenCooldownMs = StaleReopenCooldownBaseMs;
                        }
                        else
                        {
                            int shift = Math.Min(_consecutiveStaleReopens - 3, 3);
                            _reopenCooldownMs = Math.Min(
                                StaleReopenCooldownBackoffStartMs << shift,
                                StaleReopenCooldownMaxMs);
                        }
                    }
                    else
                    {
                        _consecutiveStaleReopens = 0;
                        _reopenCooldownMs = LiveReopenCooldownMs;
                    }
                }

                bool lost = computer == null || _controls.Count < _maxControlsSeen;
                if (lost && nowTick - _lastRecoverTick >= _recoverBackoffMs)
                {
                    lock (Gate)
                    {
                        try { computer?.Close(); } catch { /* ignore */ }
                        computer = OpenComputer();
                        _reopens++;
                        ReapplyDrivenValues(computer);
                        line = BuildSample(computer, visitor, out _);
                    }
                    _lastRecoverTick = nowTick;
                    bool recovered = computer != null && _controls.Count >= _maxControlsSeen;
                    _recoverBackoffMs = recovered
                        ? RecoverBackoffMinMs
                        : Math.Min(_recoverBackoffMs * 2, RecoverBackoffMaxMs);
                }
            }
            catch
            {
                line = NullLine();
            }

            try
            {
                lock (StdoutGate)
                {
                    stdout.WriteLine(line);
                    stdout.Flush();
                }
            }
            catch
            {
                break; // stdout closed (parent exited)
            }

            // Interruptible sleep so resuming from pause or tightening cadence
            // on tray reopen takes effect immediately.
            PollWake.Reset();
            int waitMs = Volatile.Read(ref _pollIntervalMs);
            if (waitMs > 0)
            {
                PollWake.Wait(waitMs);
            }
        }

        ResetTouched();
        try { computer?.Close(); } catch { /* ignore shutdown errors */ }
        return 0;
    }

    /// <summary>Build and open the LHM Computer (CPU + optional GPU + Motherboard/Super-I/O
    /// controllers). Returns null if the driver can't load (blocked / not elevated).</summary>
    private static Computer? OpenComputer()
    {
        try
        {
            var c = new Computer
            {
                IsCpuEnabled = true,
                IsGpuEnabled = _enableGpu,
                // Enumerating motherboard fans/controls is read-only; a fan is only
                // ever driven by an explicit `set` command on stdin.
                IsMotherboardEnabled = true,
                IsControllerEnabled = true,
            };
            c.Open();
            return c;
        }
        catch
        {
            return null;
        }
    }

    // --- fan control command loop --------------------------------------------

    /// <summary>
    /// Read one command per line until EOF. Commands mutate fan controls under
    /// <see cref="Gate"/>. On EOF (parent closed stdin) reset every driven
    /// control to BIOS default so fans are never left pinned.
    /// </summary>
    private static void CommandLoop(TextReader stdin)
    {
        string? raw;
        try
        {
            while ((raw = stdin.ReadLine()) != null)
            {
                HandleCommand(raw);
            }
        }
        catch
        {
            // stdin error/closed — fall through to reset.
        }
        ResetTouched();
        Environment.Exit(0);
    }

    private static void StartParentDeathWatcher(string[] args)
    {
        for (int i = 0; i + 1 < args.Length; i++)
        {
            if (!string.Equals(args[i], "--parent", StringComparison.OrdinalIgnoreCase)
                || !int.TryParse(args[i + 1], out int parentPid) || parentPid <= 0)
                continue;
            var watcher = new Thread(() =>
            {
                try
                {
                    using Process parent = Process.GetProcessById(parentPid);
                    parent.WaitForExit();
                }
                catch { /* parent already exited */ }
                ResetTouched();
                Environment.Exit(0);
            }) { IsBackground = true, Name = "sensord-parent-watch" };
            watcher.Start();
            return;
        }
    }

    private static void HandleCommand(string raw)
    {
        string[] parts = raw.Trim().Split(' ', StringSplitOptions.RemoveEmptyEntries);
        if (parts.Length == 0)
        {
            return;
        }
        // Optional trailing request id (`#17`), echoed in the reply so the parent
        // can match it to the write that is waiting.
        uint? requestId = null;
        if (parts.Length > 1 && parts[^1].StartsWith('#')
            && uint.TryParse(parts[^1].AsSpan(1), NumberStyles.None, CultureInfo.InvariantCulture, out uint rid))
        {
            requestId = rid;
            parts = parts[..^1];
        }

        string verb = parts[0].ToLowerInvariant();
        try
        {
            lock (Gate)
            {
                switch (verb)
                {
                    // Exact token counts only: a malformed line (extra/missing
                    // args) is ignored rather than partially interpreted.
                    case "set" when parts.Length == 3:
                        ApplySet(parts[1], parts[2]);
                        break;
                    case "auto" when parts.Length == 2:
                        ApplyAuto(parts[1]);
                        break;
                    case "forget" when parts.Length == 2:
                        _touched.Remove(parts[1]);
                        _drivenValues.Remove(parts[1]);
                        _repairs.Remove(parts[1]);
                        _unapplied.Remove(parts[1]);
                        break;
                    case "autoall" when parts.Length == 1:
                        foreach (string id in _touched)
                        {
                            if (_controls.TryGetValue(id, out ISensor? s) && s.Control != null)
                            {
                                s.Control.SetDefault();
                            }
                        }
                        _touched.Clear();
                        _drivenValues.Clear();
                        _repairs.Clear();
                        _unapplied.Clear();
                        break;
                    case "interval" when parts.Length == 2 && int.TryParse(parts[1], out int intervalMs):
                        // 0 = paused (idle tray); otherwise clamp so an accidental command cannot busy-loop.
                        int nextInterval = intervalMs <= 0 ? 0 : Math.Clamp(intervalMs, 500, 5000);
                        Volatile.Write(ref _pollIntervalMs, nextInterval);
                        PollWake.Set();
                        break;
                    case "deep" when parts.Length == 2:
                        _emitCpuSensors = parts[1] != "0"
                            && !string.Equals(parts[1], "false", StringComparison.OrdinalIgnoreCase);
                        break;
                    // SMU tuning (Curve Optimizer / PBO). Only ever runs on an
                    // explicit user-opted command; every write is clamped in the host.
                    case "smu" when parts.Length >= 2:
                        HandleSmu(parts, requestId);
                        break;
                }
            }
        }
        catch
        {
            // A bad/locked control must not kill the sidecar; ignore and continue.
        }
    }

    private static void ApplySet(string id, string pctText)
    {
        if (!float.TryParse(pctText, NumberStyles.Float, CultureInfo.InvariantCulture, out float pct)
            || float.IsNaN(pct))
        {
            return;
        }
        pct = Math.Clamp(pct, 0f, 100f);
        bool sameAgain = _drivenValues.TryGetValue(id, out float prev) && prev == pct;
        // The intent first, whatever happens to the write: the control can be missing right
        // now (a reopen came back without the Super-I/O) and SetSoftware can throw. The
        // parent sends a duty once; dropping it here left the header where it was for good.
        _touched.Add(id);
        _drivenValues[id] = pct;
        if (!_controls.TryGetValue(id, out ISensor? sensor) || sensor.Control == null)
        {
            _unapplied.Add(id);
            return;
        }
        IControl control = sensor.Control;
        float min = control.MinSoftwareValue;
        float max = control.MaxSoftwareValue;
        if (max > min)
        {
            pct = Math.Clamp(pct, min, max);
            _drivenValues[id] = pct;
        }
        // The same duty sent again while a repair is pending is the user's "send again":
        // start the quick tries over and force the write (LHM skips an unchanged value).
        // A NEW target does not reset the record: under a moving curve that kept a locked
        // header on two writes per poll and never let it count as stuck.
        if (sameAgain && _repairs.Remove(id))
        {
            control.SetSoftware(StepOff(pct));
        }
        control.SetSoftware(pct);
        _unapplied.Remove(id);
    }

    private static void ApplyAuto(string id)
    {
        // Forget the duty whether or not the control is there, so a later reopen does not
        // put it back on a header the parent believes is on auto.
        _drivenValues.Remove(id);
        _repairs.Remove(id);
        _unapplied.Remove(id);
        if (_controls.TryGetValue(id, out ISensor? sensor) && sensor.Control != null)
        {
            // Throws -> the id stays in _touched and the exit reset tries again.
            sensor.Control.SetDefault();
            _touched.Remove(id);
        }
    }

    /// <summary>A value half a point off <paramref name="pct"/>: LHM only writes on a CHANGE
    /// of value, so a forced write steps off the target and back.</summary>
    private static float StepOff(float pct) => pct >= 1f ? pct - 0.5f : pct + 0.5f;

    /// <summary>Under <see cref="Gate"/>, after an update: write the duties whose control was
    /// missing when they were asked for.</summary>
    private static void ApplyPending(Dictionary<string, ISensor> controlMap)
    {
        if (_unapplied.Count == 0) return;
        _unapplied.RemoveWhere(id =>
        {
            if (!_drivenValues.TryGetValue(id, out float pct)) return true;
            if (!controlMap.TryGetValue(id, out ISensor? s) || s.Control == null) return false;
            try { s.Control.SetSoftware(pct); } catch { /* RepairDriven takes it from here */ }
            return true;
        });
    }

    /// <summary>Whether <see cref="RepairDriven"/> watches this control. Only Super-I/O
    /// headers: their Control value IS the PWM register, so a mismatch means the write
    /// is not there. A GPU's control reads back the fan's own ramping speed.</summary>
    private static bool ReadsBackDuty(string id) => id.StartsWith("/lpc/", StringComparison.Ordinal);

    /// <summary>Under <see cref="Gate"/>, right after an update: write a driven duty
    /// again when the chip does not show it. <paramref name="doubtful"/> = every board fan
    /// reads 0 in this sample, which on the NCT6701D usually means a stale register bank:
    /// the readback may be stale too, so it only earns the slow cadence.</summary>
    private static void RepairDriven(Dictionary<string, ISensor> controlMap, bool doubtful)
    {
        long now = Environment.TickCount64;
        foreach (var (id, want) in _drivenValues)
        {
            if (!ReadsBackDuty(id)
                || !controlMap.TryGetValue(id, out ISensor? s)
                || s.Control == null
                || s.Value is not { } seen
                || float.IsNaN(seen))
            {
                continue;
            }
            if (Math.Abs(seen - want) <= FollowTolerancePct)
            {
                _repairs.Remove(id);
                continue;
            }
            int tries = _repairs.GetValueOrDefault(id);
            if ((doubtful || tries >= QuickRepairs)
                && now - _lastRepairTick.GetValueOrDefault(id, -SlowRepairMs) < SlowRepairMs)
            {
                continue;
            }
            try
            {
                s.Control.SetSoftware(StepOff(want));
                s.Control.SetSoftware(want);
            }
            catch
            {
                // counted below like any other write that did not land
            }
            _repairs[id] = tries + 1;
            _lastRepairTick[id] = now;
            _repairWrites++;
        }
    }

    private static void ReapplyDrivenValues(Computer? computer)
    {
        if (computer is null || _drivenValues.Count == 0) return;
        void Visit(IHardware hardware)
        {
            foreach (ISensor sensor in hardware.Sensors)
            {
                string id = sensor.Identifier.ToString() ?? string.Empty;
                if (_drivenValues.TryGetValue(id, out float value) && sensor.Control != null)
                {
                    try { sensor.Control.SetSoftware(value); } catch { }
                }
            }
            foreach (IHardware child in hardware.SubHardware) Visit(child);
        }
        foreach (IHardware hardware in computer.Hardware) Visit(hardware);
    }

    private static void ResetTouched()
    {
        try
        {
            lock (Gate)
            {
                foreach (string id in _touched)
                {
                    if (_controls.TryGetValue(id, out ISensor? s) && s.Control != null)
                    {
                        try { s.Control.SetDefault(); } catch { /* ignore */ }
                    }
                }
                _touched.Clear();
                _drivenValues.Clear();
                _repairs.Clear();
                _unapplied.Clear();
            }
        }
        catch
        {
            // ignore — best-effort safety reset
        }
    }

    // --- SMU tuning (Curve Optimizer / PBO) -----------------------------------

    /// <summary>Lazily load the SMU host. Caller must hold <see cref="Gate"/> so
    /// SMU traffic is serialized against LHM's polling on the same PawnIO driver.</summary>
    private static RyzenSmuHost SmuHost() => _smu ??= RyzenSmuHost.TryLoad();

    /// <summary>
    /// Dispatch one `smu …` command (caller holds <see cref="Gate"/>) and write a
    /// single JSON reply line. Recognised:
    ///   smu status                      -> {"smuStatus":{pawnIo,loaded,version,versionStr}}
    ///   smu co &lt;ccd&gt; &lt;core&gt; &lt;margin&gt;    per-core Curve Optimizer (margin ±50)
    ///   smu coall &lt;margin&gt;              all-core Curve Optimizer
    ///   smu ppt|tdc|edc &lt;units&gt;         PBO limit (W / A)
    ///   smu scalar &lt;1..10&gt;             PBO scalar
    /// Unknown / malformed commands reply with ok=false and are otherwise ignored.
    /// </summary>
    private static void HandleSmu(string[] p, uint? requestId)
    {
        string sub = p[1].ToLowerInvariant();
        RyzenSmuHost smu = SmuHost();

        if (sub == "status")
        {
            uint ver = smu.GetSmuVersion();
            string? reason = CpuGate.UnsupportedReason
                ?? (smu.IsLoaded ? null : "RyzenSMU module not loaded (PawnIO missing?)");
            WriteJsonLine(JsonSerializer.Serialize(new
            {
                smuStatus = new
                {
                    pawnIo = RyzenSmuHost.IsPawnIoInstalled,
                    loaded = smu.IsLoaded,
                    version = ver,
                    versionStr = $"{(ver >> 16) & 0xff}.{(ver >> 8) & 0xff}.{ver & 0xff}",
                    supported = reason == null,
                    unsupportedReason = reason,
                },
                reopens = Volatile.Read(ref _reopens),
                updateMs = Volatile.Read(ref _updateMs),
            }, JsonOpts));
            return;
        }

        SmuResult r;
        try
        {
        switch (sub)
        {
            case "co" when p.Length == 5
                && int.TryParse(p[2], out int ccd)
                && int.TryParse(p[3], out int core)
                && int.TryParse(p[4], out int margin):
                r = smu.SetCurveOptimizer(ccd, core, margin);
                break;
            case "coall" when p.Length == 3 && int.TryParse(p[2], out int allMargin):
                r = smu.SetCurveOptimizerAll(allMargin);
                break;
            case "ppt" when p.Length == 3 && ParseNum(p[2], out double w):
                r = smu.SetLimit(Zen5.MsgSetPptLimit, w, "PPT", SmuEncoding.PptMinWatts);
                break;
            case "tdc" when p.Length == 3 && ParseNum(p[2], out double tdc):
                r = smu.SetLimit(Zen5.MsgSetTdcLimit, tdc, "TDC", SmuEncoding.CurrentMinAmps);
                break;
            case "edc" when p.Length == 3 && ParseNum(p[2], out double edc):
                r = smu.SetLimit(Zen5.MsgSetEdcLimit, edc, "EDC", SmuEncoding.CurrentMinAmps);
                break;
            case "scalar" when p.Length == 3 && int.TryParse(p[2], out int sc):
                r = smu.SetPboScalar(sc);
                break;
            default:
                r = SmuResult.Fail($"bad smu command: {sub}");
                break;
        }
        }
        catch (Exception e)
        {
            // Always answer: the parent is waiting on this id.
            r = SmuResult.Fail($"smu error: {e.Message}");
        }

        object reply = requestId is uint id
            ? new { cmd = sub, ok = r.ok, detail = r.detail, id }
            : new { cmd = sub, ok = r.ok, detail = r.detail };
        WriteJsonLine(JsonSerializer.Serialize(
            new
            {
                smuReply = reply,
                reopens = Volatile.Read(ref _reopens),
                updateMs = Volatile.Read(ref _updateMs),
            }, JsonOpts));
    }

    private static bool ParseNum(string s, out double v) =>
        double.TryParse(s, NumberStyles.Float, CultureInfo.InvariantCulture, out v);

    /// <summary>Write one JSON line to stdout under <see cref="StdoutGate"/>.</summary>
    private static void WriteJsonLine(string line)
    {
        try
        {
            lock (StdoutGate)
            {
                Console.Out.WriteLine(line);
                Console.Out.Flush();
            }
        }
        catch { /* stdout closed (parent exited) */ }
    }

    // --- sampling -------------------------------------------------------------

    /// <summary>
    /// Update all hardware, refresh the control map, and build the JSON line with
    /// CPU/GPU power+temp plus the fan / temperature / control arrays.
    /// </summary>
    private static string BuildSample(Computer? computer, UpdateVisitor visitor, out bool moboFansAllZero)
    {
        moboFansAllZero = false;
        if (computer is null)
        {
            return NullLine();
        }

        float? cpuPower = null;
        float? cpuTemp = null;
        float? gpuPower = null;
        float? gpuTemp = null;

        var fans = new List<SensorReading>();
        var temps = new List<SensorReading>();
        var controls = new List<ControlReading>();
        var cpuSensors = new List<CpuSensorReading>();
        var controlMap = new Dictionary<string, ISensor>();
        List<SensorReading> moboFans;

        lock (Gate)
        {
            Stopwatch updateTimer = Stopwatch.StartNew();
            computer.Accept(visitor);
            updateTimer.Stop();
            _updateMs = (int)Math.Min(updateTimer.ElapsedMilliseconds, int.MaxValue);

            foreach (IHardware hardware in computer.Hardware)
            {
                switch (hardware.HardwareType)
                {
                    case HardwareType.Cpu:
                        cpuPower ??= FindCpuPower(hardware);
                        cpuTemp ??= FindCpuTemp(hardware);
                        if (_emitCpuSensors)
                        {
                            CollectCpuSensors(hardware, cpuSensors);
                        }
                        break;
                    case HardwareType.GpuNvidia:
                    case HardwareType.GpuAmd:
                    case HardwareType.GpuIntel:
                        gpuPower ??= FindGpuPower(hardware);
                        gpuTemp ??= FindGpuTemp(hardware);
                        break;
                }

                // Collect fans / temps / controls from EVERY hardware node
                // (motherboard Super-I/O AND the GPU's own fans) so the fan page
                // shows them all. The `hw` field lets the UI label them.
                Collect(hardware, fans, temps, controls, controlMap);
            }

            // Motherboard fans are the non-GPU fan readings. Detect the stale-bank
            // condition (we've seen them spin, but now every board fan reads 0) so the
            // caller can re-open the chip. GPU fans (always ~1000) are excluded.
            moboFans = fans.FindAll(f => !f.name.Contains("GPU", StringComparison.OrdinalIgnoreCase));
            moboFansAllZero = moboFans.Count > 0 && moboFans.TrueForAll(f => (f.value ?? 0) <= 0);

            ApplyPending(controlMap);
            RepairDriven(controlMap, moboFansAllZero);

            // Publish the freshly-collected control map for the command thread.
            _controls = controlMap;
            _maxControlsSeen = Math.Max(_maxControlsSeen, controlMap.Count);
        }

        if (moboFans.Exists(f => (f.value ?? 0) > 0))
        {
            _sawMoboFan = true;
            _consecutiveStaleReopens = 0;
            _reopenCooldownMs = LiveReopenCooldownMs;
        }

        return BuildLine(cpuPower, cpuTemp, gpuPower, gpuTemp, fans, temps, controls, cpuSensors);
    }

    /// <summary>
    /// Recursively gather Fan (RPM), Temperature (°C), and Control (PWM %) sensors
    /// from a hardware node and its sub-hardware (the Super-I/O chip lives under
    /// the Motherboard node; the GPU exposes its own fans/controls too — both are
    /// shown, distinguished by the `hw` field).
    /// </summary>
    private static void Collect(
        IHardware hardware,
        List<SensorReading> fans,
        List<SensorReading> temps,
        List<ControlReading> controls,
        Dictionary<string, ISensor> controlMap)
    {
        foreach (ISensor s in hardware.Sensors)
        {
            string id = s.Identifier.ToString() ?? string.Empty;
            if (id.Length == 0)
            {
                continue;
            }
            switch (s.SensorType)
            {
                case SensorType.Fan:
                    fans.Add(new SensorReading(id, s.Name, Finite(s.Value)));
                    break;
                case SensorType.Temperature:
                    temps.Add(new SensorReading(id, s.Name, Finite(s.Value)));
                    break;
                case SensorType.Control:
                    bool controllable = s.Control != null;
                    // `want` = the duty we are holding this control at (null = not ours);
                    // `stuck` = it kept reading something else through QuickRepairs re-writes.
                    bool driven = _drivenValues.TryGetValue(id, out float want);
                    controls.Add(new ControlReading(
                        id, s.Name, Finite(s.Value), controllable, hardware.Name,
                        driven ? want : null,
                        driven && _repairs.GetValueOrDefault(id) >= QuickRepairs));
                    if (controllable)
                    {
                        controlMap[id] = s;
                    }
                    break;
            }
        }
        foreach (IHardware sub in hardware.SubHardware)
        {
            Collect(sub, fans, temps, controls, controlMap);
        }
    }

    /// <summary>
    /// Diagnostic enumeration (read-only): list every Control / Fan / Temperature
    /// sensor and whether it is software-controllable.
    /// </summary>
    private static int ListControls()
    {
        Computer c;
        try
        {
            c = new Computer
            {
                IsMotherboardEnabled = true,
                IsControllerEnabled = true,
                IsCpuEnabled = true,
                IsGpuEnabled = true,
            };
            c.Open();
        }
        catch (Exception e)
        {
            Console.WriteLine($"open failed: {e.Message}");
            return 1;
        }

        c.Accept(new UpdateVisitor());

        void Dump(IHardware hw, string indent)
        {
            Console.WriteLine($"{indent}[HW] {hw.HardwareType} : {hw.Name}");
            foreach (ISensor s in hw.Sensors)
            {
                if (s.SensorType is SensorType.Control or SensorType.Fan or SensorType.Temperature)
                {
                    string val = s.Value?.ToString("0.#", CultureInfo.InvariantCulture) ?? "null";
                    Console.WriteLine($"{indent}   {s.SensorType,-11} {s.Name,-26} val={val,-7} controllable={s.Control != null} id={s.Identifier}");
                }
            }
            foreach (IHardware sub in hw.SubHardware)
            {
                Dump(sub, indent + "  ");
            }
        }

        foreach (IHardware hw in c.Hardware)
        {
            Dump(hw, string.Empty);
        }

        try { c.Close(); } catch { /* ignore */ }
        return 0;
    }

    /// <summary>
    /// Collect every CPU power / voltage / clock / current / temperature / load
    /// sensor LHM exposes (per-core effective clocks, CCD temps, VDDCR / SoC
    /// voltages, package power, TDC / EDC, etc. — many sourced from the AMD SMU
    /// PM table). Read-only; degrades gracefully to whatever LHM provides.
    /// </summary>
    private static void CollectCpuSensors(IHardware cpu, List<CpuSensorReading> outList)
    {
        foreach (ISensor s in cpu.Sensors)
        {
            switch (s.SensorType)
            {
                case SensorType.Power:
                case SensorType.Voltage:
                case SensorType.Clock:
                case SensorType.Current:
                case SensorType.Temperature:
                case SensorType.Load:
                case SensorType.Factor:
                    outList.Add(new CpuSensorReading(s.Name, s.SensorType.ToString(), Finite(s.Value)));
                    break;
            }
        }
        foreach (IHardware sub in cpu.SubHardware)
            CollectCpuSensors(sub, outList);
    }

    // --- CPU/GPU sensor selection (unchanged behaviour) -----------------------

    private static float? FindCpuPower(IHardware hardware) =>
        FirstValue(hardware, ISensorType: SensorType.Power, predicate: static name =>
            name.Contains("Package", StringComparison.OrdinalIgnoreCase));

    private static float? FindCpuTemp(IHardware hardware) =>
        FindByNamePriority(hardware, SensorType.Temperature, new[]
        {
            "Core (Tctl/Tdie)",
            "CPU Package",
            "Core (Tctl)",
        });

    private static float? FindGpuPower(IHardware hardware) =>
        FirstValue(hardware, ISensorType: SensorType.Power, predicate: static name =>
            name.Contains("Package", StringComparison.OrdinalIgnoreCase) ||
            name.Contains("GPU Power", StringComparison.OrdinalIgnoreCase) ||
            name.Contains("Total", StringComparison.OrdinalIgnoreCase));

    private static float? FindGpuTemp(IHardware hardware) =>
        FindByNamePriority(hardware, SensorType.Temperature, new[]
        {
            "GPU Core",
            "GPU Temperature",
            "Core",
        });

    private static float? FirstValue(
        IHardware hardware,
        SensorType ISensorType,
        Func<string, bool> predicate)
    {
        foreach (ISensor sensor in hardware.Sensors)
        {
            if (sensor.SensorType == ISensorType &&
                sensor.Name is { } name &&
                predicate(name))
            {
                return sensor.Value;
            }
        }
        return null;
    }

    private static float? FindByNamePriority(
        IHardware hardware,
        SensorType ISensorType,
        string[] names)
    {
        foreach (string wanted in names)
        {
            foreach (ISensor sensor in hardware.Sensors)
            {
                if (sensor.SensorType == ISensorType &&
                    string.Equals(sensor.Name, wanted, StringComparison.OrdinalIgnoreCase))
                {
                    return sensor.Value;
                }
            }
        }

        foreach (ISensor sensor in hardware.Sensors)
        {
            if (sensor.SensorType == ISensorType)
            {
                return sensor.Value;
            }
        }

        return null;
    }

    // --- JSON serialization ---------------------------------------------------

    private readonly record struct SensorReading(string id, string name, double? value);
    private readonly record struct ControlReading(
        string id, string name, double? pct, bool controllable, string hw, double? want, bool stuck);
    private readonly record struct CpuSensorReading(string name, string type, double? value);

    private static string BuildLine(
        float? cpuPower, float? cpuTemp, float? gpuPower, float? gpuTemp,
        List<SensorReading> fans, List<SensorReading> temps, List<ControlReading> controls,
        List<CpuSensorReading> cpuSensors)
    {
        var payload = new
        {
            cpuPower = Finite(cpuPower),
            cpuTemp = Finite(cpuTemp),
            gpuPower = Finite(gpuPower),
            gpuTemp = Finite(gpuTemp),
            fans = fans.ConvertAll(f => new { f.id, f.name, rpm = f.value }),
            temps = temps.ConvertAll(t => new { t.id, t.name, c = t.value }),
            controls = controls.ConvertAll(c => new { c.id, c.name, pct = c.pct, c.controllable, c.hw, c.want, c.stuck }),
            cpu = cpuSensors.ConvertAll(s => new { s.name, s.type, value = s.value }),
            reopens = Volatile.Read(ref _reopens),
            updateMs = Volatile.Read(ref _updateMs),
            repairs = Volatile.Read(ref _repairWrites),
        };
        return JsonSerializer.Serialize(payload, JsonOpts);
    }

    private static string NullLine() => JsonSerializer.Serialize(new
    {
        cpuPower = (double?)null, cpuTemp = (double?)null, gpuPower = (double?)null, gpuTemp = (double?)null,
        fans = Array.Empty<object>(), temps = Array.Empty<object>(), controls = Array.Empty<object>(), cpu = Array.Empty<object>(),
        reopens = Volatile.Read(ref _reopens), updateMs = Volatile.Read(ref _updateMs),
    }, JsonOpts);

    /// <summary>Return a finite double or null (NaN/Infinity -> null) so the
    /// emitted JSON stays strict.</summary>
    private static double? Finite(float? value)
    {
        if (value is not { } v || float.IsNaN(v) || float.IsInfinity(v))
        {
            return null;
        }
        return v;
    }
}
