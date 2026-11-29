// The listening services, on both shells (Phase 4 M4): where local files'
// plays go. Styled as the server panel, which it sits under -- the two are the
// app's two connections to somewhere else.
//
// ListenBrainz needs one thing from the listener, their user token, which they
// copy from their own settings page; there is no sign-in flow to run. The token is
// checked before it is kept (decision 32), and a refusal later -- a token revoked
// on the website -- shows here rather than plays quietly piling up.
import { useCallback, useEffect, useState } from "react";
import {
  connectListenBrainz,
  disconnectListenBrainz,
  listensState,
  type ListensState,
} from "./listens";

/// How often the panel re-reads the queue, so "waiting to send" goes down as
/// plays leave.
const POLL_MS = 5000;

const TOKEN_PAGE = "https://listenbrainz.org/settings/";

export function ListensPanel() {
  const [state, setState] = useState<ListensState | null>(null);
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(() => {
    listensState()
      .then(setState)
      .catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    refresh();
    const id = setInterval(refresh, POLL_MS);
    return () => clearInterval(id);
  }, [refresh]);

  const connect = async () => {
    setBusy(true);
    setError(null);
    try {
      await connectListenBrainz(token);
      setToken("");
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
      refresh();
    }
  };

  const disconnect = async () => {
    setBusy(true);
    try {
      await disconnectListenBrainz();
    } finally {
      setBusy(false);
      refresh();
    }
  };

  const connected = state?.listenbrainz != null;
  return (
    <div className="server-panel">
      <div className="server-header">
        <span className="label">Listening history</span>
        {connected && (
          <span className={state?.rejected ? "server-status" : "server-status connected"}>
            {state?.rejected ? "token refused" : "ListenBrainz"}
          </span>
        )}
      </div>

      {connected ? (
        <>
          <p className="server-address">
            Scrobbling local files to ListenBrainz
            {state?.listenbrainz && <span className="server-user"> as {state.listenbrainz}</span>}
          </p>
          {state?.rejected && (
            <p className="server-detail">
              ListenBrainz refused the token ({state.rejected}). Copy a fresh one from your settings
              page and connect again; plays are kept until then.
            </p>
          )}
          <div className="server-actions">
            <button type="button" onClick={() => void disconnect()} disabled={busy}>
              Disconnect
            </button>
          </div>
        </>
      ) : (
        <form
          className="server-form"
          onSubmit={(e) => {
            e.preventDefault();
            void connect();
          }}
        >
          <p className="server-detail">
            Local files can scrobble to ListenBrainz; server tracks are scrobbled by the server.
            Your user token is on your{" "}
            <a href={TOKEN_PAGE} target="_blank" rel="noreferrer">
              ListenBrainz settings page
            </a>
            .
          </p>
          <label>
            User token
            <input
              type="password"
              value={token}
              onChange={(e) => setToken(e.target.value)}
              autoComplete="off"
              required
            />
          </label>
          <div className="server-actions">
            <button type="submit" disabled={busy || token.trim() === ""}>
              {busy ? "Checking..." : "Connect"}
            </button>
          </div>
        </form>
      )}

      {state && state.pending > 0 && (
        <p className="server-detail">
          {state.pending} {state.pending === 1 ? "play" : "plays"} waiting to send
          {state.lastError ? ` (${state.lastError})` : ""}
        </p>
      )}
      {error && <p className="error">{error}</p>}
    </div>
  );
}
