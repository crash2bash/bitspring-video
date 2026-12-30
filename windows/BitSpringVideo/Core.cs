// The player itself: bitspring_video_core.dll (crates/winhost), and the state it reports.
//
// The application tells it what the user did as short lines of text ("toggle-pause",
// "seek-to 12.5", "open C:\film.mkv") and reads back the player's state as JSON, a few times
// a second. The Mac's interface talks to the player in exactly the same way.

using System.Runtime.InteropServices;
using System.Text.Json;

namespace BitSpringVideo;

internal static class Native
{
    private const string Library = "bitspring_video_core";

    [DllImport(Library)]
    public static extern IntPtr bsv_host_create(
        [MarshalAs(UnmanagedType.LPUTF8Str)] string? settings,
        [MarshalAs(UnmanagedType.LPUTF8Str)] string? log,
        int sound);

    [DllImport(Library)]
    public static extern void bsv_host_destroy(IntPtr host);

    /// <summary>
    /// Tells Windows what this thread needs kept on. 0x80000000 "until told otherwise",
    /// 0x00000002 the display, 0x00000001 the machine.
    /// </summary>
    [DllImport("kernel32.dll")]
    public static extern uint SetThreadExecutionState(uint flags);

    /// <summary>Has the window's button in the taskbar flash once: something is wanted of the person.</summary>
    [DllImport("user32.dll")]
    public static extern int FlashWindow(IntPtr window, int invert);

    [DllImport(Library)]
    public static extern void bsv_host_resize(IntPtr host, int width, int height, float scale);

    [DllImport(Library)]
    public static extern void bsv_host_set_window(IntPtr host, IntPtr monitor, int fullscreen);

    [DllImport(Library)]
    public static extern void bsv_host_command(IntPtr host, [MarshalAs(UnmanagedType.LPUTF8Str)] string command);

    [DllImport(Library)]
    public static extern IntPtr bsv_host_state(IntPtr host);

    [DllImport(Library)]
    public static extern int bsv_host_panel(IntPtr host, out IntPtr swapchain);

    [StructLayout(LayoutKind.Sequential)]
    public struct Point
    {
        public int X, Y;
    }

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool GetCursorPos(out Point at);

    /// <summary>With 1 for <paramref name="what"/>: the mouse moved by so much.</summary>
    [DllImport("user32.dll", EntryPoint = "mouse_event")]
    public static extern void MoveMouse(uint what, int x, int y, uint data, IntPtr extra);

    [DllImport("user32.dll")]
    public static extern IntPtr SetCursor(IntPtr cursor);

    [DllImport("user32.dll")]
    public static extern IntPtr WindowFromPoint(Point at);

    [DllImport("user32.dll")]
    public static extern IntPtr GetAncestor(IntPtr window, uint which);

    [DllImport("user32.dll")]
    [return: MarshalAs(UnmanagedType.Bool)]
    public static extern bool ScreenToClient(IntPtr window, ref Point at);

    [DllImport("user32.dll")]
    public static extern IntPtr MonitorFromWindow(IntPtr window, uint flags);
}

