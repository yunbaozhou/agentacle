---
name: frontend-design
description: 前端设计助手。为本项目(React 18 + TS + Vite + Tauri,原生 CSS)生成 UI 页面/组件、维护设计 token、并对界面做视觉/可用性/可访问性走查。涉及界面布局、样式、组件、配色、间距、响应式、i18n 文案时使用。
---

# 前端设计助手

本项目是 **Tauri 2 桌面应用**,前端栈为 **React 18 + TypeScript + Vite 6**,图标用 `@tabler/icons-react`,样式是**原生 CSS**(集中在 `apps/desktop/src/styles.css`),无 UI 组件库、无原子 CSS。所有设计产出必须贴合这一现状,不要引入 Ant Design / shadcn / Tailwind 等额外依赖,除非用户明确要求。

## 设计 Token(必须遵守)

以下 token 来自 `apps/desktop/src/styles.css`,新建组件/页面时直接复用,不要自创一套不一致的数值。

### 配色(绿色系)
| 用途 | 值 |
|---|---|
| 品牌主色 | `#0f6b57` |
| 页面底色 | `#eef2ee` |
| 正文文字 | `#17211f` |
| 侧边栏/卡片底 | `#f8faf8` |
| 次要文字/标签 | `#51615b` / `#6c7974` |
| 边框 | `#cbd8d1`(输入) / `#d8dfda`(分隔) |
| 控件底色 | `#ffffff` |

新增色值时优先复用上表;确需新色,在 `:root` 里以 CSS 变量声明并说明语义,不要散落硬编码。

### 尺寸与节奏
- 圆角:统一 `8px`
- 控件最小高度:`38px`(input/select/button)
- 内边距:输入框 `0 10px`;侧边栏 `22px 16px`
- 间距以 `8px` 为基准栅格,常用 `6 / 8 / 12 / 16 / 24px`
- 字号:正文继承系统无衬线;辅助文字 `12px`;标题 `16px`

### 字体
```
ui-sans-serif, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif
```

### 布局
- 整体 `app-shell`: `grid-template-columns: 248px minmax(0, 1fr)`
- 侧边栏 `flex column`,`gap: 24px`
- 导航列表 `grid`,`gap: 6px`
- 按钮统一 `inline-flex` + `gap: 8px` + 居中

## 图标
统一从 `@tabler/icons-react` 引入,按需命名导入(tree-shaking)。不要混用 emoji 或其它图标库。

## i18n 文案
项目有 `apps/desktop/src/i18n.ts`。**所有面向用户的文案必须走 i18n**,不要硬编码中/英文字符串到 JSX。新增文案时在 i18n 表里补齐各语言条目。

## 工作模式

根据请求类型分三种模式,先判断属于哪一种再执行:

### 1. 生成模式(做新页面/组件)
- 先确认该组件放哪:`styles.css` 还是独立 `.css` 模块。优先复用已有 class,新增前先 grep 确认没有可复用的。
- 产出包含:TSX 组件 + 对应 CSS + i18n 文案 + 图标引用。
- 遵守上面的 token;布局优先 grid/flex,避免绝对定位拼凑。
- 组件 props 用 TS 接口定义,避免 `any`。

### 2. 规范模式(维护设计系统)
- 改动 token 时,全局评估影响范围:`styles.css` 里改一个变量会影响所有用到它的地方。
- 新增 token 一律放 `:root`,命名带语义(`--color-brand`、`--space-2`),不要用 `--green1` 这类无意义名。
- 改完跑 `npm --prefix apps/desktop run build`(tsc + vite)确认没破坏类型/构建。

### 3. 走查模式(评审现有界面)
按以下维度逐项检查,给出具体到文件行号的问题与建议:
- **视觉一致性**:是否违反上面 token(硬编码色值、不一致圆角/间距)?
- **层级与对齐**:grid/flex 是否合理,有无错位、溢出、`min-width: 0` 缺失导致撑破布局?
- **可用性**:按钮禁用态(`opacity: 0.65`)、hover/focus 反馈、加载/空状态是否覆盖?
- **可访问性**:交互元素是否可键盘聚焦、有 `aria-label`、对比度是否达标(正文对底至少 4.5:1)?
- **i18n**:是否有硬编码文案?
- **性能**:图标是否按需引入、有无不必要重渲染。

## 验证
- 类型与构建:`npm --prefix apps/desktop run build`
- 本地预览:`npm --prefix apps/desktop run dev`(Vite,默认 1420 端口;Tauri 窗口用 `desktop:tauri`)
- 改动后若涉及样式,优先实际运行观察,而非仅凭代码推断。

## 输出约定
- 引用代码用相对路径 markdown 链接,如 [styles.css:42](apps/desktop/src/styles.css#L42)。
- 给出多个方案时先给推荐项及理由,再简述备选,不要平铺罗列。
- 生成的 CSS 与 TSX 分块清晰标注,方便直接粘贴。
