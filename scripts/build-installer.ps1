#!/usr/bin/env pwsh
# build-installer.ps1 — 一键生成 Agentacle 安装包
#
# 用法:
#   .\scripts\build-installer.ps1          # 交互式选择
#   .\scripts\build-installer.ps1 -SkipCLI # 跳过 CLI 编译

param(
    [switch]$SkipCLI
)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Push-Location $Root

# ── 平台检测 ────────────────────────────────────────────────────

$HostOS = if ($IsWindows -or $env:OS -match "Windows") { "windows" }
          elseif ($IsMacOS)                              { "mac" }
          else                                           { "linux" }

# ── 菜单选项 ────────────────────────────────────────────────────

$Options = @(
    @{ Key = "windows"; Label = "Windows  NSIS 安装包 (.exe)";        Bundles = "nsis";          NeedOS = "windows" }
    @{ Key = "mac";     Label = "macOS    DMG 磁盘映像 (.dmg)";       Bundles = "dmg";           NeedOS = "mac" }
    @{ Key = "linux";   Label = "Linux    deb + AppImage";             Bundles = "deb,appimage";  NeedOS = "linux" }
)

function Get-CLIBinaryExt($p) { if ($p -eq "windows") { ".exe" } else { "" } }

function Show-Result($bundleName) {
    $bundleDir = "target\release\bundle\$bundleName"
    if (-not (Test-Path $bundleDir)) { return }
    $files = Get-ChildItem $bundleDir -File -ErrorAction SilentlyContinue
    foreach ($f in $files) {
        $size = [math]::Round($f.Length / 1MB, 2)
        Write-Host "    $($f.Name)  (${size} MB)" -ForegroundColor White
    }
}

# ── 终端兼容性检测 ──────────────────────────────────────────────

function Test-InteractiveConsole {
    # PowerShell ISE / 非交互终端 不支持 ReadKey，回退到数字输入
    try {
        if (-not [Environment]::UserInteractive) { return $false }
        if ($Host.Name -match "ISE")            { return $false }
        $null = [Console]::ReadKey
        return $true
    } catch {
        return $false
    }
}

# ── 交互式菜单（箭头键）─────────────────────────────────────────

function Show-Menu {
    param([int]$Selected)

    if ($script:MenuDrawn) {
        $moveUp = $Options.Count + 4
        Write-Host "`e[${moveUp}A" -NoNewline
    }
    $script:MenuDrawn = $true

    Write-Host "  选择要构建的安装包类型:" -ForegroundColor Cyan
    Write-Host ""

    for ($i = 0; $i -lt $Options.Count; $i++) {
        $opt = $Options[$i]
        $isCurrent = ($i -eq $Selected)
        $unsupported = ($opt.NeedOS -ne $HostOS)

        if ($isCurrent) {
            $suffix = if ($unsupported) { " (需 $($opt.NeedOS))" } else { "" }
            Write-Host "  ▶ $($opt.Label)$suffix" -BackgroundColor Cyan -ForegroundColor Black
        } else {
            if ($unsupported) {
                Write-Host "    $($opt.Label) (需 $($opt.NeedOS))" -ForegroundColor DarkGray
            } else {
                Write-Host "    $($opt.Label)" -ForegroundColor Gray
            }
        }
    }

    Write-Host ""
    Write-Host "  ↑↓ 移动  Enter 确认  Q 退出" -ForegroundColor DarkGray
    Write-Host ""
}

function Get-MenuSelection-Interactive {
    $cursor = 0
    [Console]::CursorVisible = $false

    try {
        while ($true) {
            Show-Menu -Selected $cursor
            $key = [Console]::ReadKey($true)

            switch ($key.Key) {
                "UpArrow" {
                    $cursor--
                    if ($cursor -lt 0) { $cursor = $Options.Count - 1 }
                }
                "DownArrow" {
                    $cursor++
                    if ($cursor -ge $Options.Count) { $cursor = 0 }
                }
                "Enter" { return $cursor }
                { $_ -eq "Q" -or $_ -eq "Escape" } {
                    Write-Host "`n  已取消`n" -ForegroundColor Yellow
                    return -1
                }
            }
        }
    } finally {
        [Console]::CursorVisible = $true
    }
}

# ── 简单菜单（数字输入，兼容 ISE）────────────────────────────────

