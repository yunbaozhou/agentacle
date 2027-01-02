import {useTranslation} from "react-i18next"
import {useAllProviderInstancesQuery,useMonitorSnapshotQuery,useRuntimesQuery,useV2AgentsQuery} from "@/lib/query/v2-hooks"
import type {RequestScope} from "@/lib/v2-api"

export function RequestFilters({scope,change}:{scope:RequestScope;change:(s:RequestScope)=>void}){
const {t}=useTranslation()
const agents=useV2AgentsQuery()
const projects=useMonitorSnapshotQuery()
const connections=useAllProviderInstancesQuery()
const plans=useRuntimesQuery(scope.agentId)
const projectNames=new Map((projects.data?.agents??[]).filter(a=>!scope.agentId||scope.agentId===a.agentId).flatMap(a=>a.projects.map(p=>[p.projectId,p.name] as const)))
function field(key:keyof RequestScope,label:string,options:{id:string;name:string}[]){
const value=scope[key]??""
return <select title={value||label} aria-label={label} value={value} onChange={e=>{
const next=e.target.value||undefined
if(key==="agentId")change({agentId:next})
else if(key==="providerInstanceId")change({...scope,runtimeId:undefined,providerInstanceId:next})
else change({...scope,[key]:next})
}}>
<option value="">{label}</option>
{value&&!options.some(o=>o.id===value)&&<option value={value}>{value}</option>}
{options.map(o=><option title={o.id} key={o.id} value={o.id}>{o.name}</option>)}
</select>
}
return <>
{field("agentId",t("deck.allAgents"),agents.data??[])}
{field("projectId",t("deck.projects"),Array.from(projectNames,([id,name])=>({id,name:name||id})))}
{field("providerInstanceId",t("deck.connections"),(connections.data??[]).filter(i=>!scope.agentId||i.agentIds.includes(scope.agentId)))}
{(scope.agentId||scope.runtimeId)&&field("runtimeId",t("deck.plans"),(plans.data??[]).filter(p=>!scope.providerInstanceId||scope.providerInstanceId===p.providerInstanceId))}
<details className="rd-advanced">
<summary className="cursor-pointer py-2 text-primary">{scope.sessionId?t("wb.sessionId")+" · "+scope.sessionId:t("deck.advanced")}</summary>
<form className="flex flex-wrap gap-2 py-2" key={JSON.stringify(scope)} onSubmit={event=>{
event.preventDefault()
change(Object.fromEntries(Array.from(new FormData(event.currentTarget),([key,value])=>[key,String(value).trim()]).filter(([,v])=>v)))
}}>
{(["agentId","projectId","sessionId","runtimeId","providerInstanceId"] as const).map(key=><input name={key} defaultValue={scope[key]} key={key} aria-label={t("wb."+key)} placeholder={t("wb."+key)}/>)}
<button className="text-primary">{t("deck.apply")}</button></form>
</details></>
}
