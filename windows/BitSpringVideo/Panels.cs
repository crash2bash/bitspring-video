// The panels that open from the top right: what is being done to the picture, films for the
// television, and settings. Each is rebuilt from the player's state each time it opens.

using System.Diagnostics;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Shapes;
using Windows.System;
using Windows.UI;
using static BitSpringVideo.Words;

namespace BitSpringVideo;

public sealed partial class MainWindow
{
    private const double PanelWidth = 348;

    // ---- Building blocks -----------------------------------------------------------------------

    private static TextBlock Text(string text, double size = 12, bool strong = false, bool quiet = false) => new()
    {
        Text = text,
        FontSize = size,
        FontWeight = strong ? Microsoft.UI.Text.FontWeights.SemiBold : Microsoft.UI.Text.FontWeights.Normal,
        Foreground = Resource(quiet ? "QuietBrush" : "PorcelainBrush"),
        TextWrapping = TextWrapping.Wrap,
    };

    /// <summary>A label on the left, something on the right.</summary>
    private static Grid Row(string label, FrameworkElement right, string? note = null)
    {
        var grid = new Grid { ColumnSpacing = 10 };
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        var left = new StackPanel { VerticalAlignment = VerticalAlignment.Center };
        left.Children.Add(Text(label, quiet: true));
        if (note != null)
        {
            var small = Text(note, 10, quiet: true);
            small.Opacity = 0.7;
            left.Children.Add(small);
        }
        grid.Children.Add(left);
        right.VerticalAlignment = VerticalAlignment.Center;
        Grid.SetColumn(right, 1);
        grid.Children.Add(right);
        return grid;
    }

    private static StackPanel Group(string title, params UIElement[] rows)
    {
        var panel = new StackPanel { Spacing = 10 };
        panel.Children.Add(Text(title, 13, strong: true));
        foreach (var row in rows) panel.Children.Add(row);
        return panel;
    }

    /// <summary>A slider under its label, with the value written out as it moves.</summary>
    private static StackPanel SliderRow(
        string label, double value, double min, double max, double step,
        Func<double, string> text, Action<double> changed)
    {
        var shown = Text(text(value), 13);
        var slider = new Slider
        {
            Minimum = min, Maximum = max, StepFrequency = step, SmallChange = step, Value = value,
            IsThumbToolTipEnabled = false,
        };
        slider.ValueChanged += (_, e) =>
        {
            shown.Text = text(e.NewValue);
            changed(e.NewValue);
        };
        var panel = new StackPanel { Spacing = 0 };
        panel.Children.Add(Row(label, shown));
        panel.Children.Add(slider);
        return panel;
    }

    /// <summary>A few choices side by side, of which one is on.</summary>
    private static Grid Choices((string Value, string Label)[] options, string selected, Action<string> chosen)
    {
        var grid = new Grid { ColumnSpacing = 4 };
        var buttons = new List<ToggleButton>();
        var on = Math.Max(0, Array.FindIndex(options, o => o.Value == selected));
        foreach (var option in options)
        {
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            var button = new ToggleButton
            {
                Content = option.Label,
                IsChecked = buttons.Count == on,
                HorizontalAlignment = HorizontalAlignment.Stretch,
                FontSize = 12,
                Padding = new Thickness(4, 5, 4, 6),
            };
            button.Click += (_, _) =>
            {
                // Pressing the one that is on leaves it on.
                foreach (var other in buttons) other.IsChecked = ReferenceEquals(other, button);
                chosen(option.Value);
            };
            Grid.SetColumn(button, buttons.Count);
            buttons.Add(button);
            grid.Children.Add(button);
        }
        return grid;
    }

    // ---- The signal panel --------------------------------------------------------------------

    private UIElement SignalPanel(PlayerState s)
    {
        var panel = new StackPanel { Width = PanelWidth, Spacing = 12 };

        var headline = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        headline.Children.Add(new Ellipse
        {
            Width = 8, Height = 8, VerticalAlignment = VerticalAlignment.Center,
            Fill = s.Treatment == null ? Resource("QuietBrush") : live,
        });
        headline.Children.Add(Text(
            s.Treatment is Treatment t ? $"{s.FormatName}, {TreatmentShort(t)}" : s.FormatName, 15, strong: true));
        panel.Children.Add(headline);
        panel.Children.Add(Text(Explanation(s), 13, quiet: true));

        if (s.IsHdrSource) panel.Children.Add(LightRuler(s));

        var rows = new Grid { ColumnSpacing = 12, RowSpacing = 6 };
        rows.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
        rows.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        foreach (var (label, value) in SignalRows(s))
        {
            rows.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
            var row = rows.RowDefinitions.Count - 1;
            var left = Text(label, quiet: true);
            var right = Text(value);
            Grid.SetRow(left, row);
            Grid.SetRow(right, row);
            Grid.SetColumn(right, 1);
            rows.Children.Add(left);
            rows.Children.Add(right);
        }
        panel.Children.Add(rows);

        // A file that carries two versions of the picture: Dolby Vision, and the plain signal
        // its base layer is.
        if (s.Video?.BaseLayer is string baseLayer)
        {
            panel.Children.Add(Text(L("Play as", "Показывать как"), quiet: true));
            panel.Children.Add(Choices(
                new[] { ("1", "Dolby Vision"), ("0", baseLayer) },
                s.Settings.DolbyVision ? "1" : "0",
                value => player.Send("set dolbyVision " + value)));
        }

        if (s.IsHdrSource)
        {
            panel.Children.Add(Text(L("Who fits HDR to the screen", "Кто подгоняет HDR под экран"), quiet: true));
            panel.Children.Add(Choices(
                new[]
                {
                    ("auto", L("The player", "Плеер")),
                    ("passthrough", L("The display", "Дисплей")),
                    ("sdr", L("Nobody: SDR", "Никто: SDR")),
                },
                s.Mode == "tonemap" ? "auto" : s.Mode,
                mode => player.Send("mode " + mode)));
        }
        return panel;
    }

    /// <summary>One or two sentences saying, in numbers, why the picture is treated the way it is.</summary>
    private static string Explanation(PlayerState s)
    {
        var d = s.Display;
        var peak = s.ContentPeak is double p ? Nits(p) : null;
        if (s.Treatment is not Treatment t) return L("Waiting for the first frame.", "Ждём первый кадр.");
        switch (t.Kind)
        {
            case TreatmentKind.AsIs:
                return L(
                    "An SDR video is shown as SDR. Nothing is stretched to look like HDR.",
                    "SDR-видео показывается как SDR. Ничего не растягивается под HDR.");
            case TreatmentKind.Raised:
                return L(
                    "An SDR video on an HDR display: its highlights are raised, everything else keeps its brightness.",
                    "SDR-видео на HDR-экране: яркие места подняты, остальное сохраняет свою яркость.");
            case TreatmentKind.MadeHdr:
                return L(
                    "An SDR video made HDR by a neural network in the NVIDIA driver. This is its guess, not what the film's makers set.",
                    "SDR-видео переведено в HDR нейросетью из драйвера NVIDIA. Это её догадка, а не замысел авторов.");
            case TreatmentKind.AsMastered:
                return peak != null
                    ? L($"The video goes up to {peak} {NitsUnit}, this display to {Nits(d.Peak)}. Every level is shown as it was graded.",
                        $"Видео доходит до {peak} {NitsUnit}, дисплей до {Nits(d.Peak)}. Каждый уровень показан так, как его выставили при цветокоррекции.")
                    : L($"The video fits within this display's {Nits(d.Peak)} {NitsUnit}.",
                        $"Видео укладывается в {Nits(d.Peak)} {NitsUnit} этого дисплея.");
            case TreatmentKind.PassedThrough:
                return L(
                    "The video and its own metadata are sent on unchanged. Mapping to the screen is left to the display.",
                    "Видео и его метаданные передаются без изменений. Сведение под экран делает сам дисплей.");
            case TreatmentKind.Mapped:
                return L(
                    $"The video goes up to {peak ?? "?"} {NitsUnit}, this display to {Nits(t.To)}. Highlights above that are compressed scene by scene; everything below stays where it was graded.",
                    $"Видео доходит до {peak ?? "?"} {NitsUnit}, дисплей до {Nits(t.To)}. Света выше этого сжимаются по сценам; всё, что ниже, остаётся на своём месте.");
            default:
                if (d.Hdr == "off")
                    return L(
                        $"HDR is switched off for {d.Name}, so the picture is mapped down to SDR. Turn it on in Settings, System, Display.",
                        $"HDR для {d.Name} выключен в системе, поэтому картинка сводится в SDR. Включите его в Параметрах: Система, Дисплей.");
                if (s.Mode == "sdr")
                    return L("You chose SDR output: the HDR picture is mapped down.", "Выбран вывод в SDR: HDR-картинка сводится вниз.");
                return L($"{d.Name} shows SDR only, so the HDR picture is mapped down.",
                         $"{d.Name} показывает только SDR, поэтому HDR-картинка сводится вниз.");
        }
    }

