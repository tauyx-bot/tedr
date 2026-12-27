import {createInterface} from 'node:readline';
const emit=v=>console.log(JSON.stringify(v));
const native=crypto.randomUUID();
let model={provider:'fixture',id:'deepseek-test'},thinkingLevel='medium';
for await(const line of createInterface({input:process.stdin})){
    const r=JSON.parse(line);
    if(r.method){
        if(r.id===undefined)continue;
        const result=r.method.startsWith('thread/')?{thread:{id:r.params.threadId??native},model:'fixture'}:
            r.method==='turn/start'?{turn:{id:'turn'}}:r.method==='model/list'?{data:[{id:'fixture',displayName:'Fixture Codex',supportedReasoningEfforts:[{reasoningEffort:'medium'},{reasoningEffort:'high'}]}]}:{userAgent:'fixture'};
        emit({jsonrpc:'2.0',id:r.id,result});
        if(r.method==='turn/start'){
            const event=(method,params)=>emit({jsonrpc:'2.0',method,params});
            event('turn/started',{turn:{id:'turn'}});
            event('item/agentMessage/delta',{itemId:crypto.randomUUID(),delta:'模拟回复 42'});
            event('turn/completed',{turn:{id:'turn',status:'completed'}});
        }
    }else{
        if(r.type==='set_model')model={provider:r.provider,id:r.modelId};
        if(r.type==='set_thinking_level')thinkingLevel=r.level;
        const data=r.type==='get_state'?{sessionFile:'test-'+native+'.jsonl',model,thinkingLevel}:r.type==='get_available_models'?{models:[{...model,reasoning:true}]}:{};
        emit({type:'response',id:r.id,command:r.type,success:true,data});
        if(r.type==='prompt'){
            emit({type:'agent_start'});
            emit({type:'message_update',assistantMessageEvent:{type:'text_delta',delta:'模拟回复 42'}});
            emit({type:'agent_end',messages:[]});
        }
    }
}
