import { cn } from "@/lib/utils";
import { getAgentLogo } from "@/lib/agent-logos";

interface AgentTab {
  id: string;
  name: string;
}

interface AgentTabsProps {
  agents: AgentTab[];
  activeId: string;
  onChange: (id: string) => void;
}

export function AgentTabs({agents,activeId,onChange}: AgentTabsProps){
return <div className="rd-tabs">
{agents.map(a=>{const logo=getAgentLogo(a.id);return <button key={a.id} aria-pressed={a.id===activeId} className={cn("flex items-center gap-2")} onClick={()=>onChange(a.id)}>{logo&&<img src={logo} alt="" className="size-4"/>}{a.name}</button>})}
</div>}