    /// <summary>The driver gives RTX Video to one video at a time, of all the programs there are.</summary>
    private static string RtxRefused => L(
        "RTX is not available now: a video is playing in another program, or it is off in the NVIDIA app. The player's own way is used",
        "RTX сейчас недоступен: видео играет в другой программе или он выключен в приложении NVIDIA. Работает обычная обработка плеера");

    private static IEnumerable<(string, string)> SignalRows(PlayerState s)
    {
        if (s.Video is VideoInfo v)
        {
            var fps = v.Fps > 0 ? ", " + Trimmed(v.Fps) + L(" fps", " кадр/с") : "";
            yield return (L("Video", "Видео"),
                $"{CodecName(v.Codec)}, {v.Width} × {v.Height}, {v.BitDepth} {L("bit", "бит")}{fps}");

            var colour = $"{v.Primaries} {v.Transfer}";
            if (v.MasteringMin is double min && v.MasteringMax is double max)
                colour += L($", mastered for {Nits(min)}–{Nits(max)} {NitsUnit}", $", мастер {Nits(min)}–{Nits(max)} {NitsUnit}");
            if (v.DolbyVision != null)
            {
                colour += L($", Dolby Vision profile {v.DolbyVision}", $", Dolby Vision, профиль {v.DolbyVision}");
                if (!s.PlaysAsDolbyVision) colour += L(" (not used)", " (не используется)");
                else if (v.EnhancementLayer) colour += L(" (base layer only)", " (только базовый слой)");
            }
            yield return (L("Colour", "Цвет"), colour);
            yield return (L("Decoding", "Декодер"),
                v.Hardware ? L("The graphics card's video decoder", "Аппаратный декодер видеокарты") : L("Software", "Программный"));
            if (s.Signal?.RtxUpscaling == "on")
                yield return (L("Scaling", "Масштаб"),
                    L("Enlarged by RTX Video Super Resolution", "Увеличено через RTX Video Super Resolution"));
            else if (s.Signal?.RtxUpscaling == "refused")
                yield return (L("Scaling", "Масштаб"), RtxRefused);
            else if (s.Signal?.Upscaled == true)
            {
                var size = $"{v.Width * 2} × {v.Height * 2}";
                yield return (L("Scaling", "Масштаб"),
                    L($"Doubled to {size} by a neural network", $"Удвоено до {size} нейросетью"));
            }
            else if (s.Signal?.UpscalingSlow == true)
            {
                yield return (L("Scaling", "Масштаб"),
                    L("Without the neural network for this video: the graphics card did not keep up with it",
                      "Без нейросети для этого видео: видеокарта за ней не успевала"));
            }
            if (s.Signal?.RtxHdr == "on")
                yield return ("HDR", L("Made by RTX Video HDR", "Сделан через RTX Video HDR"));
            else if (s.Signal?.RtxHdr == "refused")
                yield return ("HDR", RtxRefused);
            var motion = s.Signal?.InBetween switch
            {
                "on" when s.Signal.InBetweenEvery > 1 => L(
                    $"Smoothed by a neural network: a picture drawn once every {s.Signal.InBetweenEvery} refreshes of the display",
                    $"Сглажено нейросетью: своя картинка на каждое {s.Signal.InBetweenEvery}-е обновление экрана"),
                "on" => L("Smoothed by a neural network: a picture drawn for every refresh of the display",
                    "Сглажено нейросетью: своя картинка на каждое обновление экрана"),
                "unsuited" => L("Not smoothed: not for this video (interlaced, or more than 30 fps)",
                    "Не сглаживается: не для этого видео (чересстрочное или больше 30 кадр/с)"),
                "slow" => L("No longer smoothed: this computer cannot keep up with it",
                    "Сглаживание отключено: этот компьютер не успевает"),
                "unavailable" => L("Not smoothed: the neural network needs a graphics card with Vulkan",
                    "Не сглаживается: нейросети нужна видеокарта с поддержкой Vulkan"),
                _ => null,
            };
            if (motion != null) yield return (L("Motion", "Движение"), motion);
            if (s.Signal?.Interlaced == true)
                yield return (L("Fields", "Поля"), L("Interlaced, made whole", "Чересстрочное, поля склеены"));
        }
        if (s.Signal is SignalInfo o)
        {
            var text = $"{o.OutputPrimaries} {o.OutputTransfer}, {o.OutputBits} {L("bit", "бит")}";
            if (o.OutputTransfer != "SDR" && o.OutputPeak > 0)
                text += L($", up to {Nits(o.OutputPeak)} {NitsUnit}", $", до {Nits(o.OutputPeak)} {NitsUnit}");
            yield return (L("Output", "Вывод"), text);
        }
        if (s.Display.Name.Length > 0)
        {
            var text = s.Display.Name + s.Display.Hdr switch
            {
                "on" => L(", HDR on", ", HDR включён"),
                "off" => L(", HDR switched off", ", HDR выключен"),
                _ => L(", SDR only", ", только SDR"),
            };
            yield return (L("Display", "Дисплей"), text);
        }
        if (s.Sound is SoundInfo a)
        {
            var text = CodecName(a.Codec);
            if (a.Profile.Contains("Atmos")) text += " Atmos";
            if (a.Profile.Contains("HD MA")) text += "-HD MA";
            yield return (L("Sound", "Звук"), $"{text} {Speakers(a.Layout)}, {Kilohertz(a.SampleRate)}");

            var device = a.Device;
            if (a.Channels > a.DeviceChannels)
                device += a.DeviceChannels == 2
                    ? L(", mixed down to stereo", ", сведено в стерео")
                    : L($", mixed down to {a.DeviceChannels} channels", $", сведено в {a.DeviceChannels} канала");
            if (a.SampleRate != a.DeviceRate)
                device += L($", resampled to {Kilohertz(a.DeviceRate)}", $", пересчитано в {Kilohertz(a.DeviceRate)}");
            yield return (L("Plays on", "Играет на"), device);
        }
    }

