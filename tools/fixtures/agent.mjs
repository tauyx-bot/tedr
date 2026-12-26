import {createInterface} from 'node:readline';
const emit=v=>console.log(JSON.stringify(v));
const native=crypto.randomUUID();
for await(const line of createInterface({input:process.stdin})){
    const r=JSON.parse(line);
    if(r.method){
        if(r.id===undefined)continue;
        const result=r.method.startsWith('thread/')?{thread:{id:r.params.threadId??native},model:'fixture'}:
            r.method==='turn/start'?{turn:{id:'turn'}}:r.method==='model/list'?{data:[]}:{userAgent:'fixture'};
        emit({jsonrpc:'2.0',id:r.id,result});
        if(r.method==='turn/start'){
            const event=(method,params)=>emit({jsonrpc:'2.0',method,params});
            event('turn/started',{turn:{id:'turn'}});
            event('item/agentMessage/delta',{itemId:crypto.randomUUID(),delta:'模拟回复 42'});
            event('turn/completed',{turn:{id:'turn',status:'completed'}});
        }
    }else{
        const data=r.type==='get_state'?{sessionFile:'test-'+native+'.jsonl'}:r.type==='get_available_models'?{models:[{id:'deepseek-test',provider:'fixture'}]}:{};
        emit({type:'response',id:r.id,command:r.type,success:true,data});
        if(r.type==='prompt'){
            emit({type:'agent_start'});
            emit({type:'message_update',assistantMessageEvent:{type:'text_delta',delta:'模拟回复 42'}});
            emit({type:'agent_end',messages:[]});
        }
    }
}
