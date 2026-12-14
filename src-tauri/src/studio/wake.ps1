# Built-in Windows recognizer. Audio never leaves the machine.
$ErrorActionPreference = "Stop"
try {
    Add-Type -AssemblyName System.Speech
    $engine = [System.Speech.Recognition.SpeechRecognitionEngine]::new([Globalization.CultureInfo]::GetCultureInfo("en-US"))
    $choices = [System.Speech.Recognition.Choices]::new([string[]]@("hey saylo","hey say low","hey sail low"))
    $grammar = [System.Speech.Recognition.GrammarBuilder]::new($choices)
    $grammar.Culture = $engine.RecognizerInfo.Culture
    $wake = [System.Speech.Recognition.Grammar]::new($grammar)
    $dictation = [System.Speech.Recognition.DictationGrammar]::new()
    $engine.LoadGrammar($wake)
    $engine.LoadGrammar($dictation)
    $dictation.Enabled = $false
    $engine.EndSilenceTimeout = [TimeSpan]::FromMilliseconds(400)
    $engine.EndSilenceTimeoutAmbiguous = [TimeSpan]::FromMilliseconds(750)
    if ($env:SAYLO_WAKE_TEST_WAVE) { $engine.SetInputToWaveFile($env:SAYLO_WAKE_TEST_WAVE) }
    else { $engine.SetInputToDefaultAudioDevice() }
    $threshold = [double]::Parse($env:SAYLO_WAKE_CONFIDENCE,[Globalization.CultureInfo]::InvariantCulture)
    # Windows PowerShell wraps Console.In with a synchronized reader. Its
    # ReadLineAsync can block until EOF, so wait on a dedicated thread.
    Add-Type @"
using System;
using System.Threading;
public static class ParentPipe {
    public static void Watch() {
        var thread = new Thread(() => { Console.ReadLine(); Environment.Exit(0); });
        thread.IsBackground = true;
        thread.Start();
    }
}
"@
    [ParentPipe]::Watch()
    [Console]::WriteLine("READY")
    do {
        $match = $engine.Recognize([TimeSpan]::FromSeconds(2))
        if ($null -ne $match -and $match.Confidence -ge $threshold) {
            [Console]::WriteLine("WAKE " + $match.Confidence.ToString([Globalization.CultureInfo]::InvariantCulture))
            $dictation.Enabled = $true
            $wake.Enabled = $false
            $engine.EndSilenceTimeout = [TimeSpan]::FromMilliseconds(1200)
            $engine.EndSilenceTimeoutAmbiguous = [TimeSpan]::FromMilliseconds(1500)
            $speech = $engine.Recognize([TimeSpan]::FromSeconds(5))
            if ($null -eq $speech) { [Console]::WriteLine("END timeout") }
            else { [Console]::WriteLine("END silence") }
            $wake.Enabled = $true
            $dictation.Enabled = $false
            $engine.EndSilenceTimeout = [TimeSpan]::FromMilliseconds(400)
            $engine.EndSilenceTimeoutAmbiguous = [TimeSpan]::FromMilliseconds(750)
        }
    } while (!$env:SAYLO_WAKE_TEST_WAVE)
} catch {
    [Console]::WriteLine("ERROR " + $_.Exception.Message)
    exit 1
} finally {
    if ($null -ne $engine) { $engine.Dispose() }
}
