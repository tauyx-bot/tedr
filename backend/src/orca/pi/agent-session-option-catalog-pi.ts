/** Pi chats only accept an exact `provider/id`; its CLI fuzzy-matches anything else. */
export function isPiModelOptionId(value: string): boolean {
  const slash = value.indexOf('/')
  return slash > 0 && slash < value.length - 1
}
