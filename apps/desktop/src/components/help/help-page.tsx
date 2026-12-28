import { useEffect, useMemo, useState } from "react";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { getVersion } from "@tauri-apps/api/app";
import {
  BookOpen,
  CheckCircle2,
  CircleHelp,
  Clipboard,
  Copy,
  type LucideIcon,
  ListChecks,
  Server,
  ShieldCheck,
  Terminal,
  Wrench,
} from "lucide-react";
import { toast } from "sonner";

import { PageHeader } from "@/components/layout/page-header";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Separator } from "@/components/ui/separator";
import { useGatewayStatusQuery } from "@/lib/query/v2-hooks";
import { cn } from "@/lib/utils";

const CLI_COMMANDS = [
  ["agt --version", "helpCliVersionDesc"],
  ["agt install-alias", "helpCliInstallAliasDesc"],
  ["agt claude", "helpCliClaudeDesc"],
  ["agt claude list", "helpCliClaudeListDesc"],
  ["agt claude pick <runtime>", "helpCliClaudePickDesc"],
  ["agt claude set <runtime>", "helpCliClaudeSetDesc"],
  ["agt codex", "helpCliCodexDesc"],
  ["agt gemini", "helpCliGeminiDesc"],
] as const;

const WORKFLOWS = [
  ["helpWorkflowQuickStartTitle", "helpWorkflowQuickStartDesc"],
  ["helpWorkflowTemporaryTitle", "helpWorkflowTemporaryDesc"],
  ["helpWorkflowDefaultTitle", "helpWorkflowDefaultDesc"],
  ["helpWorkflowTakeoverTitle", "helpWorkflowTakeoverDesc"],
] as const;

const TROUBLESHOOTING = [
  ["helpTroubleCommandMissingTitle", "helpTroubleCommandMissingDesc"],
  ["helpTroubleNotRoutedTitle", "helpTroubleNotRoutedDesc"],
  ["helpTroubleGatewayTitle", "helpTroubleGatewayDesc"],
  ["helpTroubleProviderTitle", "helpTroubleProviderDesc"],
  ["helpTroubleWindowsTitle", "helpTroubleWindowsDesc"],
] as const;

const SECURITY_NOTES = [
  "helpSecuritySecretStore",
  "helpSecurityLocalOnly",
  "helpSecurityBackup",
  "helpSecurityBoundary",
] as const;

const AGENTS = ["Claude Code", "Codex CLI", "Gemini CLI"];
const PROVIDERS = ["OpenAI", "Anthropic", "Google", "OpenRouter", "Custom"];

export function HelpPage() {
  const { t, i18n } = useTranslation();
  const { data: gatewayStatus } = useGatewayStatusQuery();
  const [appVersion, setAppVersion] = useState("");

  useEffect(() => {
    getVersion().then(setAppVersion).catch(() => setAppVersion(""));
  }, []);

  const gatewayAddress =
    gatewayStatus?.running && gatewayStatus.address
      ? `http://${gatewayStatus.address}`
      : t("v2GatewayStopped");

  const diagnostics = useMemo(
    () => [
      ["Agentacle", appVersion || t("unknown")],
      [t("helpDiagnosticGateway"), gatewayAddress],
      [t("helpDiagnosticLanguage"), i18n.language],
      [t("helpDiagnosticPlatform"), navigator.platform || t("unknown")],
      [t("helpDiagnosticCli"), "agt --version"],
    ],
    [appVersion, gatewayAddress, i18n.language, t],
  );

  const diagnosticText = diagnostics.map(([label, value]) => `${label}: ${value}`).join("\n");

  const [category,setCategory]=useState("helpQuickStartTitle");
  return (
    <>
      <PageHeader title={t("help")} description={t("helpDesc")}>
        <CopyButton value={diagnosticText} label={t("helpCopyDiagnostics")} />
      </PageHeader>

<div className="rd-subpage">
<div className="rd-categories">
<button aria-pressed={category==="helpQuickStartTitle"} onClick={()=>setCategory("helpQuickStartTitle")}>{t("helpQuickStartTitle")}</button>
<button aria-pressed={category==="deck.cli"} onClick={()=>setCategory("deck.cli")}>{t("deck.cli")}</button>
<button aria-pressed={category==="helpTroubleshootingTitle"} onClick={()=>setCategory("helpTroubleshootingTitle")}>{t("helpTroubleshootingTitle")}</button>
<button aria-pressed={category==="deck.safety"} onClick={()=>setCategory("deck.safety")}>{t("deck.safety")}</button>
</div>
<div className="min-w-0 space-y-4">
{category==="helpQuickStartTitle" && <>
          <SectionCard icon={BookOpen} title={t("helpQuickStartTitle")}>
            <div className="space-y-3">
              {[1, 2, 3].map((step) => (
                <div key={step} className="flex gap-3">
                  <span className="flex h-6 w-6 shrink-0 items-center justify-center rounded-md bg-primary text-xs font-semibold text-primary-foreground">
                    {step}
                  </span>
                  <div>
                    <p className="text-sm font-medium">{t(`helpQuickStart${step}Title`)}</p>
                    <p className="text-xs leading-relaxed text-muted-foreground">
                      {t(`helpQuickStart${step}Desc`)}
                    </p>
                  </div>
                </div>
              ))}
            </div>
          </SectionCard>

          <SectionCard icon={ListChecks} title={t("helpWorkflowsTitle")}>
            <div className="grid gap-3 md:grid-cols-2">
              {WORKFLOWS.map(([titleKey, descKey]) => (
                <InfoBlock key={titleKey} title={t(titleKey)} description={t(descKey)} />
              ))}
            </div>
          </SectionCard>

</>}
{category==="deck.cli" && <>
          <Card>
            <CardHeader className="pb-3">
              <CardTitle className="flex items-center gap-2 text-base">
                <Terminal className="h-4 w-4 text-muted-foreground" />
                {t("helpCliTitle")}
              </CardTitle>
            </CardHeader>
            <CardContent className="space-y-2">
              {CLI_COMMANDS.map(([command, descKey]) => (
                <CommandRow
                  key={command}
                  command={command}
                  description={t(descKey)}
                  copyLabel={t("copy")}
                />
              ))}
            </CardContent>
          </Card>

</>}
{category==="helpTroubleshootingTitle" && <>
          <SectionCard icon={Server} title={t("helpDiagnosticsTitle")}>
            <div className="space-y-2">
              {diagnostics.map(([label, value]) => (
                <StatusRow key={label} label={label} value={value} />
              ))}
            </div>
          </SectionCard>

          <SectionCard icon={Wrench} title={t("helpTroubleshootingTitle")}>
            <div className="divide-y divide-border rounded-md border">
              {TROUBLESHOOTING.map(([titleKey, descKey]) => (
                <div key={titleKey} className="px-3 py-3">
                  <p className="text-sm font-medium">{t(titleKey)}</p>
                  <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
                    {t(descKey)}
                  </p>
                </div>
              ))}
            </div>
          </SectionCard>
</>}
{category==="deck.safety" && <>
          <SectionCard icon={ShieldCheck} title={t("helpSecurityTitle")}>
            <div className="space-y-2">
              {SECURITY_NOTES.map((key) => (
                <div key={key} className="flex gap-2 text-sm">
                  <CheckCircle2 className="mt-0.5 h-4 w-4 shrink-0 text-primary" />
                  <span className="leading-relaxed text-muted-foreground">{t(key)}</span>
                </div>
              ))}
            </div>
          </SectionCard>

          <SectionCard icon={CircleHelp} title={t("helpSupportMatrixTitle")}>
            <SupportBadges title={t("agents")} values={AGENTS} />
            <Separator className="my-3" />
            <SupportBadges title={t("providers")} values={PROVIDERS} />
          </SectionCard>
</>}
</div></div>
    </>
  );
}

