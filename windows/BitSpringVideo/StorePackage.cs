using System.Reflection;
using System.Runtime.InteropServices;
using Windows.ApplicationModel;
using Windows.ApplicationModel.Activation;
using Windows.Storage;

namespace BitSpringVideo;

/// <summary>
/// The player as the Microsoft Store gives it out: a package that Windows installs, updates and
/// removes, made by packaging/msstore. Unpacked from the zip, it is an ordinary program and none
/// of this holds. What the package says of itself, the kinds of file it opens among it, is in its
/// manifest.
/// </summary>
internal static class StorePackage
{
    /// <summary>Whether this is running from the Store's package.</summary>
    public static readonly bool Inside = IsInside();

    /// <summary>The version a person is told: the package's own, or the program's.</summary>
    public static string Version()
    {
        if (Inside)
        {
            var v = Package.Current.Id.Version;
            return $"{v.Major}.{v.Minor}.{v.Build}";
        }
        return Assembly.GetExecutingAssembly().GetName().Version?.ToString(3) ?? "";
    }

    /// <summary>
    /// Where a package keeps the settings, and beside them the history and the caches: a folder
    /// Windows made for it, which goes when it is removed. Left to the usual place, it would write
    /// into the files of a copy unpacked from the zip, where there is one: Windows sets apart only
    /// the files a package makes itself. Null outside a package.
    /// </summary>
    public static string? Settings()
    {
        if (!Inside) return null;
        try
        {
            return Path.Combine(ApplicationData.Current.LocalFolder.Path, "settings.json");
        }
        catch (Exception)
        {
            return null;
        }
    }

    /// <summary>
    /// The files this was started to open, as Windows hands them to a package: all of them, where
    /// the command line may have the first alone. Null when it was not started for a file.
    /// </summary>
    public static List<string>? Opened()
    {
        if (!Inside) return null;
        try
        {
            if (AppInstance.GetActivatedEventArgs() is not IFileActivatedEventArgs opened) return null;
            var files = opened.Files.Select(f => f.Path).Where(p => !string.IsNullOrEmpty(p)).ToList();
            return files.Count > 0 ? files : null;
        }
        catch (Exception)
        {
            // Then the command line is all there is.
            return null;
        }
    }

    private static bool IsInside()
    {
        var length = 0;
        return GetCurrentPackageFullName(ref length, null) != NoPackage;
    }

    private const int NoPackage = 15700;

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetCurrentPackageFullName(ref int length, char[]? name);
}
