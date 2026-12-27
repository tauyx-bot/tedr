// Orca's resume branch only. Herdr owns the process, not Orca's shared-server lease pool.
import {setTimeout as delay} from 'node:timers/promises'
import {RpcError, type JsonRpcClient} from '../../providers/jsonrpc.ts'

export async function resumeThread(connection:JsonRpcClient,threadId:string,cwd?:string){
  const params={threadId,...(cwd?{cwd}:{}),excludeTurns:true}
  let retriedClosing=false,retriedWriter=false
  const resume=async():Promise<any>=>{
    try{return await connection.request('thread/resume',params,60_000)}
    catch(error){
      if(!(error instanceof RpcError)||error.code!==-32600)throw error
      if(!retriedClosing && /\bthread\s+(\S+)\s+is closing\b/i.exec(error.message)?.[1]===threadId){
        retriedClosing=true
      }else if(!retriedWriter && /\bthread\s+(\S+)\s+already has an active writer\b/i.exec(error.message)?.[1]===threadId){
        retriedWriter=true
      }else throw error
      await delay(150)
      return resume()
    }
  }
  return resume()
}
