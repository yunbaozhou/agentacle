export type AgentStatus = "detected" | "not-found" | "partial" | "unknown";

export interface DetectedAgent {
  agentId: string;
  name: string;
  installed: boolean;
  configPaths: string[];
  activeConfigPath?: string;
  version?: string;
  status: AgentStatus;
}

export type PageId =
  | "dashboard"
  | "agents"
  | "providers"
  | "runtimes"
  | "analytics"
  | "logs"
  | "help"
  | "settings";
export type Locale = "zh" | "en" | "ja";
