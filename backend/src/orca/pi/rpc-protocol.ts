import { z } from 'zod'
import { lazyZodSchema } from '../session-options/lazy-zod-schema.ts'

import { piRpcModelSchema } from './rpc-model-schema.ts'

export const piRpcStateSchema = lazyZodSchema(() =>
  z.looseObject({
    model: piRpcModelSchema.nullish(),
    thinkingLevel: z.string().optional(),
    sessionFile: z.string().min(1),
    sessionId: z.string().optional(),
    isStreaming: z.boolean(),
    isCompacting: z.boolean(),
    autoCompactionEnabled: z.boolean().optional(),
    pendingMessageCount: z.number().int().nonnegative().optional()
  })
)
export type PiRpcState = z.infer<typeof piRpcStateSchema>
