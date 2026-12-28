# Provider templates

Agentacle ships with templates for common model providers so that adding a connection only takes an API key. This page is generated from the JSON files in `apps/desktop/src-tauri/resources/provider_templates/`; those files are the source of truth.

Any other provider that exposes an OpenAI-compatible or Anthropic-compatible endpoint can be added with the **Custom** template.

Model lists change often. If a preset model is missing or retired, use **Fetch models** on the connection, add the model ID by hand, or open a pull request against the template.

## Claude Code

| Provider | Base URL | Preset models |
|---|---|---|
| [Claude Official](https://www.anthropic.com/claude-code) | `https://api.anthropic.com` | `claude-sonnet-4-5`, `claude-opus-4-1`, `claude-haiku-4-5` |
| [百炼（BaiLian Coding）](https://bailian.console.aliyun.com) | `https://coding.dashscope.aliyuncs.com/apps/anthropic` | `qwen3.7-max`, `qwen3.7-plus`, `glm-5.2`, `deepseek-v4-pro`, `deepseek-v4-flash` |
| [百炼（BaiLian）](https://bailian.console.aliyun.com) | `https://dashscope.aliyuncs.com/apps/anthropic` | `qwen3.7-max`, `qwen3.7-plus`, `glm-5.2`, `deepseek-v4-pro`, `deepseek-v4-flash` |
| [DeepSeek](https://platform.deepseek.com) | `https://api.deepseek.com/anthropic` | `deepseek-v4-pro`, `deepseek-v4-flash` |
| [Kimi For Coding](https://www.kimi.com/code/docs/) | `https://api.kimi.com/coding/` | `kimi-k2.7-code` |
| [Kimi](https://platform.moonshot.cn/console) | `https://api.moonshot.cn/anthropic` | `kimi-k2.7-code` |
| [MiniMax en](https://platform.minimax.io) | `https://api.minimax.io/anthropic` | `MiniMax-M2.7` |
| [MiniMax](https://platform.minimaxi.com) | `https://api.minimaxi.com/anthropic` | `MiniMax-M2.7` |
| [OpenRouter](https://openrouter.ai) | `https://openrouter.ai/api/v1` | `anthropic/claude-sonnet-4.6`, `anthropic/claude-opus-4.8`, `anthropic/claude-haiku-4.5` |
| [硅基流动（SiliconFlow）en](https://siliconflow.cn) | `https://api.siliconflow.com/v1` | `MiniMaxAI/MiniMax-M2.7` |
| [硅基流动（SiliconFlow）](https://siliconflow.cn) | `https://api.siliconflow.cn/v1` | `Pro/MiniMaxAI/MiniMax-M2.7` |
| [火山方舟](https://www.volcengine.com/product/ark) | `https://ark.cn-beijing.volces.com/api/v3` | `deepseek-v3-250324`, `deepseek-r1-250528` |
| Custom | your endpoint (OpenAI-compatible or Anthropic Messages) | fetched from the endpoint or entered by hand |

## Codex CLI

| Provider | Base URL | Preset models |
|---|---|---|
| [百炼（BaiLian）](https://bailian.console.aliyun.com) | `https://dashscope.aliyuncs.com/compatible-mode/v1` | `qwen3.7-max`, `qwen3.7-plus`, `glm-5.2`, `deepseek-v4-pro`, `deepseek-v4-flash` |
| [DeepSeek](https://platform.deepseek.com) | `https://api.deepseek.com` | `deepseek-v4-pro`, `deepseek-v4-flash` |
| [Kimi For Coding](https://www.kimi.com/code/docs/) | `https://api.kimi.com/coding/v1` | `kimi-k2.7-code` |
| [Kimi](https://platform.moonshot.cn/console) | `https://api.moonshot.cn/v1` | `kimi-k2.7-code` |
| [MiniMax](https://platform.minimaxi.com) | `https://api.minimaxi.com/v1` | `MiniMax-M2.7` |
| [硅基流动 SiliconFlow](https://siliconflow.cn) | `https://api.siliconflow.cn/v1` | `Pro/MiniMaxAI/MiniMax-M2.7` |
| [火山 Agentplan](https://www.volcengine.com/activity/codingplan) | `https://ark.cn-beijing.volces.com/api/coding/v3` | `ark-code-latest` |
| Custom | your endpoint (OpenAI-compatible or Anthropic Messages) | fetched from the endpoint or entered by hand |

## DeepSeek Harness

| Provider | Base URL | Preset models |
|---|---|---|
| [DeepSeek](https://platform.deepseek.com) | `https://api.deepseek.com` | `deepseek-v4-pro`, `deepseek-v4-flash` |

## Adding a template

1. Copy an existing file in the agent's folder and adjust `id`, `name`, `website`, `defaultBaseUrl`, `protocolType` and `presetModels`.
2. Put the logo, if any, under `apps/desktop/src/assets/provider-logos/` and reference it with `logo`.
3. Increase that agent's number in `version.json` so existing installs pick up the change.
4. Regenerate or edit this page and open a pull request.

Provider names and logos belong to their respective owners. A template only records a public endpoint; it does not imply a partnership.
