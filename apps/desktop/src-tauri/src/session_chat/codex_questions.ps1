# The caller supplies JSON on stdin. Emit no transcript or answer text.
$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = [Text.UTF8Encoding]::new($false)
$request = ConvertFrom-Json -InputObject ([Console]::In.ReadToEnd())
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$element = [System.Windows.Automation.AutomationElement]
$scope = [System.Windows.Automation.TreeScope]
$control = [System.Windows.Automation.ControlType]
$walker = [System.Windows.Automation.TreeWalker]::RawViewWalker
$all = [System.Windows.Automation.Condition]::TrueCondition
$invoke = [System.Windows.Automation.InvokePattern]::Pattern
$value = [System.Windows.Automation.ValuePattern]::Pattern
$selection = [System.Windows.Automation.SelectionItemPattern]::Pattern
$uncertain = $false

function Find-CodexWindow {
    $named = [System.Windows.Automation.PropertyCondition]::new($element::NameProperty, $request.title)
    $chrome = [System.Windows.Automation.PropertyCondition]::new($element::ClassNameProperty, 'Chrome_WidgetWin_1')
    foreach ($win in $element::RootElement.FindAll($scope::Children, $chrome)) {
        $process = Get-Process -Id $win.Current.ProcessId -ErrorAction SilentlyContinue
        if ($process.Path -notmatch '\\WindowsApps\\OpenAI\.Codex_[^\\]+__2p2nqsd0c76g0\\app\\(ChatGPT|Codex)\.exe$') { continue }
        foreach ($heading in $win.FindAll($scope::Descendants, $named)) {
            if ($heading.Current.ControlType -eq $control::Button -and !$heading.Current.IsOffscreen -and
                $walker.GetParent($heading).Current.ControlType -eq $control::ToolBar) {
                $win
            }
        }
    }
}

function Normalize-Label([string]$label) {
    return ($label -creplace '\s+', '').Replace([string][char]96, '').Replace('**', '')
}

function Find-Question($window, $question, $last) {
    $button = [System.Windows.Automation.PropertyCondition]::new($element::ControlTypeProperty, $control::Button)
    $skip = @($window.FindAll($scope::Descendants, $button) | Where-Object {
        $_.Current.Name -in @('Skip','跳过','跳過','スキップ') -and !$_.Current.IsOffscreen
    })
    if ($skip.Count -ne 1) { return }
    # Stop at the smallest container that has the question and the skip
    # action. The regular message composer may have its own Send button.
    $card = $skip[0]
    for ($depth = 0; $depth -lt 10; $depth++) {
        $card = $walker.GetParent($card)
        if (!$card) { return }
        $nodes = $card.FindAll($scope::Descendants, $all)
        $title = Normalize-Label $question.title
        $matchesTitle = @($nodes | Where-Object {
            $_.Current.ControlType -eq $control::Text -and (Normalize-Label $_.Current.Name) -ceq $title
        })
        if (!$matchesTitle.Count) {
            # Inline formatting splits a single question into several accessible text nodes.
            $matchesTitle = @($nodes | Where-Object {
                if ($_.Current.ClassName -notmatch 'markdown-prose-text') { return $false }
                $parts = $_.FindAll($scope::Descendants, $all) | Where-Object {
                    $_.Current.ControlType -eq $control::Text
                } | ForEach-Object { $_.Current.Name }
                (Normalize-Label ($parts -join '')) -ceq $title
            })
        }
        if ($title.Length -gt 0 -and $matchesTitle.Count -eq 1) { break }
        if ($card.Current.ClassName -cmatch '(^| )composer-question-open( |$)') { return }
    }
    if ($depth -eq 10) { return }
    $parent = $card
    for ($level = 0; $level -lt 6; $level++) {
        if ($parent.Current.ClassName -cmatch '(^| )composer-question-open( |$)') { break }
        $parent = $walker.GetParent($parent)
    }
    if ($level -eq 6) { return }
    $radios = @($nodes | Where-Object { $_.Current.ControlType -eq $control::RadioButton })
    if ($radios.Count -ne $question.options.Count) { return }
    for ($j = 0; $j -lt $radios.Count; $j++) {
        if ($radios[$j].Current.Name -cne $question.options[$j]) { return }
    }
    $names = if ($last) { @('Send','发送','傳送','送信') } else { @('Next','下一步','下一题','下一題','次へ') }
    $send = @($nodes | Where-Object {
        $_.Current.ControlType -eq $control::Button -and $_.Current.Name -in $names
    })
    $edit = @($nodes | Where-Object { $_.Current.ControlType -eq $control::Edit })
    if ($send.Count -ne 1 -or $edit.Count -ne 1) { return }
    return @{ Skip = $skip[0]; Send = $send[0]; Edit = $edit[0]; Radios = $radios }
}

