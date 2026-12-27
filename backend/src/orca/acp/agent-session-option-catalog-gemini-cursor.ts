// The levels `cursor-agent models` ids can name; a listed model offers its own subset.
const CURSOR_CLI_EFFORTS = [
  { value: 'none', label: 'None' },
  { value: 'minimal', label: 'Minimal' },
  { value: 'low', label: 'Low' },
  { value: 'medium', label: 'Medium' },
  { value: 'high', label: 'High' },
  { value: 'xhigh', label: 'XHigh' },
  { value: 'extra-high', label: 'Extra high' },
  { value: 'max', label: 'Max' }
]
// What `cursor-agent models` ids add after the chat server's id: Claude's `-thinking` (its ids
// without it are non-thinking), effort and Fast.
export const CURSOR_CLI_MODEL_SUFFIX = new RegExp(
  `^(-thinking)?(?:-(${CURSOR_CLI_EFFORTS.map(({ value }) => value).join('|')}))?(-fast)?$`
)

// The CLI's gpt-5.3-codex-xhigh (likewise GPT-5.2 and 5.4) is the chat's gpt-5.3-codex at
// `extra-high`, the only spelling that model lists.
export const CURSOR_CHAT_EFFORT_IDS: ReadonlyMap<string, string> = new Map([
  ['xhigh', 'extra-high']
])
// Chat-server Grok generations whose suffixed variants `cursor-agent models` only lists as
// `cursor-<id>-…`; the bare id stays unprefixed. Newer Grok 4.7 ids are never prefixed.
const CURSOR_PREFIXED_CHAT_MODEL_IDS = new Set(['grok-4.5', 'grok-4.6'])

/** Whether an id already names a `cursor-agent models` variant rather than a chat server model. */
function isCursorCliVariant(modelId: string): boolean {
  return [...modelId].some(
    (char, index) => char === '-' && index > 0 && CURSOR_CLI_MODEL_SUFFIX.test(modelId.slice(index))
  )
}
export function composeModelValue(modelId:string,values:{effort?:string;fastMode?:boolean;thinking?:boolean}){
    // The chat server's `default` is the CLI's `auto`.
    if (modelId === 'auto' || modelId === 'default') {
      return 'auto'
    }
    if (isCursorCliVariant(modelId)) {
      return modelId
    }
    // The CLI spells the chat server's `extra-high` as `xhigh`.
    const effort =
      typeof values.effort === 'string' && values.effort
        ? `-${values.effort === 'extra-high' ? 'xhigh' : values.effort}`
        : ''
    const fast = values.fastMode === true ? '-fast' : ''
    // A Claude id without `-thinking` is the non-thinking model; Cursor's Claude models think by default.
    const thinking =
      modelId.startsWith('claude-') &&
      (values.thinking === true || (values.thinking === undefined && (effort || fast)))
        ? '-thinking'
        : ''
    const suffix = `${thinking}${effort}${fast}`
    const prefix = suffix && CURSOR_PREFIXED_CHAT_MODEL_IDS.has(modelId) ? 'cursor-' : ''
    return `${prefix}${modelId}${suffix}`
}