    /// <summary>
    /// The video's range of light against the display's, on one logarithmic scale. The bar for
    /// the video is brass where the display shows it as graded and violet where it has to be
    /// compressed. A tick marks the current scene's peak when the file says what it is.
    /// </summary>
    private static Canvas LightRuler(PlayerState s)
    {
        const double low = 0.001, high = 10000, labels = 62, width = PanelWidth;
        double X(double value) =>
            labels + (Math.Log10(Math.Clamp(value, low, high)) - Math.Log10(low)) /
            (Math.Log10(high) - Math.Log10(low)) * (width - labels);

        var canvas = new Canvas { Width = width, Height = 62 };
        void Place(FrameworkElement element, double x, double y)
        {
            Canvas.SetLeft(element, x);
            Canvas.SetTop(element, y);
            canvas.Children.Add(element);
        }
        void Bar(double from, double to, double y, Brush fill)
        {
            if (to <= from) return;
            Place(new Rectangle { Width = Math.Max(X(to) - X(from), 2), Height = 8, RadiusX = 4, RadiusY = 4, Fill = fill }, X(from), y);
        }

        // Decade lines, with a figure under a few of them.
        var line = new SolidColorBrush(Color.FromArgb(36, 0xE8, 0xED, 0xEA));
        for (var exponent = -3; exponent <= 4; exponent++)
            Place(new Rectangle { Width = 1, Height = 40, Fill = line }, X(Math.Pow(10, exponent)), 0);
        foreach (var (value, text) in new[] { (0.01, "0.01"), (1.0, "1"), (100.0, "100"), (10000.0, "10 000") })
        {
            var figure = Text(text, 11, quiet: true);
            figure.TextWrapping = TextWrapping.NoWrap;
            figure.Width = 60;
            figure.TextAlignment = value >= high ? TextAlignment.Right : TextAlignment.Center;
            Place(figure, value >= high ? X(value) - 60 : X(value) - 30, 44);
        }
        Place(Text(NitsUnit, 11, quiet: true), 0, 44);

        // The video.
        var contentMin = s.Video?.MasteringMin ?? 0.005;
        var contentMax = s.ContentPeak ?? 1000;
        var limit = s.Treatment is Treatment t
            ? t.Kind == TreatmentKind.Mapped ? t.To : t.Kind == TreatmentKind.ToSdr ? 203 : double.PositiveInfinity
            : double.PositiveInfinity;
        Place(Text(L("Video", "Видео"), 11), 0, 2);
        Bar(contentMin, Math.Min(contentMax, limit), 6, Resource("BrassBrush"));
        if (contentMax > limit) Bar(limit, contentMax, 6, Resource("VioletBrush"));
        if (s.Signal is { ScenePeak: > 0 } signal)
            Place(new Rectangle { Width = 2, Height = 16, Fill = Resource("PorcelainBrush") }, X(signal.ScenePeak), 2);

        // The display.
        var displayMax = s.Display.Hdr == "on" ? s.Display.Peak : 203;
        Place(Text(L("Display", "Дисплей"), 11), 0, 22);
        Bar(s.Display.Min ?? 0.05, displayMax, 26, new SolidColorBrush(Color.FromArgb(107, 0xE8, 0xED, 0xEA)));
        return canvas;
    }

    // ---- The television -----------------------------------------------------------------------

    /// <summary>
    /// Films for the person's television: one switch, the folders shared, the televisions let
    /// in, and, when a television asks to be let in, its name and the code it shows. That code
    /// is the one large thing here: the same four figures, at the same moment, on two screens.
    /// Nothing is coloured: colour means the signal, and this is not about one.
    /// </summary>
    private UIElement TelevisionPanel(PlayerState s)
    {
        var sharing = s.Sharing ?? new SharingInfo();
        void Set(string key, string value)
        {
            player.Send($"set {key} {value}");
            RefreshTelevision();
        }
        Button Plain(string text, Action press)
        {
            var button = new Button
            {
                Content = text,
                FontSize = 12,
                Padding = new Thickness(12, 4, 12, 5),
                CornerRadius = new CornerRadius(13),
                HorizontalAlignment = HorizontalAlignment.Left,
            };
            button.Click += (_, _) => press();
            return button;
        }

        var panel = new StackPanel { Width = PanelWidth, Spacing = 18 };
        panel.Children.Add(Text(L("On the television", "На телевизоре"), 15, strong: true));

        if (sharing.Asking is SharingAsking asking)
        {
            var question = new StackPanel { Spacing = 10 };
            question.Children.Add(Text(
                L($"\"{asking.Name}\" asks to be let in", $"«{asking.Name}» просит доступ"), 13, strong: true));
            var code = new TextBlock
            {
                Text = asking.Code,
                FontFamily = new FontFamily("Bahnschrift"),
                FontStretch = Windows.UI.Text.FontStretch.Condensed,
                FontWeight = Microsoft.UI.Text.FontWeights.SemiBold,
                FontSize = 44,
                CharacterSpacing = 220,
                Foreground = Resource("PorcelainBrush"),
            };
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(code, string.Join(" ", asking.Code.ToCharArray()));
            question.Children.Add(code);
            question.Children.Add(Text(
                L("Is this the code on the television's screen? Then it is yours.",
                  "Этот код сейчас на экране телевизора? Значит, телевизор ваш."), 12, quiet: true));
            // The one solid thing in the panel, as the key that skips an opening is over a film.
            var letIn = new Button
            {
                Content = L("Let it in", "Пустить"),
                FontSize = 13,
                FontWeight = Microsoft.UI.Text.FontWeights.SemiBold,
                Padding = new Thickness(18, 6, 18, 7),
                CornerRadius = new CornerRadius(16),
            };
            foreach (var key in new[] { "ButtonBackground", "ButtonBackgroundPointerOver", "ButtonBackgroundPressed" })
                letIn.Resources[key] = Resource("PorcelainBrush");
            foreach (var key in new[] { "ButtonForeground", "ButtonForegroundPointerOver", "ButtonForegroundPressed" })
                letIn.Resources[key] = Resource("SlateBrush");
            letIn.Click += (_, _) =>
            {
                player.Send("share-answer yes");
                RefreshTelevision();
            };
            var refuse = new Button
            {
                Content = L("Refuse", "Отказать"),
                FontSize = 13,
                Padding = new Thickness(16, 6, 16, 7),
                CornerRadius = new CornerRadius(16),
            };
            refuse.Click += (_, _) =>
            {
                player.Send("share-answer no");
                RefreshTelevision();
            };
            var answers = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8, Margin = new Thickness(0, 2, 0, 0) };
            answers.Children.Add(letIn);
            answers.Children.Add(refuse);
            question.Children.Add(answers);
            panel.Children.Add(question);
        }

        var share = new ToggleSwitch { IsOn = sharing.On, OnContent = "", OffContent = "", MinWidth = 0 };
        share.Toggled += (_, _) =>
        {
            player.Send($"set shareOn {(share.IsOn ? "1" : "0")}");
            // Switched on with nothing to show: the next thing wanted is a folder.
            if (share.IsOn && sharing.Folders.Count == 0)
            {
                televisionFlyout.Hide();
                _ = ChooseSharedFolder();
            }
            else
            {
                RefreshTelevision();
            }
        };
        var first = new StackPanel { Spacing = 8 };
        var switchRow = Row(L("Let the television watch", "Показывать фильмы телевизору"), share);
        if (switchRow.Children[0] is StackPanel label && label.Children[0] is TextBlock words)
        {
            words.FontSize = 13;
            words.FontWeight = Microsoft.UI.Text.FontWeights.SemiBold;
            words.Foreground = Resource("PorcelainBrush");
        }
        first.Children.Add(switchRow);
        if (sharing.Error is string error)
        {
            var failed = Text(L($"It could not be started: {error}", $"Не удалось начать: {error}"), 11);
            failed.Foreground = new SolidColorBrush(Color.FromArgb(255, 0xE5, 0x62, 0x5E));
            first.Children.Add(failed);
        }
        else
        {
            first.Children.Add(Text(
                !sharing.On
                    ? L("A television on the same network, running BitSpring Video, plays films from the folders you choose here.",
                        "Телевизор в той же сети, на котором открыт BitSpring Video, играет фильмы из папок, выбранных здесь.")
                    : L($"The television sees this computer as \"{sharing.Name}\", for as long as the player is open.",
                        $"Телевизор видит этот компьютер как «{sharing.Name}», пока плеер открыт."),
                11, quiet: true));
        }
        panel.Children.Add(first);

