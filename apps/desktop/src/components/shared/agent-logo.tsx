import { cn } from "@/lib/utils";
import { getAgentLogo } from "@/lib/agent-logos";

interface AgentLogoProps {
  agentId: string;
  name: string;
  className?: string;
  /** Size in Tailwind h-/w- units. Defaults to "h-5 w-5". */
  size?: "sm" | "md";
}

/**
 * Shared agent avatar — renders the registered logo image or a
 * first-letter fallback in a primary-tinted circle.
 */
export function AgentLogo({
  agentId,
  name,
  className,
  size = "sm",
}: AgentLogoProps) {
  const logoSrc = getAgentLogo(agentId);
  const sizeClass = size === "md" ? "h-8 w-8" : "h-5 w-5";
  const textSize = size === "md" ? "text-xs" : "text-[10px]";

  if (logoSrc) {
    return (
      <img
        src={logoSrc}
        alt={name}
        className={cn(sizeClass, "shrink-0 rounded-sm object-contain", className)}
      />
    );
  }

  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center justify-center rounded-full bg-primary/10 font-semibold text-primary",
        sizeClass,
        textSize,
        className,
      )}
    >
      {name.charAt(0)}
    </span>
  );
}
