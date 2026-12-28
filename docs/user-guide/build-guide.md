# 构建打包指南

> 本文档详细说明如何从源码构建 Agentacle 桌面应用和 CLI 工具。

---

## 📋 目录

- [环境准备](#环境准备)
- [开发模式](#开发模式)
- [构建生产版本](#构建生产版本)
- [CI/CD 自动发布](#cicd-自动发布)
- [构建产物说明](#构建产物说明)
- [常见问题排查](#常见问题排查)

---

## 环境准备

### 必需软件

| 软件 | 最低版本 | 说明 |
|------|---------|------|
| **Node.js** | 18+ (推荐 LTS) | 前端构建 + Tauri CLI |
| **Rust** | stable (2021 edition) | 后端编译 |
| **npm** | 9+ | 包管理 |
| **Git** | 2.x | 版本控制 |

### 平台特定依赖

#### Windows

```powershell
# 安装 Rust（如果尚未安装）
winget install Rustlang.Rustup
# 重启终端后验证
rustc --version
cargo --version

# 安装 Node.js
winget install OpenJS.NodeJS.LTS

# MSVC 编译工具（通常随 Visual Studio Build Tools 安装）
# 如果没有，安装 Visual Studio Build Tools 并勾选 "Desktop development with C++"
```

#### macOS

```bash
# Xcode Command Line Tools
xcode-select --install

# Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Node.js（推荐 nvm）
brew install node
```

#### Linux (Ubuntu/Debian)

```bash
# 系统依赖（Tauri 需要 WebKit + 系统库）
sudo apt install -y \
  libwebkit2gtk-4.1-dev \
  libappindicator3-dev \
  librsvg2-dev \
  patchelf \
  build-essential \
  libssl-dev

# Rust
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# Node.js
curl -fsSL https://deb.nodesource.com/setup_lts.x | sudo -E bash -
sudo apt install -y nodejs
```

### 克隆项目

```bash
git clone https://github.com/yunbaozhou/agentacle.git
cd agentacle
npm install
```

---

## 开发模式

### 启动开发环境

```bash
# 方式一：从仓库根目录
npm run desktop:dev

# 方式二：从 apps/desktop 目录
cd apps/desktop
npm run dev
```

**开发服务器工作流程：**

1. 从端口 1420 开始扫描可用端口（最多 30 个）
2. 将选定端口写入 `.devport` 文件
3. 同步更新 `tauri.conf.json` 的 `devUrl`
4. 启动 Vite 开发服务器
5. 等待 Vite 就绪后启动 Tauri 应用
6. 退出时自动还原 `tauri.conf.json`

> ⚠️ **不要** 直接运行 `tauri dev`——端口冲突时会崩溃。始终通过 `npm run dev` 启动。

### CLI 开发环境

```powershell
# 必须 dot-source（. 后面有空格）
. .\scripts\dev-setup.ps1
```

脚本会自动：
1. 增量编译 `agt` CLI（首次 ~30s，后续 < 2s）
2. 将 `target/debug` 加入当前 session 的 PATH
3. 验证 `agt` 命令可用

> 每次新开终端都需要重新执行。修改 CLI 代码后重新执行即可（增量编译）。

---

## 构建生产版本

### 完整构建（桌面应用 + 安装包）

```bash
# 从仓库根目录
npm run desktop:build

# 或从 apps/desktop 目录
cd apps/desktop
npx tauri build
```

**构建流程：**

```
1. tsc --noEmit          → TypeScript 类型检查
2. vite build            → 前端打包到 apps/desktop/dist/
3. cargo build --release → Rust 后端编译（release profile）
4. tauri bundler         → 生成平台安装包
```

**Release 编译优化（Cargo.toml）：**
```toml
[profile.release]
panic = "abort"       # 禁用 panic 回溯（减小体积）
codegen-units = 1     # 单线程编译（更好的优化）
lto = true            # 链接时优化
opt-level = "s"       # 优化体积
strip = true          # 移除调试符号
```

### 仅构建前端

```bash
cd apps/desktop
npm run build
# 产物在 apps/desktop/dist/
```

### 仅构建 CLI

```bash
# Debug 版本（开发用）
cargo build -p agentacle-cli

# Release 版本（发布用）
cargo build --release -p agentacle-cli

# 指定目标平台
cargo build --release -p agentacle-cli --target x86_64-pc-windows-msvc
```

### 构建产物位置

| 类型 | 路径 |
|------|------|
| 前端打包 | `apps/desktop/dist/` |
| Rust 二进制 | `target/release/` |
| 安装包 | `apps/desktop/src-tauri/target/release/bundle/` |

安装包具体路径：
```
bundle/
├── nsis/
│   └── Agentacle_1.0.0_x64-setup.exe      # Windows NSIS 安装器
├── dmg/
│   ├── Agentacle_1.0.0_aarch64.dmg         # macOS Apple Silicon
│   └── Agentacle_1.0.0_x64.dmg            # macOS Intel
├── appimage/
│   └── Agentacle_1.0.0_amd64.AppImage      # Linux AppImage
└── deb/
    └── Agentacle_1.0.0_amd64.deb           # Linux Debian 包
```

---

## CI/CD 自动发布

### GitHub Actions 自动构建

项目配置了 GitHub Actions 工作流（`.github/workflows/release.yml`），支持 4 个平台同时构建。

**触发方式：**
- 推送 `v*` 标签（如 `v1.0.0`）
- 手动触发（workflow_dispatch）

**构建矩阵：**

| 平台 | Runner | Rust Target | 产物 |
|------|--------|------------|------|
| Windows x64 | `windows-latest` | `x86_64-pc-windows-msvc` | NSIS 安装器 |
| macOS ARM64 | `macos-latest` | `aarch64-apple-darwin` | DMG |
| macOS x64 | `macos-latest` | `x86_64-apple-darwin` | DMG |
| Linux x64 | `ubuntu-22.04` | `x86_64-unknown-linux-gnu` | AppImage + deb |

### 发布新版本

```bash
# 1. 更新版本号（三个地方同步）
# Cargo.toml (workspace)
# apps/desktop/src-tauri/tauri.conf.json
# apps/desktop/package.json

# 2. 创建并推送 tag
git tag v1.1.0
git push origin v1.1.0

# 3. GitHub Actions 自动构建
# 4. 完成后在 GitHub Releases 页面找到 Draft Release
# 5. 确认无误后点击 "Publish release"
```

### CLI Sidecar 打包流程

CI 构建时，CLI 二进制作为 sidecar 打包进桌面应用：

```bash
# CI 中的构建步骤
cargo build --release -p agentacle-cli --bin agt --target $TARGET
cp "target/$TARGET/release/agt.exe" \
   "apps/desktop/src-tauri/binaries/agt.exe"
```

NSIS 安装器会在安装时将 `agt.exe` 复制到 `%USERPROFILE%\.agentacle\bin\`。

---

## 构建产物说明

### Windows NSIS 安装器

- **文件名**: `Agentacle_1.0.0_x64-setup.exe`
- **安装位置**: `%LOCALAPPDATA%\Agentacle\`（应用本体）
- **CLI 位置**: `%USERPROFILE%\.agentacle\bin\`（agt.exe + shell shims）
- **数据位置**: `%APPDATA%\Agentacle\`（数据库、配置、密钥）
- **PATH 修改**: 自动将 `%USERPROFILE%\.agentacle\bin` 添加到用户 PATH

安装器会：
1. 复制 Agentacle 主程序到安装目录
2. 部署 `agt.exe`，并创建 `agentacle.cmd` / `agentacle.ps1` 别名
3. 创建 shell shims（`claude.cmd`、`codex.cmd`、`gemini.cmd`）
4. 将 bin 目录添加到 PATH 环境变量

### macOS DMG

- **文件名**: `Agentacle_1.0.0_aarch64.dmg`（Apple Silicon）或 `Agentacle_1.0.0_x64.dmg`（Intel）
- **安装方式**: 拖拽到 Applications 文件夹

### Linux AppImage

- **文件名**: `Agentacle_1.0.0_amd64.AppImage`
- **使用方式**:
  ```bash
  chmod +x Agentacle_1.0.0_amd64.AppImage
  ./Agentacle_1.0.0_amd64.AppImage
  ```

### Linux deb

- **文件名**: `Agentacle_1.0.0_amd64.deb`
- **安装方式**:
  ```bash
  sudo dpkg -i Agentacle_1.0.0_amd64.deb
  ```

---

## 常见问题排查

### 端口冲突

**现象**: 开发模式启动失败，报端口占用错误

**解决**:
```bash
# 查看端口占用
netstat -ano | findstr :1420
# 杀掉占用进程或使用 dev.mjs（自动寻找可用端口）
```

### Rust 编译失败

**现象**: `cargo build` 报编译错误

**解决**:
```bash
# 更新 Rust 工具链
rustup update stable

# 清理缓存重新编译
cargo clean
cargo build
```

### 前端 TypeScript 错误

**现象**: `tsc --noEmit` 报错

**解决**:
```bash
cd apps/desktop
npm install   # 确保依赖安装完整
npx tsc --noEmit
```

### Windows 上 tauri.conf.json 被修改

**现象**: `devUrl` 变成了非 1420 的端口

**说明**: 这是 `dev.mjs` 的正常行为——运行时动态修改端口，退出时自动还原。如果异常退出来不及还原，手动改回 `"http://localhost:1420"` 即可。

### Linux 缺少 WebKit 库

**现象**: 构建时报 `libwebkit2gtk-4.1-dev` 找不到

**解决**:
```bash
sudo apt install libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf
```

### 构建时间过长

首次构建 Rust 依赖可能需要 5-10 分钟（取决于网络速度）。后续增量编译通常 < 30 秒。

| 操作 | 预计时间 |
|------|---------|
| 首次完整构建 | 5-10 分钟 |
| 增量构建（仅修改前端） | 10-20 秒 |
| 增量构建（仅修改 Rust） | 30-60 秒 |
| `cargo check`（仅检查，不链接） | 5-10 秒 |
