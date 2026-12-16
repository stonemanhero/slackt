# Slackt — Fast Pure Rust Terminal UI (TUI) Slack Client

A fast, lightweight, translucent-friendly **Terminal UI (TUI)** Slack client written in Pure Rust (`ratatui` + `crossterm` + `tokio` + `reqwest` + `tokio-tungstenite`).

![Slackt TUI](assets/images/screenshot-1.png)

---

## Features

- **Real-Time Socket Mode (`◉ Live`) + Smart Fallback Polling** — Instant live push for messages, bot/integration cards, thread replies, edits, deletes, and reactions over a single persistent WebSocket.
- **Full Unread, Thread & Online Presence Tracking** — Highlights unread channels, private groups, Group DMs (`● (N)`), unread thread replies (`↳ (↳N)`), and DM online status (`●` green online / `○` away), with `[f]` favorites pinned to the top of each section, one-key jump to next unread (`n`), and optional unreads-first sorting (`S`).
- **Rich Slack Formatting** — Renders Block Kit & attachment cards (Jira, GitHub, n8n, etc.) with full links, `*bold*`, inline `` `code` ``, ```` ```code blocks``` ````, `@user` mentions, `#channel` links, clean Group DM names, and Unicode emojis for `:shortcodes:` & reactions.
- **Side-by-Side Thread Drawer** — Highlight & navigate individual thread replies (`↑`/`↓`), reply inline, open images/links (`Ctrl+O` / Right-Click), react (`Ctrl+E`), or copy (`Ctrl+Y`).
- **Send & Receive Files** — Upload files, drag-and-drop paths, open the native OS file picker (`Ctrl+B`), or upload clipboard screenshots (`Ctrl+P`) to any channel or thread; open or download incoming images, files, and links (`o` / Right-Click).
- **Edit, Delete, Copy & Search** — Edit (`E`) or delete (`D`) your own messages, copy message text (`y`), scroll up to load older history, and search the active channel or entire workspace (`Ctrl+F`).
- **Desktop Notifications** — Native `notify-send` alerts for DMs, Group DMs, and `@mentions` (toggleable with `N`).
- **Dual Authentication** — Supports both **Official OAuth (`xoxp-` + optional `xapp-` Socket Mode)** and **Browser Session (`xoxc-` + `d` cookie)** for locked-down corporate workspaces.
- **Safe & Lightweight** — Zero `unsafe` code, strips ANSI/control/bidi escape sequences from all Slack text, and stores credentials atomically in `~/.config/slackt/config.json` with `0600` permissions.

---

## 1. Install Slackt

### Prerequisites
- **Rust / Cargo** (the `./slackt install` script installs Rust automatically via `rustup` if missing).
- **Optional Linux desktop helpers** (for full clipboard, file picker, and notification support):
  ```bash
  # Ubuntu / Debian (Wayland)
  sudo apt install wl-clipboard zenity libnotify-bin

  # Ubuntu / Debian (X11)
  sudo apt install xclip zenity libnotify-bin
  ```

### Clone & Install (Linux — CLI + Desktop Launcher)
```bash
git clone https://github.com/stonemanhero/slackt.git
cd slackt
./slackt install
```
This builds the optimized release binary, symlinks `slackt` into `~/.local/bin/slackt`, and installs the desktop entry & icon.

To update later:
```bash
slackt update
```

### Manual Build (Linux / macOS)
```bash
git clone https://github.com/stonemanhero/slackt.git
cd slackt
cargo build --release
./target/release/slackt
```

---

## 2. Connect to Your Slack Workspace (Step-by-Step)

You can connect using **Option A (Recommended: Personal Slack App + Real-Time Socket Mode)** or **Option B (Browser Session — no Slack App or admin approval required)**.

---

### Option A: Official OAuth + Real-Time Socket Mode (Recommended)

