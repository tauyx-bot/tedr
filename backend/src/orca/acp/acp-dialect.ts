export const pendingAcpResolution = {
  state: 'pending',
  selectedOptionId: null,
  resolvedBy: null,
  resolvedAt: null
} as const
import type {AgentJournalQuestionItem,AgentSessionPromptResponse} from '../session-options/agent-session-question-answer.ts'
import type {ToolCallUpdate} from './acp-protocol.generated.ts'
export type AcpListedChatModel={model:string;effort?:string;fastMode?:string;thinking?:string}
export type AcpRequestPresentation={body:AgentJournalQuestionItem;reply:(response:AgentSessionPromptResponse|null)=>unknown}
export type AcpRequestSettlement={reply:unknown;plan?:string}
export type AcpTurnEnding={notSignedIn?:boolean;failureDetail?:string;failureFrame?:string;stopReason?:string;usageLimit?:unknown;predictionPermissionDenied?:boolean}
export type AcpDialectNotification={disposition:'map';failure:AcpTurnEnding;provisionalFailure?:true;commitOnlyOnFailure?:true}
export interface AcpDialect {
  clientCapabilities:Record<string,unknown>; fastConfigId:string; thinkingConfigId:string
  chatModelIds:Map<string,string>; unlistedChatModel:(value:string,models:readonly {id:string}[])=>AcpListedChatModel|null
  chatEffortIds:ReadonlyMap<string,string>;sessionlessRequests:string[];detachedReplies:Record<string,unknown>
  request:(method:string,params:unknown)=>AcpRequestPresentation|undefined
  settleRequest:(method:string,params:unknown)=>AcpRequestSettlement|undefined
  normalizeToolUpdate:(update:ToolCallUpdate)=>ToolCallUpdate;diffNullOldTextIsNewFile:boolean
  toolIdleWork:(update:ToolCallUpdate)=>{endsUnreported:true}|undefined
  notification:(method:string,params:unknown)=>AcpDialectNotification|undefined
  skillDescription:(value:{description:string})=>string|null
}
