import {useState,useEffect} from "react";
import {useTranslation} from "react-i18next";
import { PanelsTopLeft, Layers3, Cable, ChartNoAxesCombined, ScrollText, Settings2, CircleHelp, PanelLeftClose, PanelLeftOpen, Bot, Command } from "lucide-react";
import type { PageId } from "@/types";
import iconMark from "@/assets/agentacle-logos/octopus-v6-coral.svg";
import {cn} from "@/lib/utils";

export const pages = [
  {id:"dashboard",icon:PanelsTopLeft,label:"dashboard"},
  {id:"agents",icon:Bot,label:"agents"},
  {id:"providers",icon:Cable,label:"providers"},
  {id:"runtimes",icon:Layers3,label:"runtimes"},
  {id:"logs",icon:ScrollText,label:"logs"},
  {id:"analytics",icon:ChartNoAxesCombined,label:"analytics"},
  {id:"settings",icon:Settings2,label:"settings"},
  {id:"help",icon:CircleHelp,label:"help"},
] as const;

const storageKey="agentacle-sidebar-collapsed";

export function Sidebar({activePage,onNavigate,openSearch}:{activePage:PageId;onNavigate:(p:PageId)=>void;openSearch:()=>void}){
 const {t}=useTranslation();
 const [compact,setCompact]=useState(()=>localStorage.getItem(storageKey)==="true");
 useEffect(()=>{
  const toggle=(e:KeyboardEvent)=>{if((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==="b"){e.preventDefault();setCompact(v=>!v)}};
  window.addEventListener("keydown",toggle);
  return ()=>window.removeEventListener("keydown",toggle);
 },[]);
 useEffect(()=>localStorage.setItem(storageKey,String(compact)),[compact]);
 const group=(title:string,items:number[])=><div className="rd-group">
   {!compact && title && <div className="rd-group-title">{t(title)}</div>}
   {items.map(index=>{const item=pages[index];if(!item)return null;
    const label=t(item.label);
    return <button key={item.id} aria-label={label} title={label+(index<8?"  Ctrl+"+(index+1):"")} aria-current={activePage===item.id?"page":undefined} onClick={()=>onNavigate(item.id)} className="rd-nav">
     <item.icon size={17} strokeWidth={1.8}/>{!compact && <><span>{label}</span></>}
    </button>})}
 </div>;
 return <nav aria-label="Agentacle" className={cn("rd-rail",compact&&"rd-compact")}>
   <div className="rd-brand"><img src={iconMark} alt="" width="32"/>{!compact && <strong>Agentacle</strong>}</div>
   <button className="rd-command" title={t("deck.jump")} onClick={openSearch}><Command size={15}/>{!compact&&<>{t("deck.jump")}<kbd>Ctrl K</kbd></>}</button>
   <div className="min-h-0 flex-1 overflow-y-auto">
    {group("deck.workspace",[0,1,2,3])}
    {group("deck.inspect",[4,5])}
   </div>
   {group("",[6,7,8])}
   <button className="rd-nav" title={t(compact?"expandSidebar":"collapseSidebar")} onClick={()=>setCompact(v=>!v)}>
    {compact?<PanelLeftOpen size={16}/>:<><PanelLeftClose size={16}/>{t("collapseSidebar")}<kbd className="ml-auto">Ctrl B</kbd></>}
   </button>
 </nav>
}
