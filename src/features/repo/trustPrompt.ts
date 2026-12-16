import { create } from "zustand";
import { commands, type RepoInfo } from "@/ipc/bindings";
import { isIpcError, unwrap } from "@/ipc/client";

interface TrustPromptState {
  /** Folder awaiting the user's answer, or null when no prompt is shown. */
  path: string | null;
  resolve: ((trusted: boolean) => void) | null;
  /** Shows the prompt for `path`; resolves with the user's answer. */
  ask: (path: string) => Promise<boolean>;
  answer: (trusted: boolean) => void;
}

export const useTrustPrompt = create<TrustPromptState>((set, get) => ({
  path: null,
  resolve: null,
  ask: (path) =>
    new Promise<boolean>((resolve) => {
      // A newer request supersedes one still on screen.
      get().resolve?.(false);
      set({ path, resolve });
    }),
  answer: (trusted) => {
    const { resolve } = get();
    set({ path: null, resolve: null });
    resolve?.(trusted);
  },
}));

/**
 * Opens a repository, asking once to trust it when git refuses it because its
 * files are owned by another account (common on Windows for folders created
 * elevated, copied from another machine, or on FAT/exFAT and network drives).
 * When the user declines, the original error is rethrown.
 */
export async function openRepoTrusting(path: string): Promise<RepoInfo> {
  try {
    return await unwrap(commands.repoOpen(path));
  } catch (err) {
    if (!isIpcError(err) || err.kind !== "untrustedRepo") throw err;
    if (!(await useTrustPrompt.getState().ask(path))) throw err;
    await unwrap(commands.repoTrust(path));
    return await unwrap(commands.repoOpen(path));
  }
}
