import { useEffect, useState } from "react";
import type { ChatTarget } from "./v2-api";

export const labelsKey = "agentacle-chat-labels";
export async function fingerprint(key: string) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(key));
  return btoa(String.fromCharCode(...new Uint8Array(digest)));
}

export function useSessionAliases(targets: ChatTarget[] | undefined) {
  const [aliases,setAliases]=useState(new Map<string,string>());
  const keys=JSON.stringify(targets?.map(t=>[t.agentId,t.projectId,t.sessionId])??[]);
  useEffect(()=>{
    let generation=0;
    async function refresh() {
      const current=++generation;
      const next=new Map<string,string>();
      try {
        const labels=JSON.parse(localStorage.getItem(labelsKey)??"{}");
        if(Object.keys(labels).length) await Promise.all((JSON.parse(keys) as string[][]).map(async target=>{
          const key=JSON.stringify(target);
          const value=labels[await fingerprint(key)]?.alias;
          if(typeof value==="string" && value.trim())next.set(key,value);
        }));
      } catch { /* The native title remains available without local labels. */ }
      if(current===generation)setAliases(next);
    }
    const changed=(e:StorageEvent)=>{if(e.key===labelsKey)void refresh()};
    window.addEventListener("storage",changed);
    void refresh();
    return ()=>{generation++;window.removeEventListener("storage",changed)};
  },[keys]);
  return aliases;
}
