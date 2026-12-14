"""Windows-only integration checks. No microphone, real selection or clipboard access."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parents[1] / "src-tauri/src/studio"
SHELL = ["powershell.exe", "-NoProfile", "-NonInteractive", "-STA", "-Command"]


@unittest.skipUnless(os.name == "nt", "Windows desktop speech required")
class StudioWindows(unittest.TestCase):
    def test_wake_listener_does_not_wait_for_parent_exit(self):
        synthesis = """
        $ErrorActionPreference='Stop'
        Add-Type -AssemblyName System.Speech
        $voice = [System.Speech.Synthesis.SpeechSynthesizer]::new()
        $voice.SetOutputToWaveFile($env:SAYLO_WAKE_TEST_WAVE)
        $voice.SpeakSsml('<speak version="1.0" xmlns="http://www.w3.org/2001/10/synthesis" xml:lang="en-US">Hey say low.<break time="1200ms"/>' + $env:AFTER_WAKE + '<break time="2200ms"/></speak>')
        $voice.Dispose()
        """
        with tempfile.TemporaryDirectory() as directory:
            for speech, reason in [("", "timeout"), ("Make a note about the meeting.", "silence")]:
                env = dict(os.environ, SAYLO_WAKE_TEST_WAVE=str(Path(directory) / "test.wav"),
                           SAYLO_WAKE_CONFIDENCE="0.5", AFTER_WAKE=speech)
                subprocess.run(SHELL + [synthesis], env=env, check=True, timeout=12)
                script = (SCRIPTS / "wake.ps1").read_text()
                with subprocess.Popen(SHELL + [script], env=env, stdin=subprocess.PIPE,
                                      stdout=subprocess.PIPE, stderr=subprocess.PIPE) as worker:
                    try:
                        worker.wait(timeout=12)  # Deliberately leave the pipe open.
                    finally:
                        if worker.poll() is None:
                            worker.kill()
                    output = worker.stdout.read().decode().splitlines()
                    self.assertEqual(worker.returncode, 0, (output, worker.stderr.read()))
                    self.assertEqual(output[0], "READY")
                    self.assertTrue(output[1].startswith("WAKE "))
                    self.assertEqual(output[2], "END " + reason)

    def test_changed_window_refused_before_copy(self):
        script = (SCRIPTS / "desktop.ps1").read_text()
        request = json.dumps({"action": "select", "target": 0})
        outcome = subprocess.run(SHELL + [script], input=request, text=True,
                                 capture_output=True, timeout=12)
        self.assertNotEqual(outcome.returncode, 0)
        self.assertIn("focus", outcome.stderr)

    def test_replacement_checks_and_restores_clipboard(self):
        script = (SCRIPTS / "desktop.ps1").read_text()
        # Replace all Win32 calls and keystrokes with an in-process test double.
        start = script.index("using System;")
        end = script.index('"@ -ReferencedAssemblies', start)
        script = script[:start] + """
using System;
public static class Target {
    public static IntPtr GetForegroundWindow() { return new IntPtr(42); }
    public static bool SetForegroundWindow(IntPtr h) { return true; }
    static uint changes = 1;
    public static uint GetClipboardSequenceNumber() { return changes; }
    static string text = "";
    public static object GetDataObject() { return null; }
    public static string GetText() { return text; }
    public static void SetText(string value) { changes++; text = value; }
    public static void Clear() { Console.Write("restored"); }
    public static void SendWait(string chord) {
        if (chord == "^c") SetText("first");
        if (chord == "^v") Console.Write("paste=" + text + " ");
    }
}
""" + script[end:]
        script = script.replace("[Windows.Forms.Clipboard]", "[Target]")
        script = script.replace("[Windows.Forms.SendKeys]", "[Target]")
        for original, expected in [("first", "paste=second restored"), ("changed", "restored")]:
            request = json.dumps({"action": "replace", "target": 42,
                                  "original": original, "text": "second"})
            outcome = subprocess.run(SHELL + [script], input=request, text=True,
                                     capture_output=True, timeout=12)
            self.assertEqual(outcome.stdout, expected, outcome.stderr)
            self.assertEqual(outcome.returncode == 0, original == "first")


if __name__ == "__main__":
    unittest.main()
