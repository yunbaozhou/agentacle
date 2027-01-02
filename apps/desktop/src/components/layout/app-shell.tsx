import { useState,useEffect,useRef } from "react";
import { useTranslation } from "react-i18next";
import { Search } from "lucide-react";
import { navigation, type NavigationId } from "./sidebar";
import "./workspace.css";
import { Sidebar } from "@/components/layout/sidebar";
import type { PageId } from "@/types";

interface AppShellProps {
  activePage: PageId;
  onNavigate: (page: NavigationId) => void;
  children: React.ReactNode;
}

export function AppShell({ activePage, onNavigate, children }: AppShellProps) {
  const search=useRef<HTMLDialogElement>(null);
 const field=useRef<HTMLInputElement>(null);
 const [term,setTerm]=useState("");
 const {t}=useTranslation();
 function openSearch(){setTerm("");search.current?.showModal();field.current?.focus()}
 useEffect(()=>{
   const shortcut=(e:KeyboardEvent)=>{if((e.metaKey||e.ctrlKey)&&e.key.toLowerCase()==="k"){e.preventDefault();openSearch()}};
   window.addEventListener("keydown",shortcut);return()=>window.removeEventListener("keydown",shortcut);
 },[]);
 const options=navigation.flatMap(group=>group.items).filter(p=>(t(p.label)+" "+p.id).toLowerCase().includes(term.toLowerCase().trim()));
 function go(p:NavigationId){search.current?.close();onNavigate(p)}
 return <div className="rd-app flex h-screen overflow-hidden">
   <Sidebar activePage={activePage} onNavigate={onNavigate} openSearch={openSearch}/>
   <div className="flex min-w-0 flex-1 flex-col">
    <main key={activePage} className="min-h-0 flex-1 overflow-auto">
     <div className="rd-page" data-page={activePage}>{children}</div>
    </main>
   </div>
   <dialog ref={search} className="rd-switcher" aria-label={t("deck.jump")} onClick={e=>{if(e.target===search.current)search.current.close()}}>
    <div onKeyDown={e=>{
      if(e.key==="ArrowDown"||e.key==="ArrowUp"){
        e.preventDefault();
        const buttons=Array.from(e.currentTarget.querySelectorAll("button"));
        const idx=buttons.findIndex(b=>b===document.activeElement);
        (buttons[idx+(e.key==="ArrowDown"?1:-1)]??field.current)?.focus();
      }
    }}>
      <label className="flex items-center gap-3 border-b px-4 py-3"><Search size={16}/><input ref={field} className="flex-1 bg-transparent outline-none" placeholder={t("deck.jump")} value={term} onChange={e=>setTerm(e.target.value)} onKeyDown={e=>{if(e.key==="Enter"&&options[0])go(options[0].id)}}/><kbd>Esc</kbd></label>
      <div className="p-2">{options.map(p=><button key={p.id} className="rd-nav" onClick={()=>go(p.id)}><p.icon size={16}/>{t(p.label)}</button>)}{!options.length&&<p className="p-4 text-sm">{t("wb.none")}</p>}</div>
    </div>
   </dialog>
 </div>
}
