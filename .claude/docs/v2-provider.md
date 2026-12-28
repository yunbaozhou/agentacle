# V2 供应商配置三原语

> 最后更新: 2026-06-27

添加/编辑供应商页面用，不要再走旧 hack。

## `probe_models` — 无状态模型探测

入参 baseUrl/apiKey/authHeader/modelDiscoveryPath/extraHeaders，不落库、不建实例。

取代旧的 create→discover→delete 瞬态实例 hack。`discover_models` 保留供编辑态已保存实例重新发现，二者共用 `v2.rs::probe()` 自由函数。

## `set_models` — 幂等模型同步

按 `(provider_instance_id, model_name)` 幂等 upsert + 删缺失，**保留 model id**（runtime 按 id 引用不漂移）。

**删除守卫**：被某 runtime `model_id` 引用的模型不许删。前端串行 `add_model` 已废弃。

### 重复行处理

`models` 表有唯一索引 `ux_models_instance_name(provider_instance_id, model_name)`。

`set_models` 用 `HashMap<String, Vec<Model>>` 分组（**不能**用 `HashMap<String, Model>`——会折叠重名行，使历史脏重复行对删除/更新都不可见、删不掉且无报错），保留 runtime 引用的那条作 survivor、删多余重复。

启动迁移 `dedup_model_rows` 清理历史重复行（reassign runtime → survivor 再删）后建唯一索引。`add_model` 已改 `ON CONFLICT DO UPDATE`。

## `extra_headers` — 自定义请求头

存 `headers_ref` 单 secret 引用（`instance:{id}:headers` 存 JSON map），与 `key_ref` 同模式、同生命周期（create/update/delete 一致）。

网关侧 `RuntimeTarget.extra_headers` 在 `apply_auth` 末尾循环注入；resolver 从 secret 解 JSON。

## `check_provider_health` — 连通性探测

复用 `probe()` 认证逻辑但只做 GET 到 base URL，返回延迟和 HTTP 状态码。

前端 `HealthIndicator` 组件展示四态：未测 / 检测中 / 连通 / 失败。

## `enabled` — 启用/禁用开关

provider_instance 支持启用/禁用开关，网关侧按 `enabled` 过滤，禁用实例不参与路由。

## 表单渲染规则

表单字段**因 agent 而异**，由 `agent`（protocol/apiKeyEnv/baseUrlEnv）+ 选中 `template`（authHeader/discoveryType/presetModels）驱动渲染，不要硬编码。

无模板 agent（codex/gemini/cursor）靠合成 `custom-proxy` 兜底模板进入自定义模式。
