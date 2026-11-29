// The listening services, on both shells (Phase 4 M4): where local files'
// plays go. Styled as the server panel, which it sits under -- the two are the
// app's two connections to somewhere else.
//
// ListenBrainz needs the listener's user token, copied from their settings page.
// Last.fm is a sign-in: the listener approves this app on last.fm in a browser and
// comes back, and the panel polls until they have (decision 33). A build made
// without a Last.fm key says so instead of offering a button that cannot work.
// Credentials are kept only once accepted (decision 32), and a refusal later -- a
// token revoked on the website -- shows here rather than plays quietly piling up.
import { useCallback, useEffect, useRef, useState } from "react";
import {
  connectListenBrainz,
  disconnectService,
  lastfmBegin,
  lastfmFinish,
  listensState,
  openServicePage,
  type ServiceId,
  type ServiceState,
} from "./listens";

/// How often the panel re-reads the queues, so "waiting to send" goes down as
/// plays leave.
const POLL_MS = 5000;
/// How often a Last.fm sign-in asks whether the listener has approved yet, and
/// for how long. Last.fm's tokens last an hour; ten minutes is plenty of time to
/// sign in and click a button.
const APPROVAL_POLL_MS = 3000;
const APPROVAL_TIMEOUT_MS = 10 * 60 * 1000;

const NAMES: Record<ServiceId, string> = { listenbrainz: "ListenBrainz", lastfm: "Last.fm" };
const LISTENBRAINZ_TOKEN_PAGE = "https://listenbrainz.org/settings/";

export function ListensPanel() {
  const [services, setServices] = useState<ServiceState[]>([]);
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // A Last.fm sign-in waiting on the listener: the approval page, in case the
  // browser did not come forward.
  const [approving, setApproving] = useState<string | null>(null);
  const approval = useRef<{ cancelled: boolean } | null>(null);

  const refresh = useCallback(() => {
    listensState()
      .then(setServices)
      .catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    refresh();
    const id = setInterval(refresh, POLL_MS);
    return () => {
      clearInterval(id);
      if (approval.current) approval.current.cancelled = true;
    };
  }, [refresh]);

  const run = async (act: () => Promise<unknown>) => {
    setBusy(true);
    setError(null);
    try {
      await act();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
      refresh();
    }
  };

  const signInLastfm = () =>
    run(async () => {
      const { token: lastfmToken, url } = await lastfmBegin();
      const attempt = { cancelled: false };
      approval.current = attempt;
      setApproving(url);
      try {
        const until = Date.now() + APPROVAL_TIMEOUT_MS;
        while (!attempt.cancelled && Date.now() < until) {
          await new Promise((r) => setTimeout(r, APPROVAL_POLL_MS));
          if (attempt.cancelled) return;
          if (await lastfmFinish(lastfmToken)) return;
        }
        if (!attempt.cancelled) throw new Error("Last.fm sign-in timed out; try again.");
      } finally {
        setApproving(null);
        approval.current = null;
      }
    });

  const cancelApproval = () => {
    if (approval.current) approval.current.cancelled = true;
  };

  const block = (service: ServiceState) => {
    const name = NAMES[service.id];
    const signedIn = service.user !== null;
    return (
      <div key={service.id} className="listens-service">
        <div className="server-header">
          <span className="label">{name}</span>
          {signedIn && (
            <span className={service.rejected ? "server-status" : "server-status connected"}>
              {service.rejected ? "refused" : "scrobbling"}
            </span>
          )}
        </div>

        {signedIn ? (
          <>
            {service.user && (
              <p className="server-address">
                <span className="server-user">as {service.user}</span>
              </p>
            )}
            {service.rejected && (
              <p className="server-detail">
                {name} refused this app ({service.rejected}).{" "}
                {service.id === "lastfm" ? "Sign in again" : "Copy a fresh token from your settings page and connect again"};
                plays are kept until then.
              </p>
            )}
            <div className="server-actions">
              <button type="button" onClick={() => void run(() => disconnectService(service.id))} disabled={busy}>
                {service.id === "lastfm" ? "Sign out" : "Disconnect"}
              </button>
            </div>
          </>
        ) : service.id === "listenbrainz" ? (
          <form
            className="server-form"
            onSubmit={(e) => {
              e.preventDefault();
              void run(async () => {
                await connectListenBrainz(token);
                setToken("");
              });
            }}
          >
            <p className="server-detail">
              Your user token is on your{" "}
              <a
                href={LISTENBRAINZ_TOKEN_PAGE}
                onClick={(e) => {
                  e.preventDefault();
                  openServicePage(LISTENBRAINZ_TOKEN_PAGE);
                }}
              >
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
                Connect
              </button>
            </div>
          </form>
        ) : !service.available ? (
          <p className="server-detail">Not available in this build.</p>
        ) : approving ? (
          <>
            <p className="server-detail">
              Approve Latent Player on{" "}
              <a
                href={approving}
                onClick={(e) => {
                  e.preventDefault();
                  openServicePage(approving);
                }}
              >
                last.fm
              </a>{" "}
              in your browser, then come back here.
            </p>
            <div className="server-actions">
              <button type="button" onClick={cancelApproval}>
                Cancel
              </button>
            </div>
          </>
        ) : (
          <div className="server-actions">
            <button type="button" onClick={() => void signInLastfm()} disabled={busy}>
              Sign in with Last.fm
            </button>
          </div>
        )}

        {service.pending > 0 && (
          <p className="server-detail">
            {service.pending} {service.pending === 1 ? "play" : "plays"} waiting to send
            {service.lastError ? ` (${service.lastError})` : ""}
          </p>
        )}
      </div>
    );
  };

  return (
    <div className="server-panel">
      <div className="server-header">
        <span className="label">Listening history</span>
      </div>
      <p className="server-detail">Local files scrobble here; server tracks are scrobbled by the server.</p>
      {services.map(block)}
      {error && <p className="error">{error}</p>}
    </div>
  );
}
