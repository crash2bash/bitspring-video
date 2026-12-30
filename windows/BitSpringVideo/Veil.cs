using System.Runtime.InteropServices;
using Microsoft.UI.Input;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;

namespace BitSpringVideo;

/// <summary>
/// Something clear laid over the picture while a film plays and nobody touches the mouse: over
/// it no pointer is drawn. WinUI has no such setting, and does not heed ShowCursor, so this has
/// a pointer of its own with nothing in it. It is laid and taken away, rather than given that
/// pointer and another by turns: WinUI looks at which pointer to draw when the mouse comes over
/// something else, and not when what it is over changes its mind.
/// </summary>
public sealed partial class Veil : Grid
{
    /// <summary>The pointer with nothing in it, as the system knows it.</summary>
    public static IntPtr Nothing { get; private set; }

    public Veil()
    {
        Background = new SolidColorBrush(Microsoft.UI.Colors.Transparent);
        ProtectedCursor = Blank();
    }

    private static InputCursor? Blank()
    {
        try
        {
            // Every point of it lets the screen through.
            var through = new byte[32 * 4];
            Array.Fill(through, (byte)0xFF);
            Nothing = CreateCursor(IntPtr.Zero, 0, 0, 32, 32, through, new byte[32 * 4]);
            using var maker = WinRT.ActivationFactory.Get("Microsoft.UI.Input.InputCursor", new Guid("ac6f5065-90c4-46ce-beb7-05e138e54117"));
            // IInputCursorStaticsInterop: its one method comes after the six of IInspectable.
            var methods = Marshal.ReadIntPtr(maker.ThisPtr);
            var make = Marshal.GetDelegateForFunctionPointer<CreateFromHCursor>(Marshal.ReadIntPtr(methods, 6 * IntPtr.Size));
            Marshal.ThrowExceptionForHR(make(maker.ThisPtr, Nothing, out var made));
            var blank = InputCursor.FromAbi(made);
            Marshal.Release(made);
            return blank;
        }
        catch (Exception)
        {
            // The pointer stays, and everything else works.
            return null;
        }
    }

    [UnmanagedFunctionPointer(CallingConvention.StdCall)]
    private delegate int CreateFromHCursor(IntPtr self, IntPtr cursor, out IntPtr made);

    [DllImport("user32.dll")]
    private static extern IntPtr CreateCursor(IntPtr instance, int x, int y, int width, int height, byte[] through, byte[] drawn);
}
