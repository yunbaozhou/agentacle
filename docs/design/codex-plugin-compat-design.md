# Codex 插件兼容 + 设置页面插件模块重构方案 v2

## 一、背景与目标

当前设置页面已有一个「Claude 插件兼容」Card，通过 patch `~/.claude/settings.json` 的 `env` 字段将 IDE 插件请求路由到 Agentacle Gateway（占位符 Key + 本地 Gateway 代理）。

**本次需求：**
1. 新增 Codex 插件兼容 — 同样通过 Gateway 代理模式管理 `~/.codex/auth.json` + `~/.codex/config.toml`
2. 重构设置页插件区域 — 使用 **Tab 页** 切换不同智能体的插件配置

## 二、核心设计原则 — 对齐 Claude 插件模式

### Claude 插件的核心机制（参考实现）

```
settings.json 写入的值          →  实际含义
─────────────────────────────────────────────────
ANTHROPIC_BASE_URL = "http://127.0.0.1:8788"  → 指向本地 Gateway
ANTHROPIC_API_KEY  = "runtimedeck-gateway"    → 占位符，不暴露真 Key
ANTHROPIC_AUTH_TOKEN = "runtimedeck-gateway"  → 占位符

Gateway 拦截请求 → 用 secret store 中的真实 Key 替换占位符 → 转发给实际 Provider
```

### Codex 插件同样的机制

```
auth.json 写入的值              →  实际含义
─────────────────────────────────────────────────
auth_mode = "apikey"                          → 告诉 Codex CLI 使用 API Key 模式
OPENAI_API_KEY = "runtimedeck-gateway"        → 占位符，不暴露真 Key

config.toml 写入的值            →  实际含义
─────────────────────────────────────────────────
model_provider = "<provider_name>"            → 供应商名称（动态，来自运行时）
[model_providers.<provider_name>]
  base_url = "http://127.0.0.1:8788"          → 指向本地 Gateway
  wire_api = "responses"
  requires_openai_auth = true

Gateway 拦截 → 替换真 Key → 转发
```

## 三、配置文件操作细节

### 3.1 `~/.codex/auth.json`（JSON）

**启用时写入：**
```json
{
  "auth_mode": "apikey",
  "OPENAI_API_KEY": "runtimedeck-gateway"
}
```

| 字段 | 值 | 说明 |
|------|-----|------|
| `auth_mode` | `"apikey"` | 字符串，非 null |
| `OPENAI_API_KEY` | `"runtimedeck-gateway"` | 占位符，同 Claude 的 PLACEHOLDER_KEY |

**操作逻辑（完全对齐 Claude 的 `patch_env`/`restore_env` 模式）：**
- 启用前：快照 auth.json 中 `auth_mode` 和 `OPENAI_API_KEY` 的原始值（记录是否存在、原值是什么）
- 写入：merge 方式写入（保留其他字段不动）
- 关闭时：根据快照还原原始值；若原来字段不存在则删除；若文件是 Agentacle 创建的且还原后为空则删除文件

### 3.2 `~/.codex/config.toml`（TOML）

**启用时写入（provider_name 动态获取）：**
```toml
model_provider = "openai"

[model_providers.openai]
name = "OpenAI"
base_url = "http://127.0.0.1:8788"
wire_api = "responses"
requires_openai_auth = true
```

| 字段 | 来源 | 说明 |
|------|------|------|
| `model_provider` | 运行时绑定的供应商实例名 | 顶层路由字段 |
| `[model_providers.<name>].name` | 供应商显示名 | 人类可读 |
| `[model_providers.<name>].base_url` | Gateway 地址 | 本地代理 |
| `[model_providers.<name>].wire_api` | 固定 `"responses"` | Codex 协议 |
| `[model_providers.<name>].requires_openai_auth` | 固定 `true` | 启用鉴权 |

**Provider Name 获取逻辑：**
1. 查询默认 Codex 运行时绑定的 Provider Instance
2. 取 Provider Instance 的 name 作为 provider section key
3. 若无绑定运行时，回退到 `"agentacle"` 作为默认名称