This takes about **2 minutes** using the included [`slack-app-manifest.json`](./slack-app-manifest.json) file and gives you instant real-time updates (`◉ Live`) with minimal API traffic.

#### Step 1 — Create the Slack App from the Manifest
1. Open [api.slack.com/apps](https://api.slack.com/apps) and click **Create New App**.
2. Choose **From a manifest**.
3. Select your Slack workspace and click **Next**.
4. Switch the manifest format to **JSON**, paste the entire contents of [`slack-app-manifest.json`](./slack-app-manifest.json) from this repository, and click **Next → Create**.

> **Included User Token Scopes:**
> `channels:read`, `channels:history`, `channels:write`, `groups:read`, `groups:history`, `groups:write`, `im:read`, `im:history`, `im:write`, `mpim:read`, `mpim:history`, `mpim:write`, `chat:write`, `users:read`, `reactions:write`, `files:read`, `files:write`, `search:read`.

#### Step 2 — Get Your User OAuth Token (`xoxp-...`)
1. In your new Slack App's sidebar, go to **OAuth & Permissions**.
2. Click **Install to Workspace** (or **Request to Install** if your workspace requires admin approval) and approve the permissions.
3. Copy the **User OAuth Token** starting with **`xoxp-...`**.

#### Step 3 — Get Your App-Level Token (`xapp-...`) for Real-Time Socket Mode *(Optional, Recommended)*
1. In your Slack App's sidebar, go to **Basic Information**.
2. Scroll down to **App-Level Tokens** and click **Generate Token and Scopes**.
3. Name it `slackt-socket`, click **Add Scope** → select **`connections:write`**, and click **Generate**.
4. Copy the token starting with **`xapp-...`**.

*(Without `xapp-...`, Slackt still works automatically via periodic polling.)*

#### Step 4 — Connect in Slackt
Launch `slackt` — the **Connect** modal opens automatically on first run (or press **`c`** anytime):
1. Keep mode set to **OAuth Token (`xoxp-...`)**.
2. Paste your **`xoxp-...`** token into the first field.
3. Press **`Tab`** and paste your **`xapp-...`** token into the second field (optional).
4. Press **`Enter`** to save and connect.

You can also test your credentials directly from the command line:
```bash
slackt --token xoxp-... --app-token xapp-... --test
```

---

### Option B: Browser Session Mode (No Slack App / No Admin Approval)

If your company workspace does not allow creating Slack Apps, you can connect using your Slack web session:

1. Open your Slack workspace in Chrome, Firefox, or Brave and sign in.
2. Open **DevTools** (`F12`) → **Network** tab → click any channel in Slack → click a request to `slack.com/api/...` → look in the **Form Data / Payload** for `token` starting with **`xoxc-...`** and copy it.
3. In **DevTools** → **Application** (Chrome/Brave) or **Storage** (Firefox) → **Cookies** → `https://app.slack.com` → find the cookie named **`d`** (value starts with **`xoxd-...`**) and copy its value.
4. Launch `slackt` (or press **`c`**), press **`Ctrl+T`** (or **`F2`**) to switch to **Browser Session (`xoxc + d cookie`)**, paste both values, and press **`Enter`**.

> **Note:** Browser session tokens expire if you log out of Slack in that browser.

---

## 3. CLI Options & Environment Variables

```bash
slackt [OPTIONS]

OPTIONS:
  --token <TOKEN>       Slack OAuth token (xoxp-...) or session token (xoxc-...)
  --app-token <XAPP>    Optional App-Level Token (xapp-...) for real-time Socket Mode
  --cookie <COOKIE>     Slack `d` cookie (xoxd-...) when using session token mode
  --test                Test authentication (and Socket Mode if xapp set) and exit
  -h, --help            Show help message
  -v, --version         Show version

ENVIRONMENT:
  SLACKT_TOKEN          Default Slack token if --token is not passed
  SLACKT_APP_TOKEN      Default App-Level Token (xapp-...) for Socket Mode
  SLACKT_COOKIE         Default Slack `d` cookie if --cookie is not passed
  SLACKT_NO_RESIZE=1    Disable automatic 132x40 terminal sizing on startup
```

Credentials and preferences are stored securely (`0600`) at `~/.config/slackt/config.json`.

---

## 4. Keyboard & Mouse Controls

Press **`h`** or **`?`** inside Slackt anytime for the built-in shortcuts reference.

### Navigation & Search
| Input | Action |
|---|---|
| `Tab` / `Shift+Tab` | Cycle focus: Sidebar → Messages → Composer → Thread |
| `Ctrl+K` | Quick Jump to any channel, Group DM, or DM |
| `Ctrl+F` | Search messages (This Channel instant, or `Ctrl+W`/`F2` for All Workspace) |
| `n` / `Ctrl+N` | Jump to next unread channel, Group DM, or DM |
| `/` | Filter channels & DMs in Sidebar |
| `S` (in Sidebar) | Toggle Sidebar sort (Unreads first vs. Default) |
| `f` | Toggle favorite `★` (pins to top of Channels / Group DMs / DMs; saved to config) |
| `↑`/`↓` or `j`/`k` | Move selection (Mouse Wheel also scrolls; scrolling to top loads older history) |
| `PgUp` / `PgDn` / `g` / `G` | Jump multiple items or jump to top / bottom |
| Left-Click | Focus pane, open clicked channel, or select clicked message |

### Messaging, Threads & Files
| Input | Action |
|---|---|
| `a` / `m` | Focus message composer |
| `Enter` (in Composer / Thread) | Send message (`Shift+Enter`, `Alt+Enter`, or `Ctrl+J` for newline) |
| `t` / `Enter` (in Messages) | Open Thread drawer for selected message |
| `↑` / `↓` (in Thread) | Select & highlight messages inside the Thread drawer |
| `o` / `Ctrl+O` / Right-Click | Open links, images, or files (works in both Messages & Thread) |
| `u` / `Ctrl+U` | Upload a file (`Ctrl+B`/`F3` browse, `Ctrl+P`/`F4` clipboard screenshot, or drag-and-drop path) |
| `e` (`Ctrl+E` in Thread) | Add emoji reaction to selected message |
| `y` (`Ctrl+Y` in Thread) | Copy selected message text to clipboard |
| `E` / `D` (in Messages) | Edit or delete your own message |
| `Esc` (in Thread) | Close Thread drawer |

### Workspace & App
| Input | Action |
|---|---|
| `r` | Manually refresh channels/unreads (Sidebar) or active history (Messages) |
| `N` | Toggle Ubuntu/Linux desktop notifications (`notify-send`) |
| `i` | Channel Info modal |
| `c` | Open Connect / Credentials modal |
| `h` / `?` | Help & shortcuts overlay |
| `q` / `Ctrl+C` | Quit Slackt (with confirmation) |

---

## 5. Troubleshooting

- **`Missing Slack scope ...` toast**: Add the listed scope under **OAuth & Permissions → User Token Scopes** at [api.slack.com/apps](https://api.slack.com/apps), then click **Reinstall to Workspace** and paste the updated `xoxp-...` token in **`c`** (Connect).
- **Clipboard image paste or copy says tool not found**: Install `wl-clipboard` (Wayland) or `xclip` (X11). On Ubuntu GNOME Wayland, `Ctrl+P` in the Upload modal also falls back automatically to GTK4 and your latest screenshot in `~/Pictures/Screenshots`.
- **Terminal resizing**: Set `SLACKT_NO_RESIZE=1` if you don't want Slackt to request a `132×40` window on startup (automatically disabled inside `tmux`, `screen`, and `zellij`).

---

## Uninstall

```bash
slackt uninstall          # Removes CLI symlink, icon, and desktop entry (keeps config)
slackt uninstall --purge  # Also deletes ~/.config/slackt
```
