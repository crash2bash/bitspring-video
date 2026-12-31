// What gives way when the window is too narrow for all of it. The bar under the picture puts
// things away in its "…" menu, by the Mac's rules (Transport in crates/player/macos/Overlay.swift);
// in the row along the top the name of the file is cut shorter.

using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using static BitSpringVideo.Words;
using MenuItems = System.Collections.Generic.IList<Microsoft.UI.Xaml.Controls.MenuFlyoutItemBase>;

namespace BitSpringVideo;

public sealed partial class MainWindow
{
    private enum Extra { Volume, Sleep, Chapters, Picture, Sound, Speed, Subtitles, Fullscreen, Mute, Queue }

    /// <summary>
    /// The order the bar gives things up in, first to go first. The volume's slider has no place
    /// in a menu and simply steps out; the speaker beside it stays a while longer. Full screen goes
    /// before it: a double-click on the picture does the same.
    /// </summary>
    private static readonly Extra[] FoldOrder =
    {
        Extra.Volume, Extra.Sleep, Extra.Chapters, Extra.Picture, Extra.Sound,
        Extra.Speed, Extra.Subtitles, Extra.Fullscreen, Extra.Mute, Extra.Queue,
    };

    /// <summary>The order they are listed in the menu: what is reached for most, first.</summary>
    private static readonly Extra[] MoreOrder =
    {
        Extra.Queue, Extra.Subtitles, Extra.Sound, Extra.Mute, Extra.Chapters,
        Extra.Speed, Extra.Sleep, Extra.Picture, Extra.Fullscreen,
    };

    /// <summary>
    /// The seek bar's least width. Below it a click lands too far from where it was aimed, so the
    /// other things give way instead.
    /// </summary>
    private const double SeekRoom = 140;

    private readonly HashSet<Extra> folded = new();
    private string foldedFor = "";

    private FrameworkElement[] Pieces(Extra extra) => extra switch
    {
        Extra.Volume => new FrameworkElement[] { Volume },
        Extra.Sleep => new FrameworkElement[] { SleepButton },
        Extra.Chapters => new FrameworkElement[] { ChaptersButton },
        Extra.Picture => new FrameworkElement[] { PictureButton },
        Extra.Sound => new FrameworkElement[] { SoundButton },
        Extra.Speed => new FrameworkElement[] { SpeedButton },
        Extra.Subtitles => new FrameworkElement[] { SubtitlesButton },
        Extra.Fullscreen => new FrameworkElement[] { FullscreenButton },
        Extra.Mute => new FrameworkElement[] { MuteButton },
        _ => new FrameworkElement[] { PreviousButton, NextButton },
    };

    /// <summary>Whether this file has the thing at all: chapters, subtitles, a choice of sound.</summary>
    private static bool Has(PlayerState s, Extra extra) => extra switch
    {
        Extra.Volume or Extra.Mute => s.Sound != null,
        Extra.Queue => s.Queue != null && s.Queue.Items.Count > 1,
        Extra.Chapters => s.Chapters.Count > 0,
        Extra.Subtitles => s.SubtitleTracks.Count > 0,
        // More than one track to choose from, or one that is not playing (a sound file beside
        // the video that could not be put on by itself).
        Extra.Sound => s.AudioTracks.Count > 1 || s.AudioTracks.Any(t => t.Id != s.AudioTrack),
        _ => true,
    };

    /// <summary>
    /// Show what the file has and the window has room for, and put the rest away in the menu.
    /// Measured again only when the window or what is to be shown has changed.
    /// </summary>
    private void FoldBar(PlayerState s)
    {
        var room = Math.Min(Transport.MaxWidth, Root.ActualWidth - Transport.Margin.Left - Transport.Margin.Right)
            - Transport.Padding.Left - Transport.Padding.Right;
        if (room <= 0 || Chrome.Visibility != Visibility.Visible) return;
        var has = FoldOrder.Where(extra => Has(s, extra)).ToList();
        // The times change every second, and their width only with their length.
        var key = $"{room:0}|{string.Join(",", has)}|{Elapsed.Text.Length}|{DurationText.Text.Length}|{SpeedText.Text}|{SleepText.Text}";
        if (key == foldedFor) return;
        foldedFor = key;

        var widths = has.ToDictionary(extra => extra, extra => Pieces(extra).Sum(Wanted));
        var more = Wanted(MoreButton);
        var total = Wanted(PlayButton) + Wanted(Elapsed) + Wanted(DurationButton)
            + SeekRoom + SeekPlace.Margin.Left + SeekPlace.Margin.Right + widths.Values.Sum();
        // Before the bar has been drawn once its pieces have no width: looked at again then.
        if (more <= MoreButton.Margin.Left) foldedFor = "";

        folded.Clear();
        foreach (var extra in FoldOrder)
        {
            if (total + (InMenu().Any() ? more : 0) <= room) break;
            if (widths.TryGetValue(extra, out var width))
            {
                folded.Add(extra);
                total -= width;
            }
        }

        foreach (var extra in FoldOrder)
        {
            var shown = widths.ContainsKey(extra) && !folded.Contains(extra) ? Visibility.Visible : Visibility.Collapsed;
            foreach (var piece in Pieces(extra)) piece.Visibility = shown;
        }
        MoreButton.Visibility = InMenu().Any() ? Visibility.Visible : Visibility.Collapsed;
    }

