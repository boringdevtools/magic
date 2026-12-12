import { authStore, githubProfileStore } from '@kaihuman/core';
import { Button } from '@kaihuman/ui';
import { useState } from 'preact/hooks';
import { parseCliRequest, submitCliCallback } from '../lib/cli-callback';

const SHELL =
  'flex h-screen w-full flex-col items-center justify-center bg-nexus-bg text-nexus-text font-sans';

export function AuthCli() {
  const [sent, setSent] = useState(false);
  const [errorMsg, setErrorMsg] = useState('');

  if (!authStore.isAuthenticated.value) {
    return (
      <div class={SHELL}>
        <div class="max-w-md space-y-8 rounded-lg border border-nexus-border bg-nexus-panel p-10 shadow-2xl text-center">
          <h2 class="text-2xl font-bold text-white">kaihuman CLI</h2>
          <p class="text-nexus-muted">
            Sign in to connect your terminal to your continuous improvement system.
          </p>
          <Button onClick={() => authStore.login()} label="Login to Continue" className="w-full" />
        </div>
      </div>
    );
  }

  const request = parseCliRequest(window.location.search);
  const error = request.ok ? errorMsg : request.message;
  if (error || !request.ok) {
    return (
      <div class={SHELL}>
        <div class="max-w-md space-y-4 p-10 text-center text-red-500">
          <h2 class="text-2xl font-bold">Error</h2>
          <p>{error}</p>
          <Button onClick={() => window.close()} label="Close Window" />
        </div>
      </div>
    );
  }

  // Only a click hands the token over: a link opened by a signed-in person must not do it alone.
  const approve = () => {
    const token = authStore.token.value;
    if (!token) {
      setErrorMsg('No token found');
      return;
    }
    try {
      submitCliCallback(document, {
        port: request.port,
        token,
        state: request.state,
        repo: githubProfileStore.currentRepo.value?.full_name || '',
      });
      setSent(true);
    } catch (e) {
      setErrorMsg(e instanceof Error ? e.message : String(e));
    }
  };

  const login = authStore.user.value?.login;
  return (
    <div class={SHELL}>
      <div class="max-w-md space-y-4 p-10 text-center">
        {sent ? (
          <>
            <h2 class="text-2xl font-bold text-white">Signed in</h2>
            <p class="text-nexus-muted">Go back to your terminal.</p>
          </>
        ) : (
          <>
            <h2 class="text-2xl font-bold text-white">Sign in to the CLI?</h2>
            <p class="text-nexus-muted">
              A program on this computer (port {request.port}) asks to sign in
              {login ? ` as @${login}` : ''}. Only continue if you just ran `kaihuman login`.
            </p>
            <Button onClick={approve} label="Sign in" className="w-full" />
          </>
        )}
      </div>
    </div>
  );
}