**TOML 操作逻辑（对齐 Claude 的快照/还原模式）：**
- 启用前：快照 `model_provider` 字段原始值 + `[model_providers.<name>]` 表原始值
- 写入：解析 TOML → 合并 managed 字段（保留其他表不动）→ 序列化写回
- 关闭时：根据快照还原；若原来 `model_provider` 不存在则删除；若 `[model_providers.<name>]` 是新增的则删除整个表

### 3.3 备份策略（对齐 Claude）

```
~/.agentacle/backups/codex-plugin-compat/
  └── {timestamp}-{pid}/
        ├── auth.json         ← 原文件备份（或 auth.json.missing 标记）
        └── config.toml       ← 原文件备份（或 config.toml.missing 标记）
```

## 四、前端 UI 设计 — Tab 布局

### 4.1 设置页面插件兼容 Card（重构）

```
┌─────────────────────────────────────────────────────────────┐
│ 🧩 IDE 插件兼容                                    (ⓘ)      │
├─────────────────────────────────────────────────────────────┤
│                                                             │
│  [ Claude ]  [ Codex ]  [ ··· ]     ← Tab 切换              │
│  ──────────                                                 │
│                                                             │
│  ┌─ Claude Tab ─────────────────────────────────────────┐  │
│  │  [Toggle] IDE 插件跟随 Agentacle                   │  │
│  │  ┌────────────────────────────────────────────┐      │  │
│  │  │ 🌐 Gateway          127.0.0.1:8788         │      │  │
│  │  │ 🛡 同步状态          已同步                  │      │  │
│  │  │ 📊 经网关转发        12 次 · 3m 前          │      │  │
│  │  └────────────────────────────────────────────┘      │  │
│  └──────────────────────────────────────────────────────┘  │
│                                                             │
│  ┌─ Codex Tab ──────────────────────────────────────────┐  │
│  │  [Toggle] Codex 插件跟随 Agentacle                 │  │
│  │  ┌────────────────────────────────────────────┐      │  │
│  │  │ 📁 auth.json         ✅ 已同步              │      │  │
│  │  │ 📄 config.toml       ✅ 已同步              │      │  │
│  │  │ 🌐 Gateway           127.0.0.1:8788        │      │  │
│  │  │ 📊 经网关转发        0 次                   │      │  │
│  │  └────────────────────────────────────────────┘      │  │
│  └──────────────────────────────────────────────────────┘  │
│                                                             │
└─────────────────────────────────────────────────────────────┘
```

### 4.2 组件结构

```
settings-page.tsx
  └── <PluginCompatCard>           ← 新组件（从 settings-page 抽取）
        ├── Tab 导航栏 (Claude / Codex)
        ├── <ClaudePluginTab>      ← 现有 Claude 逻辑迁移
        └── <CodexPluginTab>       ← 新增
```

**文件拆分：**
```
components/settings/
  ├── settings-page.tsx              ← 精简，引用 PluginCompatCard
  └── plugin-compat/
        ├── plugin-compat-card.tsx   ← Tab 容器
        ├── claude-plugin-tab.tsx    ← Claude 插件 Tab 内容
        └── codex-plugin-tab.tsx     ← Codex 插件 Tab 内容
```

### 4.3 Runtimes 页面入口更新

`plugin-compat-entry.tsx` 扩展支持 Codex：
- `agentId === "claude"` → Claude 插件开关（现有）
- `agentId === "codex"` → Codex 插件开关（新增）

## 五、后端架构

### 5.1 新增 Rust 模块

```
apps/desktop/src-tauri/src/
  codex_plugin_compat.rs     ← 新模块（严格仿照 claude_plugin_compat.rs）
```

**核心函数对应关系：**

| claude_plugin_compat.rs | codex_plugin_compat.rs |
|--------------------------|------------------------|
| `default_settings_path()` | `default_auth_json_path()` + `default_config_toml_path()` |
| `read_settings_or_empty()` | `read_auth_json_or_empty()` + `read_config_toml_or_empty()` |
| `patch_env()` | `patch_auth_json()` + `patch_config_toml()` |
| `restore_env()` | `restore_auth_json()` + `restore_config_toml()` |
| `backup_settings()` | `backup_codex_configs()` (备份两个文件) |
| `expected_env_for_gateway()` | `expected_auth_json_for_gateway()` + `expected_config_toml_for_gateway()` |
| `settings_env_matches()` | `auth_json_matches()` + `config_toml_matches()` |
| `snapshot_values()` | 同上，但覆盖两个文件的所有 managed 字段 |

