import {
  Code2,
  Server,
  Settings2,
  type LucideIcon,
} from "lucide-react";
import { cn } from "@/lib/utils";

// Direct Vite asset imports — bundler resolves paths & emits optimised URLs.
import claudeLogo from "@/assets/provider-logos/claude.png";
import openrouterLogo from "@/assets/provider-logos/openrouter.png";
import deepseekLogo from "@/assets/provider-logos/deepseek.png";
import bailianLogo from "@/assets/provider-logos/bailian.jpg";
import kimiLogo from "@/assets/provider-logos/kimi.png";
import minimaxLogo from "@/assets/provider-logos/minimax.png";
import siliconflowLogo from "@/assets/provider-logos/siliconflow.png";
import volcengineLogo from "@/assets/provider-logos/volcengine.png";

/** Map a template `logo` key to a logo image URL. */
const logoImageMap: Record<string, string> = {
  anthropic: claudeLogo,
  openrouter: openrouterLogo,
  deepseek: deepseekLogo,
  bailian: bailianLogo,
  kimi: kimiLogo,
  minimax: minimaxLogo,
  siliconflow: siliconflowLogo,
  volcengine: volcengineLogo,
};

function logoImageUrl(logo?: string | null): string | undefined {
  if (!logo) return undefined;
  return logoImageMap[logo];
}

/** Map a template `logo` key to a Lucide icon (fallback when no image is available). */
export function providerIcon(logo?: string | null): LucideIcon {
  switch (logo) {
    case "custom":
      return Settings2;
    default:
      return Server;
  }
}

export function ProviderMark({
  logo,
  className,
}: {
  logo?: string | null;
  className?: string;
}) {
  const imgUrl = logoImageUrl(logo);
  if (imgUrl) {
    return (
      <img
        src={imgUrl}
        alt=""
        className={cn("shrink-0 rounded-[2px] object-contain", className ?? "h-4 w-4")}
      />
    );
  }
  const Icon = providerIcon(logo);
  return <Icon className={cn("text-current", className)} strokeWidth={1.8} />;
}