function CommandRow({
  command,
  description,
  copyLabel,
}: {
  command: string;
  description: string;
  copyLabel: string;
}) {
  return (
    <div className="grid gap-2 rounded-md border px-3 py-2.5 sm:grid-cols-[minmax(0,220px)_1fr_auto] sm:items-center">
      <code className="min-w-0 break-all rounded bg-muted px-2 py-1 font-mono text-xs text-foreground">
        {command}
      </code>
      <p className="text-xs leading-relaxed text-muted-foreground">{description}</p>
      <CopyButton value={command} label={copyLabel} compact />
    </div>
  );
}

function SectionCard({
  icon: Icon,
  title,
  children,
}: {
  icon: LucideIcon;
  title: string;
  children: ReactNode;
}) {
  return (
    <Card>
      <CardHeader className="pb-3">
        <CardTitle className="flex items-center gap-2 text-base">
          <Icon className="h-4 w-4 text-muted-foreground" />
          {title}
        </CardTitle>
      </CardHeader>
      <CardContent>{children}</CardContent>
    </Card>
  );
}

function InfoBlock({ title, description }: { title: string; description: string }) {
  return (
    <div className="rounded-md border px-3 py-3">
      <p className="text-sm font-medium">{title}</p>
      <p className="mt-1 text-xs leading-relaxed text-muted-foreground">{description}</p>
    </div>
  );
}

function StatusRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex items-center justify-between gap-3 rounded-md px-2 py-2 text-sm hover:bg-muted/50">
      <span className="text-muted-foreground">{label}</span>
      <span className="min-w-0 truncate font-medium">{value}</span>
    </div>
  );
}

function SupportBadges({ title, values }: { title: string; values: string[] }) {
  return (
    <div>
      <p className="mb-2 text-xs font-medium text-muted-foreground">{title}</p>
      <div className="flex flex-wrap gap-2">
        {values.map((value) => (
          <Badge key={value} variant="secondary" className="rounded-md">
            {value}
          </Badge>
        ))}
      </div>
    </div>
  );
}

function CopyButton({
  value,
  label,
  compact,
}: {
  value: string;
  label: string;
  compact?: boolean;
}) {
  const { t } = useTranslation();
  const [copied, setCopied] = useState(false);

  async function handleCopy() {
    try {
      await navigator.clipboard.writeText(value);
      setCopied(true);
      toast.success(t("helpCopied"));
      window.setTimeout(() => setCopied(false), 1200);
    } catch {
      toast.error(t("helpCopyFailed"));
    }
  }

  return (
    <Button
      type="button"
      variant="outline"
      size="sm"
      onClick={handleCopy}
      className={cn("gap-2", compact && "h-8 px-2")}
    >
      {copied ? <Clipboard className="h-3.5 w-3.5" /> : <Copy className="h-3.5 w-3.5" />}
      {!compact && label}
    </Button>
  );
}
