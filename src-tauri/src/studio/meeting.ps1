# Only touch a named TogglePattern in Windows Settings after a workflow approval.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
function Find-QuietToggle {
    $root = [Windows.Automation.AutomationElement]::RootElement
    $byName = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::NameProperty,'Do not disturb')
    foreach ($window in $root.FindAll([Windows.Automation.TreeScope]::Children,[Windows.Automation.Condition]::TrueCondition)) {
        if ($window.Current.Name -ne 'Settings') {continue}
        foreach ($control in $window.FindAll([Windows.Automation.TreeScope]::Descendants,$byName)) {
            $owner = Get-Process -Id $control.Current.ProcessId -ErrorAction SilentlyContinue
            if ($owner.ProcessName -ne 'SystemSettings') {continue}
            $toggle = $null
            if ($control.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern,[ref]$toggle)) {return $toggle}
        }
    }
}
for ($i=0;$i -lt 15;$i++) {
    $toggle = Find-QuietToggle
    if ($null -ne $toggle) {break}
    Start-Sleep -Milliseconds 250
}
if ($null -eq $toggle) {exit 2}
if ($toggle.Current.ToggleState -eq [Windows.Automation.ToggleState]::Off) {
    $toggle.Toggle()
    [Console]::WriteLine('ON')
    [void][Console]::In.ReadLine()
    try {
        if ($toggle.Current.ToggleState -eq [Windows.Automation.ToggleState]::On) { $toggle.Toggle() }
    } catch {
        Start-Process -FilePath 'ms-settings:notifications' -WindowStyle Hidden
        Start-Sleep -Milliseconds 1200
        $toggle = Find-QuietToggle
        if ($null -ne $toggle -and $toggle.Current.ToggleState -eq [Windows.Automation.ToggleState]::On) { $toggle.Toggle() }
    }
}
