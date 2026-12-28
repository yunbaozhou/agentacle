# 安装指南

> Agentacle 支持 Windows、macOS 和 Linux 三大平台。本文档详细说明各平台的安装步骤。

---

## 📋 目录

- [系统要求](#系统要求)
- [Windows 安装](#windows-安装)
- [macOS 安装](#macos-安装)
- [Linux 安装](#linux-安装)
- [首次使用](#首次使用)
- [卸载](#卸载)
- [升级](#升级)
- [常见问题](#常见问题)

---

> 本文中的文件名和下载链接以 `1.0.0` 为例，安装其他版本时请把其中的版本号换成对应版本。最新版本见 [Releases 页面](https://github.com/yunbaozhou/agentacle/releases/latest)。

## 系统要求

| 平台 | 最低要求 |
|------|---------|
| **Windows** | Windows 10 x64 (1809+) 或 Windows 11 |
| **macOS** | macOS 11 (Big Sur) 或更高 |
| **Linux** | Ubuntu 20.04+ / Fedora 34+ / Arch Linux（需 WebKit2GTK 4.1） |

**磁盘空间**: ~200 MB（应用 + 数据库）

**网络**: 应用本身不需要联网；智能体请求会经本地网关转发到你配置的模型服务商

---

## Windows 安装

### 方式一：NSIS 安装器（推荐）

#### 1. 下载安装器

从 [GitHub Releases](https://github.com/yunbaozhou/agentacle/releases) 下载安装包。请只从本仓库的 Releases 页面获取，不要使用来源不明的安装包。

文件名为 `Agentacle_1.0.0_x64-setup.exe`。

#### 2. 运行安装器

> ⚠️ **如果 Windows 弹出「Windows 已保护你的电脑」—— 这是正常的！**
>
> Agentacle 的安装包暂未做代码签名，所以系统会提示确认。确认安装包来自本仓库的 Releases 页面后，按以下步骤操作：
>
> 1. 点击 **「更多信息」**（蓝色小字链接）
> 2. 点击底部出现的 **「仍要运行」** 按钮
>
> 如果浏览器下载时提示「此文件可能有害」或「无法验证发布者」，选择 **「保留」** 或 **「仍然保留」** 即可。

1. 双击 `Agentacle_1.0.0_x64-setup.exe`
2. 选择安装语言（中文 / 英文）
3. 选择安装路径（默认 `%LOCALAPPDATA%\Agentacle\`）
4. 点击「安装」
5. 等待安装完成，点击「完成」启动应用

#### 3. 安装器自动完成的操作

安装过程中，安装器会自动完成以下操作（**无需手动操作**）：

| 操作 | 说明 |
|------|------|
| 部署主程序 | Agentacle.exe → `%LOCALAPPDATA%\Agentacle\` |
| 部署 CLI 工具 | `agt.exe` → `%USERPROFILE%\.agentacle\bin\` |
| 创建 Shell 代理 | `claude.cmd`、`codex.cmd`、`gemini.cmd` |
| 修改 PATH | 将 `~\.agentacle\bin` 添加到用户 PATH |
| 广播环境变量变更 | 新终端窗口自动生效 |

#### 4. 验证安装

打开新的 PowerShell / CMD 窗口：

```powershell
# 验证 CLI 工具
agt --version

# 验证 Shell 代理已安装
where claude    # 应指向 ~\.agentacle\bin\claude.cmd
where codex     # 应指向 ~\.agentacle\bin\codex.cmd
```

#### 安装路径总览

```
%LOCALAPPDATA%\Agentacle\          ← 应用主程序
  ├── Agentacle.exe
  ├── resources/
  └── ...

%USERPROFILE%\.agentacle\          ← CLI + 配置
  └── bin/
      ├── agt.exe                    ← CLI 主程序
      ├── agentacle.cmd            ← CLI 别名
      ├── agentacle.ps1            ← CLI 别名
      ├── claude.cmd                 ← Claude 代理
      ├── claude.ps1
      ├── codex.cmd                  ← Codex 代理
      ├── codex.ps1
      ├── gemini.cmd                 ← Gemini 代理
      └── gemini.ps1

%APPDATA%\Agentacle\               ← 用户数据
  ├── agentacle_v2.sqlite3         ← 主数据库
  ├── secrets.sqlite3                ← 加密密钥库
  ├── secrets.key                    ← 加密主密钥
  └── preferences.json               ← 用户偏好设置
```

---

## macOS 安装

### 方式一：DMG 安装

#### 1. 下载 DMG

- Apple Silicon (M1/M2/M3/M4): `Agentacle_1.0.0_aarch64.dmg`
- Intel Mac: `Agentacle_1.0.0_x64.dmg`

#### 2. 安装

1. 双击 `.dmg` 文件挂载磁盘映像
2. 将 `Agentacle.app` 拖拽到 `Applications` 文件夹
3. 首次打开时如果提示「无法验证开发者」：
   - 打开 **系统设置 → 隐私与安全性**
   - 点击「仍要打开」

#### 3. CLI 安装（可选）

macOS DMG 不包含自动 CLI 部署。如需 CLI 功能，手动安装：

```bash
# 从 DMG 中的 resources/binaries 复制 agt
cp /Applications/Agentacle.app/Contents/Resources/binaries/agt \
   /usr/local/bin/agt
```

---

## Linux 安装

### 方式一：AppImage（推荐，无需 root）

```bash
# 1. 下载 AppImage
wget https://github.com/yunbaozhou/agentacle/releases/download/v1.0.0/Agentacle_1.0.0_amd64.AppImage

# 2. 添加执行权限
chmod +x Agentacle_1.0.0_amd64.AppImage

# 3. 运行
./Agentacle_1.0.0_amd64.AppImage

# 可选：移到 PATH 中的目录
sudo mv Agentacle_1.0.0_amd64.AppImage /usr/local/bin/agentacle
agentacle
```

### 方式二：deb 包（Debian / Ubuntu）

```bash
# 1. 下载 deb 包
wget https://github.com/yunbaozhou/agentacle/releases/download/v1.0.0/Agentacle_1.0.0_amd64.deb

# 2. 安装
sudo dpkg -i Agentacle_1.0.0_amd64.deb

# 如果依赖缺失，修复依赖
sudo apt --fix-broken install

# 3. 从应用菜单或命令行启动
agentacle
```

### Linux 系统依赖

如果从源码构建或 AppImage 运行报缺少库，安装以下依赖：

```bash
# Ubuntu / Debian
sudo apt install -y \
  libwebkit2gtk-4.1-0 \
  libappindicator3-1 \
  librsvg2-2

# Fedora
sudo dnf install -y \
  webkit2gtk4.1 \
  libappindicator-gtk3 \
  librsvg2

# Arch
sudo pacman -S \
  webkit2gtk-4.1 \
  libappindicator-gtk3 \
  librsvg
```

---

## 首次使用

### 1. 启动 Agentacle

安装完成后启动应用即可使用。Agentacle 完全免费开源，没有账号、试用期或激活步骤。

### 2. 开始使用

主界面包含：

- **仪表板** — 运行时状态总览
- **智能体** — 检测到的 AI Agent 列表
- **服务商** — 管理 Provider 配置
- **运行时** — 创建和管理运行时方案
- **分析** — 用量和成本分析
- **日志** — 请求日志
- **设置** — 主题、语言、数据备份

### 3. 安装 CLI 代理（Windows 自动完成）

Windows 安装器自动完成此步骤。其他平台手动安装：

```bash
# 安装 claude/codex/gemini 命令代理
agt install-alias

# 验证
claude --version   # 应通过 Agentacle 网关启动
```

---

## 卸载

### Windows

1. 打开 **设置 → 应用 → 已安装的应用**
2. 找到 **Agentacle**，点击「卸载」
3. 选择卸载方式：

| 选项 | 说明 |
|------|------|
| **保留数据** | 仅移除程序和 Shell 代理，保留数据库和配置（推荐，方便重装） |
| **删除所有数据** | 移除一切，包括数据库、密钥、配置 |

卸载自动完成：
- 删除 `%USERPROFILE%\.agentacle\` 目录
- 从 PATH 中移除 Agentacle 的 bin 路径
- 删除所有 shell shims（claude.cmd 等）

### macOS

```bash
# 1. 从 Applications 删除应用
rm -rf /Applications/Agentacle.app

# 2. 清理数据（可选）
rm -rf ~/Library/Application\ Support/Agentacle
rm -rf ~/Library/Caches/dev.agentacle.desktop
```

### Linux

```bash
# AppImage: 直接删除文件
rm Agentacle_1.0.0_amd64.AppImage

# deb: 使用 dpkg 卸载
sudo dpkg -r agentacle

# 清理数据（可选）
rm -rf ~/.config/agentacle
rm -rf ~/.local/share/Agentacle
```

---

## 升级

### Windows

1. 下载新版安装包
2. 直接运行安装器——会自动覆盖旧版本
3. 数据库和配置会保留

### macOS

1. 下载新版 DMG
2. 将新版 app 拖入 Applications，选择「替换」

### Linux

```bash
# AppImage: 下载新版替换旧文件
wget -O Agentacle_1.0.0_amd64.AppImage <新版下载链接>
chmod +x Agentacle_1.0.0_amd64.AppImage

# deb: 直接安装新版
sudo dpkg -i Agentacle_1.0.0_amd64.deb
```

### 升级注意事项

- 升级 **不会丢失** 数据库、配置、密钥
- Provider 模板可能在升级后自动更新（版本号机制）
- 建议升级前在 **设置 → 数据备份** 中导出一次数据

---

## 常见问题

### Q: Windows Defender / SmartScreen 报警怎么办？

这是因为安装包暂未做代码签名，Windows SmartScreen 会对未签名的程序发出警告。请先确认安装包来自本仓库的 [Releases 页面](https://github.com/yunbaozhou/agentacle/releases)。

**安装器弹出「Windows 已保护你的电脑」：**
1. 点击「更多信息」（蓝色小字）
2. 点击「仍要运行」

**浏览器下载时提示「此文件可能有害」：**
- Chrome：点击「⋮」→ 选择「保留」
- Edge：点击「⋯」→ 选择「保留」→「仍然保留」

**Windows Defender 实时保护拦截：**
- 打开 **Windows 安全中心 → 病毒和威胁防护 → 保护历史记录**
- 找到被拦截的记录 → 操作 → 选择「允许在设备上」

> 💡 如需自行核对，可以按[构建指南](./build-guide.md)从源码构建安装包。

### Q: macOS 提示「无法验证开发者」？

1. 打开 **系统设置 → 隐私与安全性**
2. 滚动到底部找到 Agentacle
3. 点击「仍要打开」

或使用命令行绕过 Gatekeeper：
```bash
sudo xattr -r -d com.apple.quarantine /Applications/Agentacle.app
```

### Q: 安装后 `agt` 命令找不到？

**原因**: PATH 修改需要新开终端窗口才能生效

**解决**: 关闭当前终端，重新打开一个新的终端窗口

**手动添加 PATH**:
```powershell
# PowerShell（临时，当前 session）
$env:PATH = "$env:USERPROFILE\.agentacle\bin;$env:PATH"
```

### Q: 安装后 `claude` 命令不通过 Agentacle？

**原因**: Shell 代理未安装或 PATH 顺序不对

**解决**:
```powershell
# 检查 claude 命令指向
where claude
# 如果指向的不是 ~\.agentacle\bin\claude.cmd，重新安装代理
agt install-alias
```

### Q: Linux 上 WebKit 库找不到？

```bash
# Ubuntu/Debian
sudo apt install libwebkit2gtk-4.1-0

# 如果系统版本太旧不支持 4.1，需要升级系统或使用 AppImage
```

### Q: 数据目录在哪里？

| 平台 | 路径 |
|------|------|
| Windows | `%APPDATA%\Agentacle\` |
| macOS | `~/Library/Application Support/Agentacle/` |
| Linux | `~/.local/share/Agentacle/` 或 `~/.config/agentacle/` |

可在应用内 **设置 → 数据备份 → 导出** 快速打开数据目录。

### Q: 之前装的是 RuntimeDeck，升级到 Agentacle 要做什么？

Agentacle 是 RuntimeDeck 改名后的版本，命令行从 `rtd` 改为 `agt`。

- **数据**：首次启动会把旧数据复制到新位置（供应商、运行时、密钥、偏好设置、备份），旧目录原样保留。
- **命令**：`rtd` 继续可用，它现在是 `agt` 的别名。
- **Windows**：请在「设置 → 应用」里手动卸载旧的 RuntimeDeck，卸载时选择「否」保留数据。
- **macOS / Linux**：如果以前把 `rtd` 复制到了 `/usr/local/bin`，请删除它，再按上面的步骤安装 `agt`。
- **Codex**：插件使用 `agentacle`，CLI 使用 `agentacle_gateway`。升级启动时，已启用的插件会先备份配置，再迁移受管的旧名称。旧名称不保留别名，绑定旧名称的对话可能无法续聊。