        var folders = new List<UIElement>();
        if (sharing.Folders.Count == 0)
            folders.Add(Text(
                L("Add a folder of films: without one the television has nothing to show.",
                  "Добавьте папку с фильмами: без неё телевизору нечего показать."), 11, quiet: true));
        foreach (var folder in sharing.Folders)
        {
            var remove = new Button
            {
                Content = new FontIcon { Glyph = "\uE711", FontSize = 9 },
                Width = 24,
                Height = 24,
                Padding = new Thickness(0),
                CornerRadius = new CornerRadius(12),
            };
            Tip(remove, L("Stop sharing this folder", "Больше не показывать эту папку"));
            Microsoft.UI.Xaml.Automation.AutomationProperties.SetName(
                remove, L($"Stop sharing {folder.Name}", $"Больше не показывать «{folder.Name}»"));
            var path = folder.Path;
            remove.Click += (_, _) => Set("shareRemove", path);
            var row = Row(
                folder.Name, remove,
                folder.Missing ? L("Not found. Is its disk connected?", "Не найдена. Подключён ли её диск?") : folder.Path);
            if (row.Children[0] is StackPanel names)
            {
                foreach (var line in names.Children.OfType<TextBlock>())
                {
                    line.TextWrapping = TextWrapping.NoWrap;
                    line.TextTrimming = TextTrimming.CharacterEllipsis;
                }
                if (names.Children[0] is TextBlock name) name.Foreground = Resource("PorcelainBrush");
                names.Opacity = folder.Missing ? 0.7 : 1;
            }
            Tip(row, folder.Path);
            folders.Add(row);
        }
        folders.Add(Plain(L("Add a folder…", "Добавить папку…"), () =>
        {
            televisionFlyout.Hide();
            _ = ChooseSharedFolder();
        }));
        panel.Children.Add(Group(L("Folders", "Папки"), folders.ToArray()));

        if (sharing.On)
        {
            var televisions = new List<UIElement>();
            if (sharing.Televisions.Count == 0)
                televisions.Add(Text(
                    L("Open BitSpring Video on the television: this computer appears there by itself. The first time, the television shows a code and you are asked here whether to let it in.",
                      "Откройте BitSpring Video на телевизоре: этот компьютер появится там сам. В первый раз телевизор покажет код, а здесь спросят, пускать ли его."),
                    11, quiet: true));
            foreach (var television in sharing.Televisions)
            {
                var id = television.Id;
                var forget = Plain(L("Forget", "Забыть"), () =>
                {
                    player.Send("share-forget " + id);
                    RefreshTelevision();
                });
                Tip(forget, L("It will have to ask to be let in again", "Ему придётся просить доступ заново"));
                var row = Row(television.Name, forget, television.Watching ? L("watching now", "смотрит сейчас") : null);
                if (row.Children[0] is StackPanel names && names.Children[0] is TextBlock name)
                    name.Foreground = Resource("PorcelainBrush");
                televisions.Add(row);
            }
            panel.Children.Add(Group(L("Televisions", "Телевизоры"), televisions.ToArray()));
        }

        panel.Children.Add(Text(
            L("For a home network: what is sent is not encrypted. Only videos and the subtitle and sound files beside them are read from these folders, and nothing is written. The first time, Windows may ask whether to let the player be reached on private networks.",
              "Для домашней сети: передача не шифруется. Из этих папок читаются только видео и лежащие рядом субтитры и звуковые дорожки; ничего не записывается. В первый раз Windows может спросить, разрешить ли плееру доступ в частных сетях."),
            11, quiet: true));

