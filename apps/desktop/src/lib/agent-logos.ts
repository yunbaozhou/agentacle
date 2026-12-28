import claudeLogo from "@/assets/agent-logos/claude.png";
import codexLogo from "@/assets/agent-logos/codex.png";
import geminiLogo from "@/assets/agent-logos/gemini_cli.png";
import cursorLogo from "@/assets/agent-logos/cursor.png";
import workbuddyLogo from "@/assets/agent-logos/workbuddy.svg";
import deepseekLogo from "@/assets/provider-logos/deepseek.png";

/**
 * Map agent ID to its logo asset URL.
 * Falls back to undefined when no logo is registered — the caller should render a fallback.
 * Supports both V1 IDs ("claude-code") and V2 IDs ("claude").
 */
const AGENT_LOGOS: Record<string, string> = {
  // V1 IDs
  "claude-code": claudeLogo,
  // V2 IDs
  claude: claudeLogo,
  codex: codexLogo,
  gemini: geminiLogo,
  cursor: cursorLogo,
  workbuddy: workbuddyLogo,
  "deepseek-harness": deepseekLogo,
};

export function getAgentLogo(agentId: string): string | undefined {
  return AGENT_LOGOS[agentId];
}
