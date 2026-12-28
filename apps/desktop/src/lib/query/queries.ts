import { useQuery } from "@tanstack/react-query";
import { api } from "@/lib/api";
import type { DetectedAgent } from "@/types";

const fallbackAgents: DetectedAgent[] = [
  { agentId: "claude-code", name: "Claude Code", installed: false, configPaths: [], status: "not-found" },
  { agentId: "codex", name: "Codex CLI", installed: false, configPaths: [], status: "not-found" },
  { agentId: "gemini", name: "Gemini CLI", installed: false, configPaths: [], status: "not-found" },
  { agentId: "cursor", name: "Cursor", installed: false, configPaths: [], status: "not-found" },
  { agentId: "workbuddy", name: "WorkBuddy", installed: false, configPaths: [], status: "not-found" },
  { agentId: "deepseek-harness", name: "DeepSeek Harness", installed: false, configPaths: [], status: "not-found" },
];

export function useAgentsQuery() {
  return useQuery<DetectedAgent[]>({
    queryKey: ["agents"],
    queryFn: async () => {
      try {
        const result = await api.scanAgents();
        return result.length > 0 ? result : fallbackAgents;
      } catch (err) {
        console.error("[useAgentsQuery] Error:", err);
        return fallbackAgents;
      }
    },
    staleTime: 5 * 60 * 1000, // 5 min — avoid re-probing CLIs on every menu switch
  });
}
