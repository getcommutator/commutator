# commutator-server

Google and Apple sign-in, the account's devices, and the device-room relay between them.
Routes are listed at the top of `src/lib.rs`.

The guest link's page is a Svelte app in `guest/`. Its build, `src/guest-dist/`, is
committed and embedded, so building the server needs no Node; after changing the page:

```sh
cd apps/commutator-server/guest && npm ci && npm run build
```

## Run

```sh
cargo build --release -p commutator-server

COMMUTATOR_SERVER_URL=https://commutator.example.com \
GOOGLE_CLIENT_ID=… \
GOOGLE_CLIENT_SECRET=… \
COMMUTATOR_SERVER_DB=/var/lib/commutator/server.db \
COMMUTATOR_SERVER_ADDR=127.0.0.1:8787 \
./target/release/commutator-server
```

- Any Google account with a verified email can sign in; each account sees only its own devices.
- `COMMUTATOR_ICE_URLS` (optional): comma-separated `stun:`/`turn:`/`turns:` URLs
  handed to every device on its signaling socket, replacing the devices' default
  (Google's public STUN); `COMMUTATOR_TURN_USERNAME` and `COMMUTATOR_TURN_CREDENTIAL`
  sign in to the TURN ones. Without TURN, two devices that are both behind
  symmetric NAT (many cellular networks) can't connect directly: terminals stay on
  the relay, previews don't open.
- `COMMUTATOR_APNS_KEY_FILE`, `COMMUTATOR_APNS_KEY_ID`, `COMMUTATOR_APNS_TEAM_ID`
  (optional; `COMMUTATOR_APNS_TOPIC` defaults to `dev.freethinkel.commutator`):
  the App Store Connect APNs key (`.p8`, Keys → Apple Push Notifications
  service) that sends session notifications to the iOS app. Without them
  phones still register, and notifications are dropped with a warning.
- `COMMUTATOR_FCM_SERVICE_ACCOUNT_FILE` (optional): a Firebase service account's
  JSON (Firebase › Project settings › Service accounts › Generate new private
  key) that sends them to the Android app over FCM.
- `COMMUTATOR_APPLE_SERVICES_ID`, `COMMUTATOR_APPLE_TEAM_ID`, `COMMUTATOR_APPLE_KEY_ID`,
  `COMMUTATOR_APPLE_KEY_FILE` (optional, all four or none): Sign in with Apple
  beside Google (see below). Without them `/auth/start` goes straight to Google.
- `COMMUTATOR_SERVER_DB` defaults to `./commutator-server.db`; `COMMUTATOR_SERVER_ADDR` to `127.0.0.1:8787`.

## Google OAuth client

Google Cloud Console → APIs & Services → Credentials → Create OAuth client ID →
Web application. Authorized redirect URI: `{COMMUTATOR_SERVER_URL}/auth/google/callback`.

## Sign in with Apple

Apple Developer → Certificates, Identifiers & Profiles:

1. Identifiers → the app's App ID → enable Sign in with Apple.
2. Identifiers → + → Services IDs (e.g. `dev.freethinkel.commutator.signin`)
   → enable Sign in with Apple → Configure: primary App ID the app's,
   domain `{host of COMMUTATOR_SERVER_URL}`, return URL
   `{COMMUTATOR_SERVER_URL}/auth/apple/callback`. This is
   `COMMUTATOR_APPLE_SERVICES_ID`.
3. Keys → + → Sign in with Apple (primary App ID the app's) → download the
   `.p8` (`COMMUTATOR_APPLE_KEY_FILE`); its Key ID is `COMMUTATOR_APPLE_KEY_ID`,
   the account's Team ID `COMMUTATOR_APPLE_TEAM_ID`.

An Apple ID whose verified (not private relay) email matches an existing
account joins that account; otherwise it gets its own.

## cloudflared

```yaml
ingress:
  - hostname: commutator.example.com
    service: http://127.0.0.1:8787
  - service: http_status:404
```

WebSockets pass through a Cloudflare tunnel as is. Relay dials carry the
device token in the URL (`?token=`), which is how the engine's relay client
dials; keep request logging off on the tunnel and the server. Preview
signaling (`/preview/ws`) is a WebSocket too; the WebRTC traffic it sets up
goes device to device (or through TURN), never through this server.