    /// <summary>The most of a file's name that is shown, and the least that still says something.</summary>
    private const double NameMost = 380, NameLeast = 90;

    private string toppedFor = "";

    /// <summary>
    /// The name of the file and its place among the others start at the left, the signal at the
    /// right, and they must not meet. First the name is cut shorter; when little of it is left the
    /// signal says its format alone, then is a dot; last the name goes, and its key stays.
    /// </summary>
    private void FitTop()
    {
        if (Root.ActualWidth <= 0 || Chrome.Visibility != Visibility.Visible) return;
        var key = $"{Root.ActualWidth:0}|{TitleText.Text}|{QueueText.Text}|{SignalPill.Visibility}|{SignalFormat.Text}|{SignalTreatment.Text}";
        if (key == toppedFor) return;
        toppedFor = key;
        // What is cut away is still said by a screen reader.
        AutomationProperties.SetName(TitleButton, TitleText.Text);
        AutomationProperties.SetName(SignalButton, $"{SignalFormat.Text} {SignalTreatment.Text}".Trim());

        foreach (var text in new[] { TitleText, SignalFormat, SignalTreatment }) text.Visibility = Visibility.Visible;
        TitleText.MaxWidth = NameMost;
        var name = Across(TitleText);
        // All that is not the name itself: its key, the list's, and the space between and around.
        var rest = Across(TitlePill) - name + NameRow.Spacing + Across(QueuePill)
            + NameRow.Margin.Left + NameRow.Spacing + SignalPill.Margin.Right;
        // Before it has been drawn once nothing has a width: looked at again then.
        if (name <= 0 && TitleText.Text.Length > 0) toppedFor = "";

        double Left() => Root.ActualWidth - rest - Across(SignalPill);
        var enough = Math.Min(name, NameLeast);
        if (Left() < enough) SignalTreatment.Visibility = Visibility.Collapsed;
        if (Left() < enough) SignalFormat.Visibility = Visibility.Collapsed;
        var left = Left();
        if (left < Math.Min(name, NameLeast / 3)) TitleText.Visibility = Visibility.Collapsed;
        else TitleText.MaxWidth = Math.Min(NameMost, left);
    }

    /// <summary>The width something would take as it is now, without the space around it.</summary>
    private static double Across(FrameworkElement piece)
    {
        piece.Measure(new Windows.Foundation.Size(double.PositiveInfinity, double.PositiveInfinity));
        return Math.Max(0, piece.DesiredSize.Width - piece.Margin.Left - piece.Margin.Right);
    }

    /// <summary>What is put away and has a place in the menu, in the menu's order.</summary>
    private IEnumerable<Extra> InMenu() => MoreOrder.Where(folded.Contains);

    /// <summary>The width something on the bar takes when it is there, the space around it included.</summary>
    private static double Wanted(FrameworkElement piece)
    {
        piece.Visibility = Visibility.Visible;
        piece.Measure(new Windows.Foundation.Size(double.PositiveInfinity, double.PositiveInfinity));
        return piece.DesiredSize.Width;
    }

    /// <summary>What the window had no room for, each under its own name.</summary>
    private void FillMoreMenu(MenuItems menu)
    {
        menu.Clear();
        MenuFlyoutSubItem Within(string text, Action<MenuItems> fill)
        {
            var item = new MenuFlyoutSubItem { Text = text };
            fill(item.Items);
            return item;
        }
        foreach (var extra in InMenu())
        {
            switch (extra)
            {
                case Extra.Queue:
                    var before = Action(L("The one before", "Предыдущее"), "", "previous");
                    before.IsEnabled = state.Queue?.HasPrevious == true;
                    menu.Add(before);
                    var after = Action(L("The next one", "Следующее"), "", "next");
                    after.IsEnabled = state.Queue?.HasNext == true;
                    menu.Add(after);
                    menu.Add(new MenuFlyoutSeparator());
                    break;
                case Extra.Subtitles: menu.Add(Within(L("Subtitles", "Субтитры"), FillSubtitlesMenu)); break;
                case Extra.Sound: menu.Add(Within(L("Sound track", "Звуковая дорожка"), FillSoundMenu)); break;
                case Extra.Mute:
                    var mute = new ToggleMenuFlyoutItem { Text = L("Mute", "Без звука"), IsChecked = state.Muted };
                    mute.Click += (_, _) => player.Send("toggle-mute");
                    menu.Add(mute);
                    break;
                case Extra.Chapters: menu.Add(Within(L("Chapters", "Главы"), FillChaptersMenu)); break;
                case Extra.Speed: menu.Add(Within(L("Speed", "Скорость"), FillSpeedMenu)); break;
                case Extra.Sleep: menu.Add(Within(SleepNote(state.Sleep), FillSleepMenu)); break;
                case Extra.Picture: menu.Add(Within(L("Picture", "Картинка"), FillPictureMenu)); break;
                case Extra.Fullscreen:
                    var full = new MenuFlyoutItem { Text = IsFullscreen ? L("Leave full screen", "Выйти из полного экрана") : L("Full screen", "На весь экран") };
                    full.Click += (_, _) => ToggleFullscreen();
                    menu.Add(full);
                    break;
            }
        }
    }
}