### 5.2 Tauri Commands（新增 2 个）

| Command | 参数 | 返回 |
|---------|------|------|
| `codex_plugin_compat_status` | — | `CodexPluginCompatStatus` |
| `set_codex_plugin_compat(enabled: bool)` | `enabled` | `CodexPluginCompatStatus` |

**注意**：不需要单独的 `set_api_key` command。API Key 使用占位符 `"runtimedeck-gateway"`（同 Claude），真实 Key 通过 Gateway 的 secret store 注入。

### 5.3 Status 结构

```rust
pub struct CodexPluginCompatStatus {
    pub enabled: bool,
    pub synced: bool,                     // auth.json + config.toml 均匹配
    pub auth_json_path: String,           // ~/.codex/auth.json
    pub config_toml_path: String,         // ~/.codex/config.toml
    pub auth_json_synced: bool,
    pub config_toml_synced: bool,
    pub gateway_address: String,          // http://127.0.0.1:8788
    pub provider_name: String,            // 供应商名称（如 "openai"）
    pub last_synced_at: Option<String>,
    pub last_backup_path: Option<String>,
    pub issue: Option<String>,            // i18n key
    pub gateway_running: bool,
    pub routed_request_count: Option<u64>,
    pub last_request_at: Option<String>,
}
```

### 5.4 State 结构（持久化）

```rust
struct CompatState {
    enabled: bool,
    auth_json_path: PathBuf,
    config_toml_path: PathBuf,
    // auth.json 快照
    previous_auth_json_existed: bool,
    previous_auth_values: BTreeMap<String, Option<Value>>,
    // config.toml 快照
    previous_config_toml_existed: bool,
    previous_model_provider: Option<String>,
    previous_provider_table: Option<toml::Value>,
    // 通用
    last_synced_at: String,
    last_backup_path: Option<PathBuf>,
    gateway_request_count_baseline: Option<u64>,
}
```

### 5.5 TOML 处理

新增依赖：`toml = "0.8"`（workspace）

```rust
// 读取
fn read_config_toml_or_empty(path: &Path) -> Result<toml::Value, String> {
    if !path.exists() { return Ok(toml::Value::Table(Default::default())); }
    let raw = fs::read_to_string(path)?;
    toml::from_str(&raw).map_err(...)
}

// 写入 managed 字段
fn patch_config_toml(config: &mut toml::Value, provider_name: &str, gateway_url: &str) {
    // 设置 model_provider
    // 设置 [model_providers.<provider_name>] 子表
}

// 还原
fn restore_config_toml(config: &mut toml::Value, state: &CompatState) {
    // 根据快照还原或删除 managed 字段
}

// 序列化写回
fn write_config_toml(path: &Path, config: &toml::Value) -> Result<(), String> {
    let content = toml::to_string_pretty(config)?;
    atomic_write(path, content.as_bytes())
}
```

### 5.6 三步注册法

1. `permissions/Agentacle.toml` — 新增 `codex-plugin-compat-status` + `set-codex-plugin-compat`
2. `capabilities/default.json` — 启用
3. `src/lib.rs` — `mod codex_plugin_compat;` + invoke_handler 注册

### 5.7 Cargo.toml 变更

```toml
# workspace Cargo.toml [workspace.dependencies]
toml = "0.8"

# apps/desktop/src-tauri/Cargo.toml
toml.workspace = true
```

## 六、前端数据层

### 6.1 v2-api.ts

