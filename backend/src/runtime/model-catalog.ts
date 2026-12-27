import type {AgentModel,ProviderId} from '../providers/types.ts';
import type {HistoryStore} from '../storage/history-store.ts';
import {AgentModelCatalogFailures} from '../orca/model-catalog/agent-model-catalog-failures.ts';
import {isPersistedAgentModelCatalogEntryFresh} from '../orca/model-catalog/agent-model-catalog-hydration.ts';
import {withHostModelCatalogAnswer,selectHostModelCatalogSnapshot} from '../orca/model-catalog/host-model-catalog-snapshot-rules.ts';

import {updateNativeChatSessionOptionDefaults} from '../orca/session-options/native-chat-session-option-defaults.ts';
type PickState={model?:string;valuesByModel?:Record<string,Record<string,string>>};
type Entry={models:AgentModel[];verifiedAt:number;complete:boolean;pick:PickState};
export class ModelCatalog {
    private entries=new Map<string,Entry>();
    private pending=new Map<string,Promise<void>>();
    private failures:AgentModelCatalogFailures;
    private store:HistoryStore;
    private now:()=>number;
    private changed:()=>void;
    private closed=false;
    constructor(store:HistoryStore,changed:()=>void,now=Date.now){
        this.store=store;this.now=now;this.changed=changed;
        this.failures=new AgentModelCatalogFailures(now);
    }
    close(){this.closed=true;}
    private key(machine:string,agent:string){return `catalog:${JSON.stringify([machine,agent])}`;}
    private read(key:string){
        let entry=this.entries.get(key);
        if(!entry){
            entry=this.store.getPreference<Entry>(key)??{models:[],verifiedAt:0,complete:false,pick:{}};
            this.entries.set(key,entry);
        }
        return entry;
    }
    private fresh(key:string,agent:string,entry:Entry){
        return isPersistedAgentModelCatalogEntryFresh({agent,fingerprint:key,inputStamp:key,verifiedAt:entry.verifiedAt,
            discovered:{models:entry.models,complete:entry.complete}},this.now());
    }
    view(machine:string,agent:ProviderId){
        const key=this.key(machine,agent),entry=this.read(key);
        const selected=entry.models.find(m=>m.id===entry.pick.model);
        const thinking=selected&&entry.pick.valuesByModel?.[selected.id]?.effort;
        return {machine,agent,models:entry.models,model:selected?.id,
            thinking:thinking&&selected?.reasoning?.includes(thinking)?thinking:undefined,
            stale:!this.fresh(key,agent,entry),failed:this.failures.isActive(key),refreshing:this.pending.has(key)};
    }
    remember(machine:string,agent:ProviderId,model:string,thinking?:string,adopt=true){
        const key=this.key(machine,agent),entry=this.read(key);
        entry.pick=updateNativeChatSessionOptionDefaults({persisted:{[agent]:entry.pick},agent,modelId:model,
            optionId:thinking?'effort':'model',value:thinking??model,adoptModelAsLaunchDefault:adopt})[agent]!;
        this.store.setPreference(key,entry);
    }
    pick(machine:string,agent:ProviderId,model:string,thinking?:string){
        const row=this.view(machine,agent).models.find(m=>m.id===model);
        if(!row||thinking&&!row.reasoning?.includes(thinking))throw Error('模型或思考程度已不可用');
        this.remember(machine,agent,model,thinking);this.changed();
    }
    accept(machine:string,agent:ProviderId,models:AgentModel[],complete=true){
        if(this.closed||!models.length)return;
        const key=this.key(machine,agent),previous=this.read(key);
        const rows=new Map<string,AgentModel>();
        if(!complete)for(const row of previous.models)rows.set(row.id,row);
        const names=new Set<string>(),duplicates=new Set<string>();
        for(const row of models){if(names.has(row.name))duplicates.add(row.name);names.add(row.name);}
        for(const row of models)if(row.id)rows.set(row.id,{...row,
            name:duplicates.has(row.name)&&row.provider?`${row.name} (${row.provider})`:row.name,
            reasoning:row.reasoning??rows.get(row.id)?.reasoning??[]});
        const snapshot=withHostModelCatalogAnswer(undefined,null,{origin:'live-session',models:[...rows.values()],listingNamesConfiguredModel:false});
        const listing=selectHostModelCatalogSnapshot(snapshot,{newLaunch:true,seedsModel:false});
        if(!listing)return;
        const entry={...previous,models:listing.models,complete,verifiedAt:this.now()};
        this.entries.set(key,entry);this.store.setPreference(key,entry);
        this.failures.listed(key,agent,'probe',undefined);this.changed();
    }
    refresh(machine:string,agent:ProviderId,load:()=>Promise<AgentModel[]>,complete=false){
        const key=this.key(machine,agent),held=this.read(key);
        const running=this.pending.get(key);
        if(running)return running;
        if(this.closed||this.failures.isActive(key)||this.fresh(key,agent,held))return Promise.resolve();
        const request=Promise.resolve().then(load).then(rows=>{
            if(this.closed||this.entries.get(key)!==held)return;
            if(!rows.length)throw Error('没有可用的模型目录');
            this.accept(machine,agent,rows,complete);
        }).catch(error=>{
            if(!this.closed&&this.entries.get(key)===held)this.failures.probeFailed(key,agent,error);
        }).finally(()=>{this.pending.delete(key);if(!this.closed)this.changed();});
        this.pending.set(key,request);return request;
    }
}