function Get-AnswerState($panel, [string]$answer, [int]$option) {
    # UIA exposes ProseMirror's trailing break as LF even in an empty editor.
    # Preserve spaces and all other draft text, including embedded line breaks.
    $draft = $panel.Edit.GetCurrentPattern($value).Current.Value -creplace '\r?\n\z', ''
    if ($draft.Length -gt 0 -and $draft -cne $answer) { return 'conflict' }
    $selected = $false
    foreach ($radio in $panel.Radios) {
        if ($radio.GetCurrentPattern($selection).Current.IsSelected) {
            if ($radio.Current.Name -cne $answer) { return 'conflict' }
            $selected = $true
        }
    }
    if ($option -ge 0) {
        if ($selected) { return 'ready' }
    } elseif ($draft -ceq $answer) { return 'ready' }
    return 'empty'
}

try {
    $windows = @(Find-CodexWindow)
    if (!$windows.Count) { exit 2 }
    if ($windows.Count -ne 1) { exit 3 }
    $window = $windows[0]
    for ($i = 0; $i -lt $request.questions.Count; $i++) {
        $question = $request.questions[$i]
        $answer = $request.answers[$i]
        $last = $i -eq ($request.questions.Count - 1)
        $panel = Find-Question $window $question $last
        if (!$panel) { exit 3 }
        $option = [Array]::IndexOf($question.options, $answer)
        $state = Get-AnswerState $panel $answer $option
        if ($state -eq 'conflict') { exit 3 }
        if ($state -eq 'empty') {
            if ($option -ge 0) {
                $radio = $panel.Radios[$option]
                $pattern = $null
                if ($radio.TryGetCurrentPattern($invoke, [ref]$pattern)) { $pattern.Invoke() }
                else { $radio.GetCurrentPattern($selection).Select() }
            } else {
                $panel.Edit.GetCurrentPattern($value).SetValue($answer)
            }
        }
        # Poll only the observed state. Never replay a selection or submission.
        $checks = 4
        for ($check = 0; $check -lt $checks; $check++) {
            if ($state -eq 'empty' -or $check -gt 0) { Start-Sleep -Milliseconds 150 }
            $active = @(Find-CodexWindow)
            if ($active.Count -ne 1 -or ![System.Windows.Automation.Automation]::Compare($active[0], $window)) { exit 3 }
            $panel = Find-Question $window $question $last
            if (!$panel) { exit 3 }
            $state = Get-AnswerState $panel $answer $option
            if ($state -eq 'conflict') { exit 3 }
            $action = if ($answer.Length -gt 0) { $panel.Send } else { $panel.Skip }
            if ($state -eq 'ready' -and $action.Current.IsEnabled -and !$action.Current.IsOffscreen) { break }
        }
        if ($check -eq $checks) { exit 3 }
        $uncertain = $last
        $action.GetCurrentPattern($invoke).Invoke()
        if (!$last) { Start-Sleep -Milliseconds 250 }
    }
    exit 0
} catch {
    if ($uncertain) { exit 4 }
    exit 3
}
