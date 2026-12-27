import { z } from 'zod'
import type {AcpTurnEnding,AcpDialectNotification} from './acp-dialect.ts'
import { lazyZodSchema } from '../session-options/lazy-zod-schema.ts'
import { isPlainRecord } from '../session-options/plain-record.ts'

// Reads only these fields of a reply chunk.
const replyTextSchema = lazyZodSchema(() =>
  z.object({
    update: z.object({
      sessionUpdate: z.literal('agent_message_chunk'),
      content: z.object({ type: z.literal('text'), text: z.string() }),
      messageId: z.string().nullish()
    })
  })
)

/** A reply chunk that is wholly the agent's own failure notice fails the turn in its place. */
export function acpReplyNoticeFailure(
  method: string,
  params: unknown,
  notice: Pick<RegExp, 'test'>,
  cause: Pick<AcpTurnEnding, 'notSignedIn'> = {},
  /** A readable sentence for the notice, its raw words then kept under Details, and any cause
   *  the words name (a usage limit). */
  readable?: (
    notice: string
  ) =>
    | Partial<
        Pick<
          AcpTurnEnding,
          | 'failureDetail'
          | 'failureFrame'
          | 'stopReason'
          | 'usageLimit'
          | 'predictionPermissionDenied'
        >
      >
    | undefined,
  options?: {
    provisional?: boolean
    commitOnlyOnFailure?: boolean
    keyedNotice?: Pick<RegExp, 'test'>
  }
): AcpDialectNotification | undefined {
  // A failed zod parse builds an error, so the many tool updates of a turn skip it.
  const update =
    method === 'session/update' &&
    isPlainRecord(params) &&
    isPlainRecord(params.update) &&
    params.update.sessionUpdate === 'agent_message_chunk'
      ? replyTextSchema.safeParse(params).data?.update
      : undefined
  if (!update) {
    return undefined
  }
  const matcher = update.messageId ? (options?.keyedNotice ?? notice) : notice
  const { text } = update.content
  if (!text || !matcher.test(text)) {
    return undefined
  }
  const words = readable?.(text.trim()) ?? { failureDetail: text.trim() }
  return {
    disposition: 'map',
    failure: { stopReason: 'error', ...cause, ...words },
    ...(options?.provisional ? { provisionalFailure: true as const } : {}),
    ...(options?.commitOnlyOnFailure ? { commitOnlyOnFailure: true as const } : {})
  }
}