        return new ScrollViewer
        {
            Content = panel,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            MaxHeight = Math.Max(240, Root.ActualHeight - 128),
        };
    }

    // ---- Settings ----------------------------------------------------------------------------

    private UIElement SettingsPanel(PlayerState s)
    {
        var settings = s.Settings;
        void Set(string key, string value) => player.Send($"set {key} {value}");

        var panel = new StackPanel { Width = PanelWidth, Spacing = 18 };
        panel.Children.Add(Text(L("Settings", "Настройки"), 15, strong: true));

        // The display's peak: brightness is judged in ratios, so the slider moves in them too.
        const double low = 200, high = 4000;
        var peak = settings.DisplayPeak ?? Math.Max(settings.ReportedPeak, low);
        var peakRow = SliderRow(
            L("Display peak", "Пик дисплея"),
            Math.Log(Math.Clamp(peak, low, high) / low) / Math.Log(high / low), 0, 1, 0.001,
            position => $"{Nits(Math.Round(low * Math.Pow(high / low, position) / 10) * 10)} {NitsUnit}",
            position => Set("displayPeak", Number(Math.Round(low * Math.Pow(high / low, position) / 10) * 10)));
        var peakNote = Text(
            L("HDR is fitted to this level. Set it yourself if highlights clip or the picture looks dim.",
              "Под этот уровень подгоняется HDR. Задайте его сами, если света срезаются или картинка тусклая."),
            11, quiet: true);
        var useOwn = new Button
        {
            Content = L($"Use the display's {Nits(settings.ReportedPeak)}", $"Вернуть {Nits(settings.ReportedPeak)}"),
            FontSize = 11,
            Padding = new Thickness(10, 4, 10, 4),
            HorizontalAlignment = HorizontalAlignment.Left,
            Visibility = settings.DisplayPeak != null ? Visibility.Visible : Visibility.Collapsed,
        };
        useOwn.Click += (_, _) =>
        {
            Set("displayPeak", "auto");
            settingsFlyout.Hide();
        };

        var decoder = new ToggleSwitch { IsOn = settings.HardwareDecoding, OnContent = "", OffContent = "", MinWidth = 0 };
        decoder.Toggled += (_, _) => Set("hardwareDecoding", decoder.IsOn ? "1" : "0");

        var upscalingNote = Text(UpscalingNote(settings.Upscaling), 11, quiet: true);
        var picture = new List<UIElement>
        {
            peakRow, peakNote, useOwn,
            Text(L("Rendering", "Обработка"), quiet: true),
            Choices(
                new[] { ("high", L("Best", "Лучшая")), ("balanced", L("Balanced", "Средняя")), ("fast", L("Fast", "Быстрая")) },
                settings.Quality, value => Set("quality", value)),
            Text(L("Upscaling", "Апскейлинг"), quiet: true),
            Choices(
                WithRtx(settings.RtxUpscalingOffered || settings.Upscaling == "rtx",
                    ("off", L("Off", "Выкл")), ("faithful", L("Faithful", "Точный")), ("restoring", L("Restoring", "С очисткой"))),
                settings.Upscaling, value =>
                {
                    Set("upscaling", value);
                    upscalingNote.Text = UpscalingNote(value);
                }),
            upscalingNote,
        };
        var hdrNote = Text(AutoHdrNote(settings.AutoHdr), 11, quiet: true);
        picture.Add(Text(L("SDR on an HDR screen", "SDR на HDR-экране"), quiet: true));
        picture.Add(Choices(
            WithRtx(settings.RtxHdrOffered || settings.AutoHdr == "rtx",
                ("off", L("As is", "Как есть")), ("subtle", L("Subtle", "Слегка")),
                ("standard", L("Standard", "Средне")), ("vivid", L("Vivid", "Ярко"))),
            settings.AutoHdr, value =>
            {
                Set("autoHdr", value);
                hdrNote.Text = AutoHdrNote(value);
            }));
        picture.Add(hdrNote);
        // Only the ways of making frames in between that this build has; none, no row.
        if (settings.Interpolations.Count > 0)
        {
            var presets = new List<(string, string)> { ("off", L("Off", "Выкл")) };
            presets.AddRange(settings.Interpolations.Select(name => (name, L("Neural", "Нейросеть"))));
            picture.Add(Text(L("Motion", "Плавность"), quiet: true));
            var motionNote = Text(MotionNote(settings.Interpolation), 11, quiet: true);
            var howSmooth = Choices(
                new[] { ("0.4", L("Film", "Как в кино")), ("0.7", L("Balanced", "Средне")), ("1", L("Full", "Полностью")) },
                settings.Smoothness < 0.55 ? "0.4" : settings.Smoothness < 0.85 ? "0.7" : "1",
                value => Set("smoothness", value));
            howSmooth.Visibility = settings.Interpolation == "off" ? Visibility.Collapsed : Visibility.Visible;
            picture.Add(Choices(presets.ToArray(), settings.Interpolation, value =>
            {
                Set("interpolation", value);
                motionNote.Text = MotionNote(value);
                howSmooth.Visibility = value == "off" ? Visibility.Collapsed : Visibility.Visible;
            }));
            picture.Add(howSmooth);
            picture.Add(motionNote);
        }
        UIElement Adjustment(string label, string key, double value) =>
            SliderRow(label, value, -100, 100, 1,
                v => Math.Round(v) == 0 ? "0" : Math.Round(v).ToString("+0;-0"), v => Set(key, Number(Math.Round(v))));
        picture.Add(Adjustment(L("Brightness", "Яркость"), "pictureBrightness", settings.PictureBrightness));
        picture.Add(Adjustment(L("Contrast", "Контраст"), "pictureContrast", settings.PictureContrast));
        picture.Add(Adjustment(L("Saturation", "Насыщенность"), "pictureSaturation", settings.PictureSaturation));
        if (settings.PictureBrightness != 0 || settings.PictureContrast != 0 || settings.PictureSaturation != 0)
        {
            var asMade = new Button
            {
                Content = L("As made", "Как в фильме"),
                FontSize = 11,
                Padding = new Thickness(10, 4, 10, 4),
                HorizontalAlignment = HorizontalAlignment.Left,
            };
            asMade.Click += (_, _) =>
            {
                Set("pictureAdjustment", "reset");
                settingsFlyout.Hide();
            };
            picture.Add(asMade);
        }
        picture.Add(Row(L("The graphics card's video decoder", "Аппаратный декодер"), decoder,
            L("From the next file", "Со следующего файла")));
        panel.Children.Add(Group(L("Picture", "Картинка"), picture.ToArray()));

        var inBars = new ToggleSwitch { IsOn = settings.SubtitleInBars, OnContent = "", OffContent = "", MinWidth = 0 };
        inBars.Toggled += (_, _) => Set("subtitleInBars", inBars.IsOn ? "1" : "0");
        panel.Children.Add(Group(
            L("Subtitles", "Субтитры"),
            SliderRow(L("Size", "Размер"), settings.SubtitleScale, 0.5, 2, 0.05,
                value => $"{Math.Round(value * 100)}%", value => Set("subtitleScale", Number(value))),
            SliderRow(L("Brightness in HDR", "Яркость в HDR"), settings.SubtitleNits, 60, 400, 1,
                value => $"{Nits(value)} {NitsUnit}", value => Set("subtitleNits", Number(Math.Round(value)))),
            SliderRow(L("Height above the bottom", "Высота над краем"), settings.SubtitleHeight, 0, 25, 1,
                value => $"{Math.Round(value)}%", value => Set("subtitleHeight", Number(Math.Round(value)))),
            Text(L("Colour", "Цвет"), quiet: true),
            Choices(new[] { ("white", L("White", "Белые")), ("yellow", L("Yellow", "Жёлтые")) },
                settings.SubtitleColor, value => Set("subtitleColor", value)),
            Text(L("Background", "Фон"), quiet: true),
            Choices(new[] { ("outline", L("Outline", "Обводка")), ("box", L("Box", "Подложка")) },
                settings.SubtitleBackground, value => Set("subtitleBackground", value)),
            Row(L("In the black bar", "В чёрной полосе"), inBars),
            Text(L("Colour and background are for plain subtitles: styled ones (ASS) and pictures (Blu-ray) keep their own look. The black bar is the one below a film wider than the window.",
                   "Цвет и фон меняют простые субтитры: оформленные (ASS) и субтитры-картинки (Blu-ray) сохраняют свой вид. Чёрная полоса — та, что под фильмом шире окна."),
                11, quiet: true)));

        var night = new ToggleSwitch { IsOn = settings.NightMode, OnContent = "", OffContent = "", MinWidth = 0 };
        night.Toggled += (_, _) => Set("nightMode", night.IsOn ? "1" : "0");
        var sound = new List<UIElement> { Row(L("Output", "Вывод"), OutputBox(settings, id => Set("soundDevice", id))) };
        if (settings.SoundDeviceMissing)
        {
            sound.Add(Text(L(
                    $"{settings.SoundDeviceName} is not connected: sound plays through {settings.SystemDevice ?? "the system's output"}.",
                    $"Устройство «{settings.SoundDeviceName}» не подключено: звук идёт через {settings.SystemDevice ?? "системный вывод"}."),
                11, quiet: true));
        }
        sound.Add(Row(L("Night sound", "Ночной звук"), night));
        sound.Add(Text(L("Quiet speech raised and loud passages brought down, for late evenings and thin walls.",
                "Тихая речь громче, громкие сцены тише: для позднего вечера и тонких стен."), 11, quiet: true));
        var speech = new ToggleSwitch { IsOn = settings.ClearSpeech, OnContent = "", OffContent = "", MinWidth = 0 };
        speech.Toggled += (_, _) => Set("clearSpeech", speech.IsOn ? "1" : "0");
        sound.Add(Row(L("Clear speech", "Чёткая речь"), speech));
        sound.Add(Text(ClearSpeechNote(s), 11, quiet: true));
        var level = new ToggleSwitch { IsOn = settings.LevelLoudness, OnContent = "", OffContent = "", MinWidth = 0 };
        level.Toggled += (_, _) => Set("levelLoudness", level.IsOn ? "1" : "0");
        sound.Add(Row(L("Even loudness", "Ровная громкость"), level));
        sound.Add(Text(LevelNote(s), 11, quiet: true));
        sound.Add(SliderRow(L("Picture delay", "Задержка картинки"), settings.AudioDelay, -200, 500, 10,
            value => $"{Math.Round(value)} {L("ms", "мс")}", value => Set("audioDelay", Number(Math.Round(value)))));
        sound.Add(Text(L("For a TV or receiver that delays sound.", "Для телевизора или ресивера, который задерживает звук."),
            11, quiet: true));
        panel.Children.Add(Group(L("Sound", "Звук"), sound.ToArray()));

        var skipNote = Text(SkipNote(settings.SkipSegments), 11, quiet: true);
        panel.Children.Add(Group(
            L("Series", "Сериалы"),
            Text(L("Openings and credits", "Заставки и титры"), quiet: true),
            Choices(
                new[] { ("button", L("Button", "Кнопка")), ("auto", L("Skip", "Пропускать")), ("off", L("Off", "Не трогать")) },
                settings.SkipSegments, value =>
                {
                    Set("skipSegments", value);
                    skipNote.Text = SkipNote(value);
                }),
            skipNote));

        // Rules for files yet to be opened, kept apart from what acts on the one playing:
        // beside the size and the delay they read as a choice for the film on screen.
        panel.Children.Add(Group(
            L("When a file opens", "При открытии файла"),
            Row(L("Sound track", "Звуковая дорожка"),
                LanguageBox(L("As the file prefers", "Как в файле"), settings.AudioLanguage,
                    value => Set("audioLanguage", value))),
            Row(L("Subtitles", "Субтитры"),
                LanguageBox(L("Only when forced", "Только форсированные"), settings.SubtitleLanguage,
                    value => Set("subtitleLanguage", value))),
            Text(L("Which tracks a file starts with. While it plays, change them from the bar below.",
                   "С какими дорожками файл начинается. Во время просмотра они меняются на панели внизу."),
                11, quiet: true)));

        panel.Children.Add(Group(L("Keys", "Клавиши"), KeyRows(settings).ToArray()));
        panel.Children.Add(About());

        // As tall as the window lets it be, so that the last group is not left under a scroll
        // nothing points at; in a short window it scrolls. The margin keeps the flyout, which
        // moves up when it has no room below the gear, clear of the window's own buttons.
        var root = new ScrollViewer
        {
            Content = panel,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            MaxHeight = Math.Max(240, Root.ActualHeight - 128),
        };
        // A key asked for in the keys group: the next one pressed, or Escape to keep the old.
        root.PreviewKeyDown += (_, e) =>
        {
            if (capturingKey is not string action) return;
            e.Handled = true;
            if (e.Key != VirtualKey.Escape && KeyName(e.Key) is string name)
                Set("key", $"{action} {name}");
            capturingKey = null;
            RefreshSettings();
        };
        return root;
    }

    /// <summary>
    /// Which version this is, whose work is in it and under what licences, where its source is,
    /// and what becomes of what it writes down.
    /// </summary>
    private static UIElement About()
    {
        const string source = "https://github.com/crash2bash/bitspring-video";
        Button Leads(string text, string where)
        {
            var button = new Button
            {
                Content = text,
                FontSize = 12,
                Padding = new Thickness(12, 4, 12, 5),
                CornerRadius = new CornerRadius(13),
            };
            button.Click += (_, _) =>
            {
                try
                {
                    using var opened = Process.Start(new ProcessStartInfo(where) { UseShellExecute = true });
                }
                catch (Exception e) when (e is System.ComponentModel.Win32Exception or IOException)
                {
                    // Nothing on this machine opens it.
                }
            };
            return button;
        }

        // Made by scripts/licenses-windows.py for what is given to other people; a folder put
        // together to try something out may have none.
        var licences = System.IO.Path.Combine(AppContext.BaseDirectory, "Licenses.txt");
        var links = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        links.Children.Add(Leads(L("Licences", "Лицензии"), File.Exists(licences) ? licences : source + "/blob/main/NOTICE"));
        links.Children.Add(Leads(L("Source code", "Исходный код"), source));
        links.Children.Add(Leads(L("Privacy", "Приватность"),
            L("https://video.bitspring.app/privacy/", "https://video.bitspring.app/ru/privacy/")));
        return Group(
            L("About", "О программе"),
            Row("BitSpring Video", Text(StorePackage.Version())),
            Text(L("Free software under the GNU General Public License, version 3. Your settings and what you have watched stay on this computer.",
                   "Свободная программа под лицензией GNU GPL версии 3. Настройки и история просмотра остаются на этом компьютере."),
                11, quiet: true),
            links);
    }

    /// <summary>The action whose new key the next key pressed is.</summary>
    private string? capturingKey;

    /// <summary>Draw the settings again, from the player's latest state.</summary>
    private void RefreshSettings()
    {
        state = player.State();
        settingsFlyout.Content = SettingsPanel(state);
    }

    private List<UIElement> KeyRows(SettingsInfo settings)
    {
        var rows = new List<UIElement>();
        foreach (var binding in settings.Keys)
        {
            var asking = capturingKey == binding.Action;
            var button = new Button
            {
                Content = asking ? L("Press a key…", "Нажмите клавишу…") : KeyLabel(binding.Key),
                FontSize = 12,
                MinWidth = 44,
                Padding = new Thickness(10, 3, 10, 4),
                CornerRadius = new CornerRadius(12),
            };
            var action = binding.Action;
            button.Click += (_, _) =>
            {
                capturingKey = capturingKey == action ? null : action;
                settingsFlyout.Content = SettingsPanel(state);
            };
            rows.Add(Row(ActionName(binding.Action), button));
        }
        rows.Add(Text(L("Click a key, then press the new one; Escape keeps the old. Shift makes a step longer: a minute, a second.",
                "Нажмите на клавишу, затем новую; Esc оставит прежнюю. С Shift шаг длиннее: минута, секунда."), 11, quiet: true));
        if (settings.Keys.Any(k => k.Key != k.Usual))
        {
            var usual = new Button
            {
                Content = L("Usual keys", "Как было"),
                FontSize = 11,
                Padding = new Thickness(10, 4, 10, 4),
                HorizontalAlignment = HorizontalAlignment.Left,
            };
            usual.Click += (_, _) =>
            {
                player.Send("set keys default");
                RefreshSettings();
            };
            rows.Add(usual);
        }
        return rows;
    }

    private static string ActionName(string action) => action switch
    {
        "pause" => L("Play and pause", "Пауза"),
        "seek-back" => L("Back 5 s", "Назад на 5 с"),
        "seek-forward" => L("Ahead 5 s", "Вперёд на 5 с"),
        "volume-up" => L("Louder", "Громче"),
        "volume-down" => L("Quieter", "Тише"),
        "mute" => L("Sound off", "Без звука"),
        "fullscreen" => L("Full screen", "Во весь экран"),
        "next" => L("Next video", "Следующее видео"),
        "previous" => L("Previous video", "Предыдущее видео"),
        "chapter-next" => L("Next chapter", "Следующая глава"),
        "chapter-previous" => L("Previous chapter", "Предыдущая глава"),
        "skip" => L("Skip opening or credits", "Пропустить заставку или титры"),
        "subtitles" => L("Next subtitles", "Другие субтитры"),
        "sound" => L("Next sound track", "Другая дорожка"),
        "subtitles-earlier" => L("Subtitles earlier", "Субтитры раньше"),
        "subtitles-later" => L("Subtitles later", "Субтитры позже"),
        "slower" => L("Slower", "Медленнее"),
        "faster" => L("Faster", "Быстрее"),
        "normal-speed" => L("Usual speed", "Обычная скорость"),
        "frame-back" => L("Frame back", "Кадр назад"),
        "frame-forward" => L("Frame ahead", "Кадр вперёд"),
        "queue" => L("What plays next", "Список"),
        "signal" => L("Signal panel", "Панель сигнала"),
        "sleep" => L("Pause after this one", "Пауза после этого видео"),
        _ => action,
    };

    private static string KeyLabel(string name) => name switch
    {
        "" => "—",
        "Space" => L("Space", "Пробел"),
        "Left" => "←",
        "Right" => "→",
        "Up" => "↑",
        "Down" => "↓",
        "PageUp" => "Page Up",
        "PageDown" => "Page Down",
        "Return" => "Enter",
        "Delete" => "Backspace",
        "ForwardDelete" => "Delete",
        "Comma" => ",",
        "Period" => ".",
        "Slash" => "/",
        "Semicolon" => ";",
        "Quote" => "'",
        "BracketLeft" => "[",
        "BracketRight" => "]",
        "Minus" => "-",
        "Equal" => "=",
        "Backquote" => "`",
        "Backslash" => "\\",
        _ => name,
    };

    /// <summary>The keys by the names the player gives them: the same key whatever the keyboard's language.</summary>
    private static readonly Dictionary<VirtualKey, string> KeyNames = BuildKeyNames();

    private static Dictionary<VirtualKey, string> BuildKeyNames()
    {
        var names = new Dictionary<VirtualKey, string>();
        for (var c = 'A'; c <= 'Z'; c++) names[(VirtualKey)c] = c.ToString();
        for (var c = '0'; c <= '9'; c++) names[(VirtualKey)c] = c.ToString();
        for (var n = 1; n <= 12; n++) names[(VirtualKey)(111 + n)] = $"F{n}";
        names[VirtualKey.Space] = "Space";
        names[VirtualKey.Left] = "Left";
        names[VirtualKey.Right] = "Right";
        names[VirtualKey.Up] = "Up";
        names[VirtualKey.Down] = "Down";
        names[VirtualKey.PageUp] = "PageUp";
        names[VirtualKey.PageDown] = "PageDown";
        names[VirtualKey.Home] = "Home";
        names[VirtualKey.End] = "End";
        names[VirtualKey.Enter] = "Return";
        names[VirtualKey.Tab] = "Tab";
        names[VirtualKey.Back] = "Delete";
        names[VirtualKey.Delete] = "ForwardDelete";
        names[(VirtualKey)188] = "Comma";
        names[(VirtualKey)190] = "Period";
        names[(VirtualKey)191] = "Slash";
        names[(VirtualKey)186] = "Semicolon";
        names[(VirtualKey)222] = "Quote";
        names[(VirtualKey)219] = "BracketLeft";
        names[(VirtualKey)221] = "BracketRight";
        names[(VirtualKey)189] = "Minus";
        names[(VirtualKey)187] = "Equal";
        names[(VirtualKey)192] = "Backquote";
        names[(VirtualKey)220] = "Backslash";
        return names;
    }

    private static string? KeyName(VirtualKey key) => KeyNames.TryGetValue(key, out var name) ? name : null;

    private static VirtualKey? KeyOf(string name)
    {
        foreach (var (key, known) in KeyNames)
            if (known == name) return key;
        return null;
    }

    /// <summary>What clear speech does, and whether it does anything to the sound playing.</summary>
    private static string ClearSpeechNote(PlayerState s)
    {
        var what = L("When 5.1 is folded down to stereo, voices louder and music and effects quieter.",
            "Когда 5.1 сводится в стерео, голоса громче, а музыка и эффекты тише.");
        if (!s.Settings.ClearSpeech || s.Sound is not SoundInfo sound) return what;
        return what + " " + (sound.Channels > sound.DeviceChannels
            ? L("At work now.", "Сейчас работает.")
            : L("Not needed now: nothing is folded down.", "Сейчас не нужна: звук не сводится."));
    }

    /// <summary>What evening out does, and what it does to the file playing.</summary>
    private static string LevelNote(PlayerState s)
    {
        if (!s.Settings.LevelLoudness)
            return L("Each file plays as loud as it was mixed.", "Каждый файл играет с той громкостью, с какой его свели.");
        var what = L("Quiet files play louder and loud ones quieter. ", "Тихие файлы звучат громче, громкие тише. ");
        if (s.File == null) return what;
        if (s.LevelGain is double gain)
        {
            var db = Math.Abs(gain).ToString("0.#", System.Globalization.CultureInfo.CurrentCulture);
            if (Math.Abs(gain) < 0.5) return what + L("This one is already at the usual level.", "Этот уже на обычном уровне.");
            return what + (gain > 0
                ? L($"This one plays {db} dB louder.", $"Этот звучит на {db} дБ громче.")
                : L($"This one plays {db} dB quieter.", $"Этот звучит на {db} дБ тише."));
        }
        return s.LevelMeasuring ? what + L("Measuring this one…", "Этот измеряется…") : what;
    }

    private static string SkipNote(string mode)
    {
        var how = L("Found by the chapters' names, or by comparing the sound with the episodes beside it in the folder.",
            "Находятся по названиям глав или по звуку соседних серий в папке.");
        return mode switch
        {
            "auto" => L("Skipped as they begin. ", "Пропускаются сразу, как начнутся. ") + how,
            "off" => L("Played as they are, with no button.", "Играют как есть, без кнопки."),
            _ => L("A button over the picture skips them. ", "Кнопка поверх картинки пропускает их. ") + how,
        };
    }

    /// <summary>These choices, and "RTX" after them where the graphics card has it.</summary>
    private static (string, string)[] WithRtx(bool offered, params (string, string)[] choices) =>
        offered ? choices.Append(("rtx", "RTX")).ToArray() : choices;

    /// <summary>The same for how SDR is shown on a display that is in HDR.</summary>
    private static string AutoHdrNote(string preset) => preset switch
    {
        "rtx" => L(
            "RTX Video HDR: a neural network in the NVIDIA driver makes HDR of an SDR video. It works for one video at a time: while another program plays one, highlights are raised as in Standard.",
            "RTX Video HDR: нейросеть из драйвера NVIDIA делает из SDR-видео HDR. Работает только с одним видео сразу: пока видео играет в другой программе, света поднимаются как в «Средне»."),
        "off" => L(
            "An SDR video is shown as it was made. Its highlights can be raised when Windows has HDR switched on.",
            "SDR-видео показывается как сделано. Если в Windows включён HDR, яркие места можно поднять."),
        _ => L(
            "Only the highlights are raised; faces, shadows and everything else keep their brightness. Needs HDR switched on in Windows.",
            "Поднимаются только яркие места; лица, тени и всё остальное сохраняют яркость. Нужен включённый HDR в Windows."),
    };

    /// <summary>One or two sentences for the upscaling preset that is on: what it does and what it is for.</summary>
    private static string UpscalingNote(string preset) => preset switch
    {
        "faithful" => L(
            "Faithful: a neural network doubles a picture smaller than the window and adds nothing of its own. For good sources.",
            "Точный: нейросеть удваивает картинку, которая меньше окна, и ничего не добавляет от себя. Для хороших источников."),
        "restoring" => L(
            "Restoring: doubles the picture and takes away noise and what compression left. For weak sources.",
            "С очисткой: удваивает картинку и заодно убирает шум и следы сжатия. Для слабых источников."),
        "rtx" => L(
            "RTX Video Super Resolution: a neural network in the NVIDIA driver enlarges the picture to the window and cleans up compression. It works for one video at a time: while another program plays one, the picture is scaled the usual way.",
            "RTX Video Super Resolution: нейросеть из драйвера NVIDIA увеличивает картинку до размера окна и убирает следы сжатия. Работает только с одним видео сразу: пока видео играет в другой программе, масштаб обычный."),
        _ => L(
            "A neural network can double a picture before it is fitted to the screen. It works when the window is at least 1.3 times the picture's size.",
            "Нейросеть может удваивать картинку перед подгонкой под экран. Работает, когда окно больше картинки хотя бы в 1,3 раза."),
    };

    /// <summary>The same for the way frames in between are made.</summary>
    private static string MotionNote(string preset) => preset switch
    {
        "off" => L(
            "Pictures can be drawn between the film's own, so that what moves moves as evenly as the display allows. For videos at up to 30 a second.",
            "Между кадрами фильма можно рисовать промежуточные, и движение станет настолько плавным, насколько позволяет экран. Для видео до 30 кадр/с."),
        _ => L(
            "A neural network (RIFE) finds what moves where, and every refresh of the display gets a picture of its own. 4K and HDR too. Full is as smooth as a television's smoothing; Film and Balanced keep some of the look of film. When the graphics card cannot keep up, the signal panel says so.",
            "Нейросеть (RIFE) находит, что куда движется, и каждое обновление экрана получает свою картинку. Работает и в 4K, и в HDR. «Полностью» сглаживает как телевизор, «Средне» и «Как в кино» оставляют часть киношного вида. Если видеокарта не успевает, об этом скажет панель сигнала."),
    };

    /// <summary>
    /// The sound outputs: the system's own first, named, then each one there is; a chosen one
    /// that is not connected stays in the list so that the choice reads as kept.
    /// </summary>
    private static ComboBox OutputBox(SettingsInfo settings, Action<string> chosen)
    {
        var system = L("As the system", "Как в системе");
        var outputs = new List<(string Id, string Name)>
        {
            ("", settings.SystemDevice is string name ? $"{system} ({name})" : system),
        };
        outputs.AddRange(settings.SoundDevices.Select(d => (d.Id, d.Name)));
        if (settings.SoundDeviceMissing) outputs.Add((settings.SoundDevice, settings.SoundDeviceName));

        var box = new ComboBox { MinWidth = 150, MaxWidth = 220 };
        foreach (var output in outputs) box.Items.Add(output.Name);
        box.SelectedIndex = Math.Max(0, outputs.FindIndex(o => o.Id == settings.SoundDevice));
        box.SelectionChanged += (_, _) =>
        {
            if (box.SelectedIndex >= 0) chosen(outputs[box.SelectedIndex].Id);
        };
        return box;
    }

    /// <summary>A list of languages, with one more choice at the top for "no preference".</summary>
    private static ComboBox LanguageBox(string none, string selected, Action<string> chosen)
    {
        // The languages films usually come in. The player matches any spelling of a code.
        var codes = new[] { "eng", "rus", "ukr", "kat", "deu", "fra", "spa", "ita", "por", "pol", "tur", "jpn", "kor", "zho" };
        var languages = codes.Select(code => (Code: code, Name: LanguageName(code) ?? code)).OrderBy(l => l.Name).ToList();
        languages.Insert(0, ("", none));

        var box = new ComboBox { MinWidth = 150 };
        foreach (var language in languages) box.Items.Add(language.Name);
        box.SelectedIndex = Math.Max(0, languages.FindIndex(l => l.Code == selected));
        box.SelectionChanged += (_, _) =>
        {
            if (box.SelectedIndex >= 0) chosen(languages[box.SelectedIndex].Code);
        };
        return box;
    }

    // ---- The list of what plays next ---------------------------------------------------------

    private const double QueueRowHeight = 34;
    /// <summary>What the list's panel was last drawn from, and how far down it was scrolled.</summary>
    private string? queueShown;
    private double queueScroll;

    /// <summary>
    /// The folder's videos or the playlist: what the list is and what happens when this file
    /// ends, the files themselves (press one to play it; the button at the end of a row moves
    /// it or takes it out), and where a playlist is added to and saved.
    /// </summary>
    private UIElement QueuePanel(PlayerState s)
    {
        var panel = new StackPanel { Width = PanelWidth, Spacing = 12 };
        if (s.Queue is not QueueInfo queue) return panel;
        queueShown = queue.Shown + s.Settings.AutoNext;

        panel.Children.Add(Text(QueueTitle(queue), 15, strong: true));
        panel.Children.Add(Text(QueueExplanation(queue, s.Settings.AutoNext), 13, quiet: true));

        var rows = new StackPanel();
        for (var i = 0; i < queue.Items.Count; i++) rows.Children.Add(QueueRow(queue, i));
        var visible = Math.Clamp(Root.ActualHeight - 400, 2.5 * QueueRowHeight, 8.5 * QueueRowHeight);
        var scroller = new ScrollViewer
        {
            Content = rows,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto,
            MaxHeight = visible,
            Margin = new Thickness(-8, 0, -8, 0),
        };
        // Drawn again after a change, the list stays where it was; opened, it shows the file playing.
        var wanted = queueScroll >= 0
            ? queueScroll
            : Math.Max(0, ((queue.Current ?? 0) + 0.5) * QueueRowHeight - visible / 2);
        scroller.Loaded += (_, _) => scroller.ChangeView(null, wanted, null, true);
        scroller.ViewChanged += (_, _) => queueScroll = scroller.VerticalOffset;
        panel.Children.Add(scroller);

        if (queue.Items.Count > 1)
        {
            panel.Children.Add(Text(L("When this one ends", "Когда это видео закончится"), quiet: true));
            panel.Children.Add(Choices(
                new[] { ("1", L("Play the next", "Играть следующее")), ("0", L("Stop", "Остановиться")) },
                s.Settings.AutoNext ? "1" : "0",
                value => player.Send("set autoNext " + value)));
        }

        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        var add = new Button { Content = L("Add…", "Добавить…"), FontSize = 12, Padding = new Thickness(12, 4, 12, 5) };
        add.Click += async (_, _) =>
        {
            queueFlyout.Hide();
            await ChooseFiles(adding: true);
        };
        var save = new Button
        {
            Content = queue.IsPlaylist && queue.Name.Length > 0
                ? L("Save as…", "Сохранить как…")
                : L("Save as a playlist…", "Сохранить как плейлист…"),
            FontSize = 12,
            Padding = new Thickness(12, 4, 12, 5),
        };
        save.Click += async (_, _) =>
        {
            queueFlyout.Hide();
            await SavePlaylist(queue);
        };
        actions.Children.Add(add);
        actions.Children.Add(save);
        panel.Children.Add(actions);
        return panel;
    }

    private Grid QueueRow(QueueInfo queue, int index)
    {
        var item = queue.Items[index];
        var current = queue.Current == index;
        var row = new Grid { Height = QueueRowHeight };
        row.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
        row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });

        var words = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        words.Children.Add(new FontIcon
        {
            Glyph = "\uE768", FontSize = 10, Width = 12,
            Opacity = current ? 1 : 0,
            Foreground = Resource("PorcelainBrush"),
        });
        var label = Text(item.Label, 13, strong: current, quiet: !current);
        label.TextWrapping = TextWrapping.NoWrap;
        label.TextTrimming = TextTrimming.CharacterEllipsis;
        label.MaxWidth = PanelWidth - 84;
        words.Children.Add(label);
        // Watched to the end: a quiet tick after the name.
        if (item.Progress >= 1)
        {
            words.Children.Add(new FontIcon
            {
                Glyph = "\uE73E", FontSize = 10,
                Foreground = Resource("QuietBrush"),
                VerticalAlignment = VerticalAlignment.Center,
            });
        }
        var play = new Button
        {
            Content = words,
            Style = (Style)Root.Resources["OnGlass"],
            HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Left,
            Padding = new Thickness(8, 4, 8, 5),
        };
        Tip(play, item.Name);
        play.Click += (_, _) =>
        {
            if (!current) player.Send($"queue-play {index}");
        };
        row.Children.Add(play);
        // Under way: how far, as a hairline under the name.
        if (item.Progress is double share && share < 1)
        {
            row.Children.Add(new Rectangle
            {
                Height = 2,
                RadiusX = 1, RadiusY = 1,
                Width = Math.Max(3, (PanelWidth - 84) * share),
                HorizontalAlignment = HorizontalAlignment.Left,
                VerticalAlignment = VerticalAlignment.Bottom,
                Margin = new Thickness(28, 0, 0, 3),
                Fill = new SolidColorBrush(Color.FromArgb(140, 0xE8, 0xED, 0xEA)),
                IsHitTestVisible = false,
            });
        }

        var menu = new MenuFlyout();
        void Entry(string text, bool possible, string command)
        {
            var entry = new MenuFlyoutItem { Text = text, IsEnabled = possible };
            entry.Click += (_, _) => player.Send(command);
            menu.Items.Add(entry);
        }
        Entry(L("Move up", "Выше"), index > 0, $"queue-move {index} {index - 1}");
        Entry(L("Move down", "Ниже"), index + 1 < queue.Items.Count, $"queue-move {index} {index + 1}");
        Entry(L("Take out of the list", "Убрать из списка"), !current, $"queue-remove {index}");
        var more = new Button
        {
            Content = new FontIcon { Glyph = "\uE712", FontSize = 12 },
            Style = (Style)Root.Resources["OnGlass"],
            Padding = new Thickness(8, 4, 8, 5),
            Flyout = menu,
            Opacity = 0.66,
        };
        Tip(more, L("Move or take out", "Переместить или убрать"));
        Grid.SetColumn(more, 1);
        row.Children.Add(more);
        return row;
    }
}
