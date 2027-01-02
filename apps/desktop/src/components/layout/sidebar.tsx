import {useState,useEffect} from "react";
import {useTranslation} from "react-i18next";
import { PanelsTopLeft, Layers3, Cable, ChartNoAxesCombined, ScrollText, Settings2, CircleHelp, PanelLeftClose, PanelLeftOpen, Bot, Command, MessagesSquare, ArrowUpRight } from "lucide-react";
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

const chat = { id: "session-center", icon: MessagesSquare, label: "chat.title" } as const;
type NavigationItem = typeof pages[number] | typeof chat;
export const navigation: { title: string; items: NavigationItem[] }[] = [
  { title: "deck.workspace", items: [pages[0], chat] },
  { title: "deck.connectionsGroup", items: [pages[1], pages[2], pages[3]] },
  { title: "deck.inspect", items: [pages[5], pages[4]] },
  { title: "", items: [pages[6], pages[7]] },
];
export type NavigationId = PageId | typeof chat.id;

const storageKey="agentacle-sidebar-collapsed";

export function Sidebar({activePage,onNavigate,openSearch}:{activePage:PageId;onNavigate:(p:NavigationId)=>void;openSearch:()=>void}){
 const {t}=useTranslation();
 const [compact,setCompact]=useState(()=>localStorage.getItem(storageKey)==="true");
 useEffect(()=>{
  const toggle=(e:KeyboardEvent)=>{if((e.ctrlKey||e.metaKey)&&e.key.toLowerCase()==="b"){e.preventDefault();setCompact(v=>!v)}};
  window.addEventListener("keydown",toggle);
  return ()=>window.removeEventListener("keydown",toggle);
 },[]);
 useEffect(()=>localStorage.setItem(storageKey,String(compact)),[compact]);
 const group=({title,items}:typeof navigation[number])=><div key={title} className="rd-group">
   {!compact && title && <div className="rd-group-title">{t(title)}</div>}
   {items.map(item=>{const index=pages.findIndex(page=>page.id===item.id);
    const label=t(item.label);
    return <button key={item.id} aria-label={label} title={label+(index>=0?"  Ctrl+"+(index+1):"")} aria-current={activePage===item.id?"page":undefined} onClick={()=>onNavigate(item.id)} className="rd-nav">
     <item.icon size={17} strokeWidth={1.8}/>{!compact && <><span>{label}</span>{item.id===chat.id&&<ArrowUpRight size={13} className="rd-nav-window" aria-hidden/>}</>}
    </button>})}
 </div>;
 return <nav aria-label="Agentacle" className={cn("rd-rail",compact&&"rd-compact")}>
   <div className="rd-brand"><img src={iconMark} alt="" width="32"/>{!compact && <strong>Agentacle</strong>}</div>
   <button className="rd-command" title={t("deck.jump")} onClick={openSearch}><Command size={15}/>{!compact&&<>{t("deck.jump")}<kbd>Ctrl K</kbd></>}</button>
   <div className="min-h-0 flex-1 overflow-y-auto">
    {navigation.slice(0,-1).map(group)}
   </div>
   {group(navigation[navigation.length-1])}
   <button className="rd-nav" title={t(compact?"expandSidebar":"collapseSidebar")} onClick={()=>setCompact(v=>!v)}>
    {compact?<PanelLeftOpen size={16}/>:<><PanelLeftClose size={16}/>{t("collapseSidebar")}<kbd className="ml-auto">Ctrl B</kbd></>}
   </button>
 </nav>
}
