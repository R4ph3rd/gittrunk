import type { QueryClient } from "@tanstack/react-query";
import { avatarKey, fetchAvatars } from "@/ipc/queries";

/** Avatar pixel size requested for graph nodes (drawn at 18 CSS px, 2x for sharpness). */
const AVATAR_SIZE = 64;
const DEBOUNCE_MS = 50;

type Entry = HTMLImageElement | null | "loading";

const cache = new Map<string, Entry>();
const queue = new Map<string, { repo: string; email: string }>();
const waiting = new Set<() => void>();
let timer: ReturnType<typeof setTimeout> | null = null;

function keyOf(repo: string, email: string): string {
  return `${repo}\n${email.trim().toLowerCase()}`;
}

/**
 * Cached image for a commit author of `repo`: an image, `null` (none), `"loading"`, or undefined
 * (never requested).
 */
export function peekAvatarImage(repo: string, email: string): Entry | undefined {
  return cache.get(keyOf(repo, email));
}

function decode(url: string): Promise<HTMLImageElement | null> {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => resolve(img);
    img.onerror = () => resolve(null);
    img.src = url;
    if (typeof img.decode === "function") {
      img.decode().then(
        () => resolve(img),
        () => resolve(null),
      );
    }
  });
}

async function flush(client: QueryClient): Promise<void> {
  timer = null;
  const entries = [...queue];
  queue.clear();
  if (entries.length === 0) return;
  const callbacks = [...waiting];
  waiting.clear();
  const subjects = entries.map(([, { repo, email }]) => ({
    kind: "repoAuthor" as const,
    repo,
    email,
  }));
  try {
    const res = await fetchAvatars(client, subjects, AVATAR_SIZE);
    await Promise.all(
      entries.map(async ([key], i) => {
        const url = res.get(avatarKey(subjects[i]!)) ?? null;
        cache.set(key, url ? await decode(url) : null);
      }),
    );
  } catch {
    for (const [key] of entries) cache.set(key, null);
  }
  for (const cb of callbacks) cb();
}

/**
 * Asks for the avatars of `repo`'s commit authors not seen yet (debounced 50 ms, deduped, cached
 * per module). The backend also matches them against the repository's GitHub or GitLab accounts.
 * `onLoaded` runs once the batch is decoded, so the caller can redraw.
 */
export function requestAvatarImages(
  client: QueryClient,
  repo: string,
  emails: Iterable<string>,
  onLoaded: () => void,
): void {
  let added = false;
  for (const raw of emails) {
    const email = raw.trim().toLowerCase();
    const key = keyOf(repo, email);
    if (!email || cache.has(key)) continue;
    cache.set(key, "loading");
    queue.set(key, { repo, email });
    added = true;
  }
  if (!added) return;
  waiting.add(onLoaded);
  timer ??= setTimeout(() => void flush(client), DEBOUNCE_MS);
}

/** Forgets every decoded image (avatar setting changed, tests). */
export function resetAvatarImages(): void {
  cache.clear();
  queue.clear();
  waiting.clear();
  if (timer) clearTimeout(timer);
  timer = null;
}
