import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

// Local inline data only. Never interpret an agent-supplied string as a path or URL.
const cache = new Map<string, { extension: string; data: string }>();
let bytes = 0;
function remember(raw: unknown, pi: boolean): string | null {
  if (typeof raw !== 'string' || raw.length > 8 * 1024 * 1024) return null;
  const prefix = /^data:image\/(png|jpeg|jpg|gif|webp);base64,/i.exec(raw);
  if (!prefix && !pi) return null;
  const data = raw.slice(prefix?.[0].length ?? 0);
  if (!data || !/^[A-Za-z0-9+/]+={0,2}$/.test(data)) return null;
  const head = Buffer.from(data.slice(0, 48), 'base64');
  const extension = head.subarray(0, 8).toString('hex') === '89504e470d0a1a0a' ? '.png'
    : head.subarray(0, 3).toString('hex') === 'ffd8ff' ? '.jpg'
    : /^GIF8[79]a/.test(head.toString('ascii')) ? '.gif'
    : head.toString('ascii', 0, 4) === 'RIFF' && head.toString('ascii', 8, 12) === 'WEBP' ? '.webp' : null;
  if (!extension) return null;
  const ref = createHash('sha256').update(data).digest('hex');
  if (cache.delete(ref)) bytes -= data.length;
  cache.set(ref, { extension, data });
  bytes += data.length;
  while (bytes > 24 * 1024 * 1024 || cache.size > 128) {
    const first = cache.keys().next().value!;
    bytes -= cache.get(first)!.data.length;
    cache.delete(first);
  }
  return ref;
}

export function imageMetadata(content: unknown) {
  const imageRefs: (string | null)[] = [];
  if (Array.isArray(content)) for (const part of content) {
    if (part?.type === 'input_image' || part?.type === 'image_url') imageRefs.push(remember(part.image_url?.url ?? part.image_url, false));
    // Cursor files a picture's bytes as hex.
    else if (part?.type === 'image' && typeof part.image?.hex === 'string') imageRefs.push(part.image.hex.length > 12 * 1024 * 1024 ? null : remember(Buffer.from(part.image.hex, 'hex').toString('base64'), true));
    else if (part?.type === 'image') imageRefs.push(remember(part.data ?? part.source?.data, true));
  }
  return imageRefs.length ? { images: imageRefs.length, imageRefs } : {};
}

export function readInlineImage(ref: string) {
  const entry = cache.get(ref);
  if (entry) return { extension: entry.extension, bytes: Buffer.from(entry.data, 'base64') };
  if (!keptIn || !/^[0-9a-f]{64}$/.test(ref)) return null;
  for (const extension of ['.png', '.jpg', '.gif', '.webp']) {
    const path = join(keptIn, ref + extension);
    if (existsSync(path)) return { extension, bytes: readFileSync(path) };
  }
  return null;
}

// Cursor's CLI takes no pictures, only text, but opens a file it is told about. Such pictures are kept
// in our own directory under their hash: the history then needs that name only, never a path from a chat.
let keptIn = '';
export function keepImagesIn(directory: string): void {
  keptIn = directory;
}

/** Stores a picture for an agent that reads the file itself; null when it isn't one we can show. */
export function keepImage(data: string): string | null {
  const ref = keptIn ? remember(data, true) : null;
  if (!ref) return null;
  const entry = cache.get(ref);
  if (!entry) return null;
  const path = join(keptIn, ref + entry.extension);
  if (!existsSync(path)) {
    mkdirSync(keptIn, { recursive: true });
    writeFileSync(path, Buffer.from(entry.data, 'base64'));
  }
  return path;
}

/** The message as Cursor's CLI gets it. */
export function withImagePaths(text: string, paths: string[]): string {
  if (!paths.length) return text;
  return `${text}\n\n<attached_images>\nThe user sent these pictures with this message. Open each file with your read tool before you answer.\n` +
    `${paths.map((path) => `<image path="${path}" />`).join('\n')}\n</attached_images>`;
}

/** The reverse, for the history: what was typed, and the pictures by their hash. */
export function splitImagePaths(text: string): { text: string; images?: number; imageRefs?: (string | null)[] } {
  const block = /\s*<attached_images>\n([\s\S]*?)\n<\/attached_images>\s*$/.exec(text);
  const paths = block ? [...block[1]!.matchAll(/<image path="([^"]*)" \/>/g)] : [];
  if (!block || !paths.length) return { text };
  const imageRefs = paths.map((match) => /(?:^|[\\/])([0-9a-f]{64})\.(?:png|jpg|gif|webp)$/.exec(match[1]!)?.[1] ?? null);
  return { text: text.slice(0, block.index).trim(), images: imageRefs.length, imageRefs };
}

export function rememberSentImage(data: string) {
  return remember(data, true);
}
