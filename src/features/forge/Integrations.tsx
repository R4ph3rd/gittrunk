import { useState, type FormEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Badge, Button, Input, Label, SegmentedControl, Spinner } from "@/design/components";
import { resetAvatarImages } from "@/features/graph/avatarImages";
import type { AvatarMode } from "@/ipc/bindings";
import {
  invalidateAvatars,
  useClearForgeToken,
  useForgeTokenSource,
  useSetForgeToken,
} from "@/ipc/queries";
import { updateSettings, useSettings } from "@/stores/settings";
import { GITHUB_HOST } from "./gate";
import { errorMessage } from "./helpers";

const STATUS: Record<"forge" | "gitCredential" | "none", string> = {
  forge: "Token saved",
  gitCredential: "Using the HTTPS credential saved for github.com",
  none: "No token: public repositories only, read-only",
};

function GithubToken() {
  const source = useForgeTokenSource(GITHUB_HOST);
  const save = useSetForgeToken();
  const clear = useClearForgeToken();
  const [token, setToken] = useState("");
  const [connected, setConnected] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const onSave = async (e: FormEvent) => {
    e.preventDefault();
    const value = token.trim();
    if (!value) return;
    setError(null);
    setConnected(null);
    try {
      const user = await save.mutateAsync({ host: GITHUB_HOST, token: value });
      setConnected(user.login);
      setToken(""); // the value is never kept or displayed after saving
    } catch (err) {
      setError(errorMessage(err));
    }
  };

  const onRemove = async () => {
    setError(null);
    setConnected(null);
    try {
      await clear.mutateAsync(GITHUB_HOST);
    } catch (err) {
      setError(errorMessage(err));
    }
  };

  return (
    <section
      aria-labelledby="integrations-github"
      className="my-3 rounded-md border border-border bg-surface p-3"
    >
      <h3 id="integrations-github" className="text-base font-medium text-fg">
        GitHub
      </h3>
      <p className="mb-2 text-sm text-fg-muted" role="status">
        {source.data ? STATUS[source.data] : "Checking token…"}
      </p>
      <form className="flex gap-2" onSubmit={(e) => void onSave(e)}>
        <Input
          type="password"
          aria-label="Personal access token"
          placeholder="Paste a personal access token"
          autoComplete="off"
          spellCheck={false}
          value={token}
          onChange={(e) => setToken(e.target.value)}
        />
        <Button type="submit" variant="primary" disabled={!token.trim()} loading={save.isPending}>
          Save
        </Button>
        {source.data === "forge" ? (
          <Button loading={clear.isPending} onClick={() => void onRemove()}>
            Remove
          </Button>
        ) : null}
      </form>
      {connected ? (
        <p role="status" className="mt-1 text-sm text-success">
          Connected as @{connected}
        </p>
      ) : null}
      {error ? (
        <p role="alert" className="mt-1 text-sm text-danger">
          {error}
        </p>
      ) : null}
      <p className="mt-2 text-sm text-fg-muted">
        Use a classic token with the repo scope (or public_repo for public repositories) for issues
        and pull requests, plus the notifications scope for GitHub notifications. Or use a
        fine-grained token with Issues, Pull requests and Contents read and write access;
        fine-grained tokens cannot read notifications. The token is stored in the system keychain
        and never shown again.
      </p>
    </section>
  );
}

function ComingSoon({ id, title, host }: { id: string; title: string; host: string }) {
  return (
    <section
      aria-labelledby={id}
      className="my-3 rounded-md border border-border bg-surface p-3 opacity-80"
    >
      <div className="flex items-center gap-2">
        <h3 id={id} className="text-base font-medium text-fg">
          {title}
        </h3>
        <Badge>Coming soon</Badge>
      </div>
      <p className="mt-1 text-sm text-fg-muted">
        Issues, merge requests and notifications are not available yet. Repositories on {host} still
        work for fetch, pull and push.
      </p>
    </section>
  );
}

function Avatars() {
  const client = useQueryClient();
  const { avatars } = useSettings();
  const [busy, setBusy] = useState(false);

  const change = async (next: AvatarMode) => {
    if (next === avatars) return;
    setBusy(true);
    const result = await updateSettings({ avatars: next });
    if (result.ok) {
      // The graph keeps decoded node images outside the query cache: drop them too.
      resetAvatarImages();
      await invalidateAvatars(client);
    }
    setBusy(false);
  };

  return (
    <section aria-labelledby="integrations-avatars" className="py-3">
      <Label id="integrations-avatars" className="text-base font-medium text-fg">
        Avatars
      </Label>
      <div className="mt-2 flex items-center gap-2">
        <SegmentedControl<AvatarMode>
          aria-label="Avatars"
          value={avatars}
          onValueChange={(v) => void change(v)}
          options={[
            { value: "off", label: "Off" },
            { value: "github", label: "GitHub and GitLab" },
            { value: "githubAndGravatar", label: "Also Gravatar" },
          ]}
        />
        {busy ? <Spinner label="Saving" /> : null}
      </div>
      <p className="mt-2 text-sm text-fg-muted">
        Avatars are downloaded by gittrunk, not by the page. Commit authors are matched to their
        account on the repository&apos;s GitHub or GitLab, which receives their email. Gravatar
        receives a hash of each commit author&apos;s email.
      </p>
    </section>
  );
}

/** Settings > Integrations: GitHub, upcoming forges and the avatar source. */
export function Integrations() {
  return (
    <>
      <GithubToken />
      <ComingSoon id="integrations-gitlab" title="GitLab" host="GitLab" />
      <ComingSoon
        id="integrations-bitbucket"
        title="Bitbucket and Gitea"
        host="Bitbucket and Gitea"
      />
      <Avatars />
    </>
  );
}
