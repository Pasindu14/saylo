$ErrorActionPreference = "Stop"
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$request = [Console]::In.ReadToEnd() | ConvertFrom-Json
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
if ($request.action -eq "speak") {
    Add-Type -AssemblyName System.Speech
    $voice = [System.Speech.Synthesis.SpeechSynthesizer]::new()
    try { $voice.Speak($request.text) } finally { $voice.Dispose() }
    return
}
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class Target {
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hwnd, out System.Drawing.Rectangle rect);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern uint GetClipboardSequenceNumber();
}
"@ -ReferencedAssemblies System.Drawing
$target = [IntPtr][long]$request.target
if ($request.action -eq "replace") {
    [void][Target]::SetForegroundWindow($target)
    Start-Sleep -Milliseconds 180
}
function Assert-Target {
    if ($target -eq [IntPtr]::Zero -or [Target]::GetForegroundWindow() -ne $target) { throw "focus" }
}
Assert-Target
switch ($request.action) {
    "screen" {
        [void][Target]::SetProcessDPIAware()
        $bounds = [Drawing.Rectangle]::Empty
        if (![Target]::GetWindowRect($target,[ref]$bounds)) { throw "window" }
        $rect = [Drawing.Rectangle]::FromLTRB($bounds.X,$bounds.Y,$bounds.Width,$bounds.Height)
        $rect = [Drawing.Rectangle]::Intersect($rect,[Windows.Forms.SystemInformation]::VirtualScreen)
        $bmp = [Drawing.Bitmap]::new($rect.Width,$rect.Height)
        $g = [Drawing.Graphics]::FromImage($bmp)
        $bytes = [IO.MemoryStream]::new()
        try {
            Assert-Target
            $g.CopyFromScreen($rect.Location,[Drawing.Point]::Empty,$rect.Size)
            $bmp.Save($bytes,[Drawing.Imaging.ImageFormat]::Png)
            [Console]::Write([Convert]::ToBase64String($bytes.ToArray()))
        } finally { $g.Dispose(); $bmp.Dispose(); $bytes.Dispose() }
    }
    "undo" { [Windows.Forms.SendKeys]::SendWait("^z") }

    default {
        $previous = [Windows.Forms.Clipboard]::GetDataObject()
        $snapshot = [Windows.Forms.DataObject]::new()
        if ($null -ne $previous) {
            foreach ($format in $previous.GetFormats($false)) {
                if ($format -notin @("UnicodeText","Text","HTML Format","Rich Text Format","Bitmap","FileDrop","PNG","DIB","Locale","OEMText","System.String","Csv")) { continue }
                $value = $previous.GetData($format,$false)
                if ($null -ne $value) { $snapshot.SetData($format,$false,$value) }
            }
        }
        if ($null -ne $previous -and $snapshot.GetFormats().Length -eq 0) {throw "clipboard"}
        $seq = [Target]::GetClipboardSequenceNumber()
        Assert-Target
        if ($request.action -eq "paragraph") { [Windows.Forms.SendKeys]::SendWait("^+{UP}") }
        [Windows.Forms.SendKeys]::SendWait("^c")
        for ($i=0; $i -lt 20 -and $seq -eq [Target]::GetClipboardSequenceNumber(); $i++) {Start-Sleep -Milliseconds 30}
        if ($seq -eq [Target]::GetClipboardSequenceNumber()) {throw "selection"}
        Start-Sleep -Milliseconds 50
        $ours = [Target]::GetClipboardSequenceNumber()
        try {
            Assert-Target
            $text = [Windows.Forms.Clipboard]::GetText()
            if (!$text) {throw "selection"}
            if ($request.action -eq "replace") {
                if (![string]::Equals($text,$request.original,[StringComparison]::Ordinal)) { throw "changed" }
                if ($request.text.Length -eq 0) { [Windows.Forms.SendKeys]::SendWait("{BACKSPACE}") }
                else {
                    [Windows.Forms.Clipboard]::SetText($request.text)
                    $ours = [Target]::GetClipboardSequenceNumber()
                    Assert-Target
                    [Windows.Forms.SendKeys]::SendWait("^v")
                    Start-Sleep -Milliseconds 300
                }
            } else { [Console]::Write($text) }
        } finally {
            if ($ours -eq [Target]::GetClipboardSequenceNumber()) {
                if ($null -ne $previous) { [Windows.Forms.Clipboard]::SetDataObject($snapshot,$true) }
                else { [Windows.Forms.Clipboard]::Clear() }
            }
        }
    }
}
