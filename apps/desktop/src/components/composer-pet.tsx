import appIcon from "@/assets/agentacle-logos/octopus-v6-coral.svg";
import runningIcon from "@/assets/agentacle-logos/octopus-v6-running.svg";
import "./composer-pet.css";

export function ComposerPet({ running }: { running: boolean }) {
  return <div className="sc-pet" data-running={running} aria-hidden="true">
    <img src={running ? runningIcon : appIcon} width={running ? 87 : 60} height={60} alt=""/>
  </div>;
}