function Get-MenuSelection-Fallback {
    while ($true) {
        Write-Host ""
        Write-Host "  选择要构建的安装包类型:" -ForegroundColor Cyan
        Write-Host ""

        for ($i = 0; $i -lt $Options.Count; $i++) {
            $opt = $Options[$i]
            $num = $i + 1
            $tag = if ($opt.NeedOS -ne $HostOS) { " [需 $($opt.NeedOS)]" } else { "" }
            Write-Host "    [$num] $($opt.Label)$tag" -ForegroundColor Gray
        }

        Write-Host ""
        $input = Read-Host "  请输入数字 (1-$($Options.Count))，Q 退出"

        if ($input -eq "Q" -or $input -eq "q") {
            Write-Host "  已取消" -ForegroundColor Yellow
            return -1
        }

        if ($input -match "^[1-$($Options.Count)]$") {
            return [int]$input - 1
        }

        Write-Host "  无效输入，请重试" -ForegroundColor Red
    }
}

# ── 开始构建 ────────────────────────────────────────────────────

try {
    Write-Host ""
    Write-Host "  Agentacle Installer Builder" -ForegroundColor White
    Write-Host "  当前系统: $HostOS" -ForegroundColor DarkGray

    $interactive = Test-InteractiveConsole

    if ($interactive) {
        $choice = Get-MenuSelection-Interactive
    } else {
        Write-Host "  (非交互终端，使用数字选择)" -ForegroundColor DarkGray
        $choice = Get-MenuSelection-Fallback
    }

    if ($choice -lt 0) { exit 0 }

    $selected = $Options[$choice]

    # 校验平台兼容性
    if ($selected.NeedOS -ne $HostOS) {
        Write-Host ""
        Write-Host "  ✗ 不支持: $($selected.Label) 只能在 $($selected.NeedOS) 上构建" -ForegroundColor Red
        Write-Host ""
        exit 1
    }

    # 清掉菜单残影
    if ($interactive) { Clear-Host }

    $bundles = $selected.Bundles

    Write-Host ""
    Write-Host "  目标: $($selected.Label)" -ForegroundColor Cyan
    Write-Host ""

    # ── Step 1: 编译 CLI ──────────────────────────────────────

    if (-not $SkipCLI) {
        Write-Host "=== [1/3] 编译 CLI (release) ===" -ForegroundColor Cyan
        cargo build --release -p agentacle-cli --bin agt
        if ($LASTEXITCODE -ne 0) { throw "CLI 编译失败" }
        Write-Host "  完成" -ForegroundColor DarkGray
    } else {
        Write-Host "=== [1/3] 跳过 CLI 编译 ===" -ForegroundColor DarkGray
    }

    # ── Step 2: 复制 CLI 到 resources ─────────────────────────

    Write-Host ""
    Write-Host "=== [2/3] 复制 CLI 到 resources/binaries/ ===" -ForegroundColor Cyan

    $dest = "apps\desktop\src-tauri\resources\binaries"
    $ext = Get-CLIBinaryExt $HostOS
    $src_agt = "target\release\agt$ext"

    if (-not (Test-Path $src_agt)) {
        throw "找不到 CLI 二进制: $src_agt (请先不带 -SkipCLI 运行一次)"
    }

    New-Item -ItemType Directory -Force $dest | Out-Null
    Copy-Item $src_agt "$dest\agt$ext" -Force
    Write-Host "  -> agt$ext copied" -ForegroundColor DarkGray

    # ── Step 3: 构建安装包 ────────────────────────────────────

    Write-Host ""
    Write-Host "=== [3/3] 构建安装包 ($bundles) ===" -ForegroundColor Cyan

    $buildArgs = @("run", "tauri", "--", "build", "--bundles", $bundles)
    npm --prefix apps/desktop @buildArgs
    if ($LASTEXITCODE -ne 0) { throw "安装包构建失败" }

    # ── 输出结果 ──────────────────────────────────────────────

    Write-Host ""
    Write-Host "=== 构建成功 ===" -ForegroundColor Green
    ($bundles -split ",").ForEach({ Show-Result $_ })
    Write-Host ""

} catch {
    Write-Host ""
    Write-Host "  ✗ 构建失败: $_" -ForegroundColor Red
    Write-Host ""
    exit 1
} finally {
    Pop-Location

    # 双击 .ps1 启动时，父进程是 explorer.exe，窗口会随脚本退出而关闭
    # 检测到此情况时暂停，让用户看到结果
    $parentProcess = (Get-Process -Id $PID).Parent
    $launchedByExplorer = $parentProcess -and $parentProcess.ProcessName -eq "explorer"
    if ($launchedByExplorer) {
        Write-Host ""
        Write-Host "按任意键退出..." -ForegroundColor DarkGray
        $null = $Host.UI.RawUI.ReadKey("NoEcho,IncludeKeyDown")
    }
}
