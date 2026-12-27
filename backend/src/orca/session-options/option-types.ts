// Only the option fields consumed by tedr, without Orca's workspace and account contracts.
export type AgentSessionModelOption={
  id:string;label:string;isDefault:boolean;efforts:{value:string;label:string}[]
  defaultEffort?:string;supportsFastMode?:boolean;defaultFastMode?:boolean
}
export type AgentSessionOptionsResult={
  current:{model?:string;effort?:string;confirmed?:string[]}
  models:AgentSessionModelOption[];modelsKnown?:boolean
}
export type AgentSessionCommandsResult={commands:{name:string;kind:string;description?:string}[]}
