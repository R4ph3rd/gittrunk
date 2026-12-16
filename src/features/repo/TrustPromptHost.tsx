import { AlertDialog } from "@/design/components";
import { useTrustPrompt } from "./trustPrompt";

/** The "Trust this folder?" confirmation shown by `openRepoTrusting`. */
export function TrustPromptHost() {
  const path = useTrustPrompt((s) => s.path);
  const answer = useTrustPrompt((s) => s.answer);
  return (
    <AlertDialog
      open={path !== null}
      onOpenChange={(open) => {
        if (!open) answer(false);
      }}
      title="Trust this folder?"
      description="Git protects you from repositories owned by another account. This folder belongs to a different owner than your user, which often happens with folders created as administrator, copied from another computer, or on external and network drives. Only trust it if you know where it comes from."
      preview={path}
      confirmLabel="Trust and open"
      destructive={false}
      onConfirm={() => answer(true)}
    />
  );
}