```typescript
export interface CodexPluginCompatStatus {
  enabled: boolean;
  synced: boolean;
  authJsonPath: string;
  configTomlPath: string;
  authJsonSynced: boolean;
  configTomlSynced: boolean;
  gatewayAddress: string;
  providerName: string;
  lastSyncedAt: string | null;
  lastBackupPath: string | null;
  issue: string | null;
  gatewayRunning: boolean;
  routedRequestCount: number | null;
  lastRequestAt: string | null;
}

// v2Api 新增
getCodexPluginCompatStatus: () =>
  safeInvoke<CodexPluginCompatStatus>("codex_plugin_compat_status"),
setCodexPluginCompat: (enabled: boolean) =>
  safeInvoke<CodexPluginCompatStatus>("set_codex_plugin_compat", { enabled }),
```

### 6.2 v2-hooks.ts

```typescript
export function useCodexPluginCompatStatusQuery() {
  return useQuery({
    queryKey: ["v2", "codex-plugin-compat"],
    queryFn: () => v2Api.getCodexPluginCompatStatus(),
    refetchInterval: 5000,
  });
}

export function useSetCodexPluginCompatMutation() {
  // 同 Claude 模式：optimistic update + invalidate gateway-status
}
```

## 七、i18n

### zh.json 新增

```json
"codexPluginCompatTitle": "Codex 插件兼容",
"codexPluginCompatOn": "Codex 插件跟随 Agentacle",
"codexPluginCompatOff": "Codex 插件路由未开启",
"codexPluginCompatDesc": "开启后，Agentacle 管理 Codex 的 auth.json 和 config.toml，将请求路由到本地 Gateway。真实 API Key 仍保存在 Agentacle。",
"codexPluginCompatAuthJson": "auth.json",
"codexPluginCompatConfigToml": "config.toml",
"codexPluginCompatConfigured": "已同步",
"codexPluginCompatNotConfigured": "未配置",
"codexPluginCompatEnabled": "已开启 Codex 插件兼容",
"codexPluginCompatDisabled": "已关闭 Codex 插件兼容，已恢复原配置",
"codexPluginCompatIssueDrifted": "Codex 配置文件与 Agentacle 不同步，已自动关闭插件兼容。",
"codexPluginCompatIssueStale": "Codex 配置文件中仍包含 Agentacle 管理的值。",
"pluginTabClaude": "Claude",
"pluginTabCodex": "Codex",
"pluginCompatSectionTitle": "IDE 插件兼容"
```

## 八、实现步骤

| # | 步骤 | 涉及文件 |
|---|------|----------|
| 1 | 添加 `toml` crate 依赖 | `Cargo.toml`（workspace + desktop） |
| 2 | 新建 `codex_plugin_compat.rs`（仿 claude_plugin_compat.rs） | `src-tauri/src/` |
| 3 | 三步注册 Tauri commands | `lib.rs` + `permissions/` + `capabilities/` |
| 4 | 前端 API + hooks | `v2-api.ts` + `v2-hooks.ts` |
| 5 | 抽取 PluginCompatCard + Tab 组件 | `components/settings/plugin-compat/` |
| 6 | 重构 settings-page.tsx 引用新组件 | `settings-page.tsx` |
| 7 | 更新 Runtimes 页面 plugin-compat-entry | `plugin-compat-entry.tsx` |
| 8 | i18n 文案 | `zh.json` + `en.json` |
| 9 | 测试验证 | `cargo test` + 手动开关验证文件还原 |

## 九、验收标准

1. ✅ 开启后 `~/.codex/auth.json` 包含 `auth_mode: "apikey"` + `OPENAI_API_KEY: "runtimedeck-gateway"`（占位符，非明文）
2. ✅ 开启后 `~/.codex/config.toml` 包含 `model_provider = "<provider_name>"` + `[model_providers.<name>]` 指向 Gateway
3. ✅ 文件不存在时自动创建（含 `~/.codex/` 目录）
4. ✅ 字段已存在时覆盖，不存在时新增，其他字段/表不受影响
5. ✅ **关闭时完整还原**：auth.json 和 config.toml 的原始值均恢复（包括字段不存在时删除）
6. ✅ 设置页面插件区域使用 **Tab 页** 切换 Claude / Codex
7. ✅ 状态面板分别显示 auth.json 和 config.toml 的同步状态
8. ✅ Provider name 来自运行时绑定的供应商实例名（非硬编码）