/// <summary>How a SwapChainPanel is given the swapchain to show.</summary>
[ComImport]
[Guid("63aad0b8-7c24-40ff-85a8-640d944cc325")]
[InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
internal interface ISwapChainPanelNative
{
    [PreserveSig]
    int SetSwapChain(IntPtr swapChain);
}

/// <summary>One running player.</summary>
internal sealed class Player : IDisposable
{
    private static readonly JsonSerializerOptions Json = new()
    {
        PropertyNameCaseInsensitive = true,
        IncludeFields = true,
    };

    private IntPtr host;
    private string lastJson = "";
    private PlayerState last = new();

    public Player(string? settings, string? log, bool sound)
    {
        host = Native.bsv_host_create(settings, log, sound ? 1 : 0);
    }

    public void Send(string command)
    {
        if (host != IntPtr.Zero) Native.bsv_host_command(host, command);
    }

    public void Resize(int width, int height, float scale)
    {
        if (host != IntPtr.Zero) Native.bsv_host_resize(host, width, height, scale);
    }

    public void SetWindow(IntPtr monitor, bool fullscreen)
    {
        if (host != IntPtr.Zero) Native.bsv_host_set_window(host, monitor, fullscreen ? 1 : 0);
    }

    /// <summary>The player's state now. The same object comes back while nothing has changed.</summary>
    public PlayerState State()
    {
        if (host == IntPtr.Zero) return last;
        var json = Marshal.PtrToStringUTF8(Native.bsv_host_state(host)) ?? "";
        if (json.Length == 0 || json == lastJson) return last;
        try
        {
            last = JsonSerializer.Deserialize<PlayerState>(json, Json) ?? last;
            lastJson = json;
        }
        catch (JsonException)
        {
            // An unreadable state leaves the last good one in place.
        }
        return last;
    }

    /// <summary>What to do with the video panel: 0 nothing, 1 show this swapchain, 2 show nothing.</summary>
    public int Panel(out IntPtr swapchain)
    {
        swapchain = IntPtr.Zero;
        return host == IntPtr.Zero ? 0 : Native.bsv_host_panel(host, out swapchain);
    }

    public void Dispose()
    {
        if (host != IntPtr.Zero) Native.bsv_host_destroy(host);
        host = IntPtr.Zero;
    }
}

// The state, as crates/player/src/ui.rs writes it. Keep the two in step.
// The fields are filled in from JSON, which the compiler cannot see.
#pragma warning disable CS0649

internal sealed class PlayerState
{
    public string? File;
    /// <summary>Its whole path.</summary>
    public string? Path;
    /// <summary>Files played lately, for when nothing is open.</summary>
    public List<RecentInfo> Recent = new();
    public string? Error;
    public double Position;
    public double Duration;
    public bool Paused;
    public bool Ended;
    /// <summary>Where this file was picked up from, for the few seconds the note about it shows.</summary>
    public double? ResumedFrom;
    public double Volume = 1;
    public bool Muted;
    /// <summary>How fast it plays, 1 as made.</summary>
    public double Speed = 1;
    /// <summary>Seconds subtitles are shown late (negative: early).</summary>
    public double SubtitleDelay;
    public PictureInfo Picture = new();
    /// <summary>The latest small picture made for over the seek bar.</summary>
    public ThumbnailInfo? Thumbnail;
    /// <summary>Frames saved so far, and the last one's file or why it could not be saved.</summary>
    public int SavedFrames;
    public string? SavedFrame;
    public string? SavedFrameError;
    public bool Fullscreen;
    public string Mode = "auto";
    public VideoInfo? Video;
    public SignalInfo? Signal;
    public SoundInfo? Sound;
    public List<TrackInfo> AudioTracks = new();
    public List<TrackInfo> SubtitleTracks = new();
    public int? AudioTrack;
    public int? SubtitleTrack;
    /// <summary>A track of text shown at the top as well, in another language.</summary>
    public int? SecondSubtitleTrack;
    /// <summary>In order; empty when the file has fewer than two.</summary>
    public List<ChapterInfo> Chapters = new();
    /// <summary>The chapter playing, by its place in Chapters.</summary>
    public int? Chapter;
    /// <summary>The opening or the credits playing, while the button to skip them is offered.</summary>
    public SkipInfo? Skip;
    /// <summary>What was just skipped by itself ("opening", "credits"), while the way back is offered.</summary>
    public string? Skipped;
    /// <summary>dB the file plays louder by (negative: quieter) to even it out with others, once measured; and whether it is being measured.</summary>
    public double? LevelGain;
    public bool LevelMeasuring;
    /// <summary>The sleep timer, while it runs.</summary>
    public SleepInfo? Sleep;
    public DisplayInfo Display = new();
    public SettingsInfo Settings = new();
    /// <summary>What plays after what: the folder's videos, or a playlist.</summary>
    public QueueInfo? Queue;
    /// <summary>Films shared with the person's television (see <c>sharing.rs</c>).</summary>
    public SharingInfo? Sharing;

    public bool IsPlaying => File != null && !Paused && !Ended;

    /// <summary>
    /// The chapter at this time, by its place in Chapters. Like the player, a time just short
    /// of a chapter's start counts as in it.
    /// </summary>
    public int? ChapterAt(double seconds)
    {
        var at = Chapters.FindLastIndex(c => c.Start <= seconds + 0.4);
        return at < 0 ? null : at;
    }
    public bool IsHdrSource => Video != null && Video.Transfer != "SDR";

    /// <summary>Brightest level the content claims, cd/m².</summary>
    public double? ContentPeak => Video?.MaxCll ?? Video?.MasteringMax;

    /// <summary>The file is Dolby Vision and is shown as such, not as the plain signal it also is.</summary>
    public bool PlaysAsDolbyVision =>
        // What reached the screen, once something has; until then, what was asked for.
        Video?.DolbyVision != null && (Signal?.DolbyVision ?? (Video.BaseLayer == null || Settings.DolbyVision));

    public string FormatName
    {
        get
        {
            if (Video == null) return "";
            if (PlaysAsDolbyVision) return "Dolby Vision";
            if (Signal?.Hdr10Plus == true) return "HDR10+";
            return Video.Transfer switch { "PQ" => "HDR10", "HLG" => "HLG", _ => "SDR" };
        }
    }

    /// <summary>
    /// The one judgement the interface makes: is the picture shown as it was mastered, or
    /// changed to fit the display.
    /// </summary>
    public Treatment? Treatment
    {
        get
        {
            if (Video == null || Signal == null) return null;
            if (Video.Transfer == "SDR")
                return Signal.OutputTransfer == "SDR" ? new Treatment(TreatmentKind.AsIs)
                    : Signal.RtxHdr == "on" ? new Treatment(TreatmentKind.MadeHdr)
                    : new Treatment(TreatmentKind.Raised);
            if (Signal.OutputTransfer == "SDR") return new Treatment(TreatmentKind.ToSdr);
            if (Signal.Passthrough) return new Treatment(TreatmentKind.PassedThrough);
            if (ContentPeak is double peak && peak > Signal.OutputPeak * 1.05)
                return new Treatment(TreatmentKind.Mapped, Signal.OutputPeak);
            return new Treatment(TreatmentKind.AsMastered);
        }
    }
}

internal enum TreatmentKind { AsIs, AsMastered, PassedThrough, Mapped, ToSdr, Raised, MadeHdr }

internal readonly record struct Treatment(TreatmentKind Kind, double To = 0)
{
    /// <summary>Untouched pictures are brass; changed ones violet.</summary>
    public bool Untouched => Kind is TreatmentKind.AsIs or TreatmentKind.AsMastered or TreatmentKind.PassedThrough;
}

internal sealed class VideoInfo
{
    public string Codec = "";
    public int Width;
    public int Height;
    public int BitDepth;
    public double Fps;
    public string Primaries = "";
    public string Transfer = "SDR";
    public double? MasteringMin;
    public double? MasteringMax;
    public double? MaxCll;
    public string? DolbyVision;
    /// <summary>
    /// What a Dolby Vision file is without its metadata ("HDR10", "HLG", "SDR"), when it can
    /// be played that way.
    /// </summary>
    public string? BaseLayer;
    public bool EnhancementLayer;
    public bool Hardware;
}

internal sealed class SignalInfo
{
    public bool DolbyVision;
    public bool Hdr10Plus;
    public double ScenePeak;
    public string OutputTransfer = "SDR";
    public string OutputPrimaries = "";
    public int OutputBits;
    public double OutputPeak;
    public bool Passthrough;
    /// <summary>The picture on screen was doubled by the neural network before being fitted to the
    /// window, or enlarged by NVIDIA's (then RtxUpscaling is "on").</summary>
    public bool Upscaled;
    /// <summary>What NVIDIA's driver does to the picture: "off" (not asked for, or nothing for it to
    /// do), "on", "refused" (asked for, and the driver leaves pictures as they are).</summary>
    public string RtxUpscaling = "off";
    public string RtxHdr = "off";
    /// <summary>The network was switched off for this video: the graphics card did not keep up with it.</summary>
    public bool UpscalingSlow;
    /// <summary>Frames in between: "off", "on", "unsuited" (not for this video), "slow" (given up),
    /// "unavailable" (the method does not run on this machine).</summary>
    public string InBetween = "off";
    /// <summary>For "smooth": at every which refresh of the display a picture is drawn anew.</summary>
    public int InBetweenEvery = 1;
    /// <summary>The video is interlaced; its fields are made whole before they are shown.</summary>
    public bool Interlaced;
}

internal sealed class SoundInfo
{
    public string Codec = "";
    public string Profile = "";
    public string Layout = "";
    public string Language = "";
    public int SampleRate;
    public int Channels;
    public string Device = "";
    public int DeviceRate;
    public int DeviceChannels;
}

internal sealed class TrackInfo
{
    public int Id;
    public string Codec = "";
    public string Profile = "";
    public string Language = "";
    public string Title = "";
    public string Layout = "";
    public bool Forced;
    public bool HearingImpaired;
    public bool Pictures;
}

internal sealed class RecentInfo
{
    public string Name = "";
    public string Path = "";
    /// <summary>Where it was stopped, 0 once watched to the end; and how long it is.</summary>
    public double Position;
    public double Duration;
}

internal sealed class PictureInfo
{
    /// <summary>Width over height it is shown at; 0 for its own.</summary>
    public double Shape;
    /// <summary>The shape it is cut down to; 0 for none.</summary>
    public double Cut;
    public bool Fill;
}

internal sealed class ThumbnailInfo
{
    public double At;
    public string Path = "";
}

internal sealed class ChapterInfo
{
    /// <summary>Seconds from the start.</summary>
    public double Start;
    /// <summary>Empty when the file gives it none.</summary>
    public string Title = "";
}

internal sealed class DisplayInfo
{
    public string Name = "";
    public string Hdr = "unsupported";
    public double Peak;
    public double? Min;
    public double Headroom = 1;
    public bool PeakKnown;
}

/// <summary>Films shared with the person's television over the home network.</summary>
internal sealed class SharingInfo
{
    /// <summary>The person wants it on; <see cref="Serving"/> says whether it is.</summary>
    public bool On;
    public bool Serving;
    /// <summary>What this computer is listed as on a television.</summary>
    public string Name = "";
    public List<SharedFolder> Folders = new();
    public List<SharedTelevision> Televisions = new();
    /// <summary>A television is asking to be let in.</summary>
    public SharingAsking? Asking;
    /// <summary>A television is reading a film, or was a little while ago.</summary>
    public bool KeepAwake;
    public string? Error;

    public bool Watching => Televisions.Any(t => t.Watching);

    /// <summary>Everything the panel shows, in a line: it is drawn again when this changes.</summary>
    public string Shown =>
        $"{On}|{Serving}|{Name}|{Error}|{Asking?.Name}|{Asking?.Code}|" +
        string.Join(",", Folders.Select(f => f.Path + (f.Missing ? "?" : ""))) + "|" +
        string.Join(",", Televisions.Select(t => t.Id + t.Name + (t.Watching ? "!" : "")));
}

internal sealed class SharedFolder
{
    public string Name = "";
    public string Path = "";
    /// <summary>Not there now (its disk is not plugged in), so not served.</summary>
    public bool Missing;
}

internal sealed class SharedTelevision
{
    public string Id = "";
    public string Name = "";
    public bool Watching;
}

internal sealed class SharingAsking
{
    public string Name = "";
    /// <summary>The code the television says it shows.</summary>
    public string Code = "";
}

internal sealed class SettingsInfo
{
    public double? DisplayPeak;
    public double ReportedPeak;
    public string Quality = "high";
    /// <summary>"off", "faithful", "restoring": a neural network doubles pictures smaller than the
    /// window; "rtx": NVIDIA's driver enlarges them.</summary>
    public string Upscaling = "off";
    /// <summary>SDR on a display that is in HDR: "off", its highlights raised ("subtle", "standard",
    /// "vivid"), or "rtx", made HDR by NVIDIA's driver.</summary>
    public string AutoHdr = "off";
    /// <summary>Which of the two "rtx" this graphics card and its driver have.</summary>
    public bool RtxUpscalingOffered;
    public bool RtxHdrOffered;
    /// <summary>"off", or "smooth": every refresh of the display between two pictures shows the picture
    /// of its own moment; and which ways this build has.</summary>
    public string Interpolation = "off";
    /// <summary>How far those pictures follow the movement, 0 to 1.</summary>
    public double Smoothness = 1;
    public List<string> Interpolations = new();
    public bool HardwareDecoding = true;
    /// <summary>A file that is both Dolby Vision and a plain signal is played as Dolby Vision.</summary>
    public bool DolbyVision = true;
    public double SubtitleScale = 1;
    public double SubtitleNits = 203;
    /// <summary>Plain text subtitles: "white" or "yellow", on an "outline" or a "box".</summary>
    public string SubtitleColor = "white";
    public string SubtitleBackground = "outline";
    /// <summary>Percent of the picture's height above the bottom.</summary>
    public double SubtitleHeight;
    /// <summary>Text in the black bar below a picture wider than the window.</summary>
    public bool SubtitleInBars = true;
    /// <summary>The picture's brightness, contrast and saturation, -100 to 100, 0 as made.</summary>
    public double PictureBrightness;
    public double PictureContrast;
    public double PictureSaturation;
    public string SubtitleLanguage = "";
    public string AudioLanguage = "";
    public double AudioDelay;
    /// <summary>When a file ends, the next one of its series or its playlist starts by itself.</summary>
    public bool AutoNext = true;
    /// <summary>Loud passages brought down towards the speech, for listening late or quietly.</summary>
    public bool NightMode;
    /// <summary>Every file played at about the same loudness.</summary>
    public bool LevelLoudness = true;
    /// <summary>5.1 folded down to stereo with the voices louder.</summary>
    public bool ClearSpeech;
    /// <summary>Every action and its key ("" for none), with the key it has unless changed.</summary>
    public List<KeyBinding> Keys = new();
    /// <summary>At an episode's opening and credits: "button", "auto" (skipped as they begin), "off".</summary>
    public string SkipSegments = "button";
    /// <summary>The sound output chosen, by its id; empty for the system's own. Its name is kept for while it is not connected.</summary>
    public string SoundDevice = "";
    public string SoundDeviceName = "";
    public List<OutputDevice> SoundDevices = new();
    /// <summary>What the system sends sound to now.</summary>
    public string? SystemDevice;

    /// <summary>The chosen output is not among those connected.</summary>
    public bool SoundDeviceMissing => SoundDevice.Length > 0 && !SoundDevices.Any(d => d.Id == SoundDevice);
}

/// <summary>The sleep timer: playback stops after the file playing ("end") or at a time ("time").</summary>
internal sealed class SleepInfo
{
    public string Kind = "time";
    /// <summary>Whole seconds left.</summary>
    public double Left;
}

/// <summary>The opening or the credits playing now, which a button skips.</summary>
internal sealed class SkipInfo
{
    /// <summary>"opening" or "credits".</summary>
    public string Kind = "";
    /// <summary>"skip" past it, or on to the "next" episode: nothing of this one is left after it.</summary>
    public string Action = "skip";
    /// <summary>Whole seconds left of it.</summary>
    public double Left;
}

/// <summary>An action and the key that does it, by the key's name ("Space", "F", "Comma").</summary>
internal sealed class KeyBinding
{
    public string Action = "";
    public string Key = "";
    public string Usual = "";
}

/// <summary>A sound output the system offers.</summary>
internal sealed class OutputDevice
{
    public string Id = "";
    public string Name = "";
}

internal sealed class QueueItem
{
    /// <summary>What to call it in the list: its name without what it shares with its neighbours.</summary>
    public string Label = "";
    public string Name = "";
    /// <summary>How far it has been watched: 1 to the end, a share while under way; null if hardly.</summary>
    public double? Progress;
}

internal sealed class QueueInfo
{
    /// <summary>"folder" or "playlist".</summary>
    public string Kind = "folder";
    /// <summary>The folder's name or the playlist's; empty for a list not saved yet.</summary>
    public string Name = "";
    /// <summary>A playlist changed since it was read or saved.</summary>
    public bool Unsaved;
    public int? Current;
    /// <summary>Whether the next file starts by itself when this one ends.</summary>
    public bool Continues;
    public List<QueueItem> Items = new();

    public bool IsPlaylist => Kind == "playlist";
    public bool HasNext => (Current ?? Items.Count) + 1 < Items.Count;
    public bool HasPrevious => (Current ?? 0) > 0;

    /// <summary>Everything the list's panel shows, as one text: it is drawn again when this changes.</summary>
    public string Shown =>
        $"{Kind}|{Name}|{Unsaved}|{Current}|{Continues}|"
        + string.Join("|", Items.Select(i => $"{i.Name}:{Math.Round(i.Progress ?? -1, 2)}"));
}
