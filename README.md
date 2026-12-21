# Draftmux

Polish the text your coding agent writes before it goes out.

Your agent knows the context, so it should be the one writing the PR description,
the issue or the Slack update. But refining that message inside an agent
harness sucks.

Draftmux is an editor built for iterating on a message with an agent. Hand the
message off from Claude Code, pi, opencode, Google Antigravity or Codex. It opens
next to a live preview of how it will look on GitHub, in Slack or wherever it's
going. Edit it by hand, rewrite a selection with one click, or ask an agent
forked from your session for changes in chat. When it's ready, tell your
original agent it's done, and it uses the text exactly as you left it.

https://github.com/user-attachments/assets/c01af06e-e89b-432c-b077-e68d4e0b0148

## Features

- **Starts from your conversation.** The first draft is written by a fork of
  your pi, Claude Code, opencode or Codex session, so it already knows what you've
  been working on.
- **An agent that edits with you.** Ask for changes in chat, to the whole draft
  or only the passages you've selected. Paste a screenshot, drop image files
  into chat or choose them with **+**. Sent images appear as thumbnails in
  your message. On pi and opencode, your skills
  come along.
- **A preview of the destination.** See the draft as it will look on GitHub, in
  Slack, as rich text or as plain text while you write. GitHub comments,
  GitHub files and Rich Text previews automatically fetch HTTP and HTTPS
  images referenced by Markdown, including when you open a draft. The
  image host sees the request. In a linked file, relative image paths
  resolve from the file's directory within its repository. GitHub copy
  keeps the Markdown and rich copy uses links. Neither uploads local files.
- **Alternatives for any passage.** Select text for rewordings, a shorter or
  tighter version, or your own actions. They load in the background while you
  keep writing, for as many passages as you like.
- **Sentence completion.** The agent finishes the sentence you've started,
  inline, or offers a few ways to go on.
- **Back to your agent in one line.** Say "done, file the issue" and your agent
  uses the text exactly as you left it. Or copy it formatted for the target.
- **Works on files.** Open a README or any Markdown file as a draft, polish it
  the same way and save it back.
- **Or start from scratch.** `⌘N` opens a blank draft with an agent of its own
  for a Slack update or an email that doesn't come from a coding session.

`⌘/` or the `?` at the bottom of the sidebar opens Help, which lists the
keyboard shortcuts.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/raine/draftmux/main/install.sh | sh
```

This installs the latest release and links the `draftmux` command in
`~/.local/bin`; make sure that directory is on your PATH. On Linux, run it
again to update. On Windows, use PowerShell instead:

```powershell
irm https://raw.githubusercontent.com/raine/draftmux/main/install.ps1 | iex
```

### macOS

Requires an Apple silicon or Intel Mac with macOS 11 or later. The script installs
`Draftmux.app` in `/Applications`. With Homebrew, instead:

```sh
brew install --cask raine/draftmux/draftmux
```

Draftmux keeps itself up to date either way.

To install from the disk image instead, download the `.dmg` from the
[latest release](https://github.com/raine/draftmux/releases/latest) for your Mac
(`arm64` for Apple silicon or `x86_64` for Intel) and drag
Draftmux into Applications. The disk image doesn't install the `draftmux`
command that the agent skills run: open Draftmux from
Applications and choose **Draftmux › Install Command Line Tool…**, which the
first launch also offers. It links the command into `/usr/local/bin`, which
is on the PATH by default, and asks for an administrator password when that
folder isn't writable.

### Linux

Runs on x86_64 and arm64 with glibc 2.35 or later, such as Ubuntu 22.04 or
Debian 12 and newer. The script installs the app in `~/.local/lib/draftmux`,
and Draftmux keeps itself up to date there.

### Windows

Runs on x64 Windows 10 version 1803 or later. The script installs the app in
`%LOCALAPPDATA%\Programs\Draftmux`, adds `draftmux` to your PATH and creates a
Start Menu shortcut. Draftmux tells you when a new version is out; run the
script again to update.

Run the script in your own PowerShell window, not an agent's shell: an install
from a packaged app such as Claude's desktop app isn't visible outside it.
Then restart your terminal and any apps you run agents in, so they find
`draftmux`.

Claude Code drafts need Claude Code's native installer, not the npm package.
API keys are read from the environment Draftmux starts in, not your PowerShell
profile.

### Agents

Drafts are written by [pi](https://github.com/earendil-works/pi), Claude Code
2.1.293 or later, Google Antigravity's `agy` 1.5.0 or later,
[opencode](https://opencode.ai) 2 or later, or Codex CLI. opencode 1 isn't
supported.

Draftmux looks for opencode 2 as `opencode2` or `opencode` on your login
shell's PATH, then in `~/.opencode/bin` and, on macOS, in the OpenCode app. If
it finds only opencode 1, `draftmux open` says so and creates nothing. Set
`DRAFTMUX_OPENCODE` to the path of opencode 2 to use that one instead.

Editing, previews, copying and Markdown formatting of GitHub and rich-text
drafts work without any of them.

## Quick start

1. Install the agent skill for Claude Code, pi, opencode, Antigravity and Codex:

   ```sh
   draftmux skill install
   ```

2. Hand the message off with `/draftmux PR description` in Claude Code or
   Antigravity's `agy`, `/skill:draftmux PR description` in pi,
   `@draftmux PR description` in opencode, or `$draftmux PR description`
   in Codex.

3. Polish the draft in Draftmux.

4. Back in the same session, say what to do with it, for example
   `done, open the PR`. From another session, run `/draftmux done, open the PR`.

## Choosing the agent

A handed-off draft runs on the agent of the session it came from and stays on
the agent it was created with. To draft a Claude Code session on pi instead
(converted from the transcript), or to draft on Antigravity, set Backend in
Settings, globally or for one directory. For a single draft, ask the skill
(`/draftmux PR description, on pi`) or pass `--backend pi`, `--backend claude`,
`--backend agy`, `--backend opencode` or `--backend codex` to `draftmux open`.

To draft on a model other than the one Settings chooses, ask the skill
(`/draftmux PR description, use opus`) or pass `--model` to `draftmux open`:
`provider/id` on pi and opencode, such as `anthropic/claude-opus-5-5`, a model
name or alias such as `opus` on Claude Code, a model ID on Codex, or the value
of Antigravity's model option. Use `--thinking` to set the thinking level,
effort or variant.
`draftmux models` lists the models and thinking levels each agent offers; add
`--backend` to list another agent's.

An opencode session always continues on opencode. Drafts from or on
Antigravity start from a summary because Draftmux can't read agy's
conversations. A hand-off from Antigravity can target any agent, including
opencode. Switching to or from Codex requires a summary.

A blank draft or a file opened for editing has no session to continue, so it
can move to another agent: click the agent name above the chat and pick pi,
Claude Code, Antigravity, OpenCode or Codex, whichever Draftmux can run. The new
agent starts a new conversation, and the draft's text stays as it is.

## Pictures in drafts

Paste a screenshot or drop image files into the editor for GitHub comments,
GitHub files or Rich Text. Draftmux inserts Markdown at the cursor or replaces
the selection. Edit the word `Image` inside the brackets to describe the picture.
Undo removes the insertion. The files stay in the draft's `images/` directory
through edits and archiving so earlier versions still work.

Saving a linked file copies referenced pictures into `images/` beside it.
Draftmux refuses to replace conflicting files. Deleting a draft removes its
private copies and leaves exported images alone.

Copy keeps local references. The recipient needs the files or hosted links.
`draftmux show --json` includes an `attachments` array of absolute paths for
intact draft images still referenced in the body, once per file. A missing
or changed image is omitted. When authorized, the original agent can use
`gh --attach` to publish them with an issue or PR. Draftmux never uploads them
automatically.

## How it works with pi

- Each draft gets its own pi session, forked from your pi session or converted
  from a Claude Code transcript. Your original session is untouched.
- Draftmux drives pi through its RPC mode (`pi --mode rpc`), one process per
  draft, with your own config (`~/.pi/agent` or another profile), so your
  logins, models and skills apply.
- A bundled extension, passed with `-e`, limits edits to the draft file and
  tells the agent the target. Nothing is installed into your pi.
- Selection actions run in a throwaway fork of the draft's session with tools
  blocked.
- The original agent reads the finished draft with `draftmux show`.

## How it works with Claude Code

- The draft continues your conversation in its own Claude Code session. Your
  original session is untouched.
- Claude Code may read files but edit only the draft. It runs without your
  Claude Code hooks, MCP servers or other settings, except the `env` and
  `apiKeyHelper` in your user `settings.json`, so a gateway or API key you log
  in with keeps working. It keeps the `CLAUDE.md` files and `.claude/rules`
  your session loaded, read fresh each time the draft's agent starts.
  `CLAUDE.local.md` isn't loaded.
- New drafts use the session's model unless Settings sets a Claude Code
  drafting model such as `sonnet`. The model chip changes a draft's model, and
  the draft keeps the choice.
- By default, selection actions run in a throwaway copy of the conversation
  with no tools. They use the draft's model unless Settings sets a Claude Code
  selection model.
- If Draftmux can't run Claude Code, `open` reports an error instead of
  switching to pi.

## How it works with Antigravity

- The draft starts a new Antigravity session from the hand-off summary and,
  for a pi or Claude Code session, the path of the session it came from,
  which the agent can read for details. Draftmux drives `agy acp`, one process
  per draft, with your own login and settings.
- Draftmux approves each file change through agy's permission requests and
  refuses changes to anything but the draft. Reading files and running shell
  commands are allowed. If agy's own settings approve a file change without
  asking, the draft's agent stops and Draftmux names the setting to change:
  `permissions.allow` or `toolPermission` in
  `~/.gemini/antigravity-cli/settings.json`.
- The model chip picks the draft's model and thinking level, and the draft
  keeps the choice.
- Selection actions run in a new Antigravity session given the draft's
  summary in Full mode. Draftmux deletes that session afterwards with
  `agy conversations clean`. The draft's own session stays in agy's
  conversation list.
- A hand-off from an agy session works in the directory agy's shell is in, and
  its agent gets only the hand-off summary, not the conversation. `draftmux
  skill install` puts the skill in `~/.gemini/config/skills` unless agy already
  reads it from `~/.agents/skills`.

## How it works with opencode

- Each draft continues your conversation in an archived fork of your opencode
  session, so it stays out of opencode's session list. Your original session is
  untouched.
- Draftmux starts an opencode 2 server for each draft (`opencode serve
  --stdio`) in the session's directory, with your own opencode config, so your
  logins, models and skills apply.
- opencode may read files and run shell commands but edit only the draft. Its
  permissions are stored with the draft's session, so your opencode config is
  left alone.
- New drafts use the session's model unless Settings sets an OpenCode drafting
  model, with its variant. The model chip changes a draft's model and variant.
- By default, selection actions ask the draft's session for a one-off answer
  without adding to its history. With an OpenCode selection model set in
  Settings, the answer comes from a temporary copy of the session on that
  model, deleted afterwards.
- Compacting uses opencode's own summary, so Draftmux's compaction instructions
  don't apply.
- A summary hand-off, or a draft switched to opencode, starts a new archived
  session using the OpenCode drafting model, or the source session's or
  opencode's default. A summary hand-off's agent can read files but not the
  original conversation.

## How it works with Codex

- Sign in to the Codex CLI and put `codex` on your login shell's PATH.
  `draftmux skill install` installs the skill under `$CODEX_HOME/skills`
  (normally `~/.codex/skills`) unless it already exists in `~/.agents/skills`.
- The skill uses `CODEX_THREAD_ID` to identify the conversation. Draftmux
  forks it through `codex app-server` when you open the draft. Chat resumes
  that fork. A summary handoff starts a fresh thread.
- Codex runs read-only and returns proposed text. Draftmux applies it to
  the draft if the saved text still matches what Codex saw.
- Full selection actions use temporary forks. Window actions start with
  just the text around the selection. Neither adds messages to chat.
- Choose the drafting and selection models in Settings, or change the
  draft's model and effort above chat. By default a fork inherits the
  source thread's model and effort when Codex reports them.

## Configuration

Settings opens with `⌘,` and saves plain JSON to `~/.config/draftmux`, which you
can also edit by hand. Changes apply without a restart.

**Settings → General → UI scale** adjusts menus, buttons and other controls
independently of draft text zoom. **System** follows the desktop text scale
on Wayland when the desktop portal provides it. Otherwise it uses 100%.
Choose a percentage to override it on any platform, or set `"ui_scale": 125`
in `settings.json` for 125%. Remove the key to follow the system again.

To add your own selection actions:

```json
"selection_actions": [
  { "name": "More formal", "prompt": "Rewrite in a more formal tone." }
]
```

Under **Settings → Agent → All directories** or a directory rule, **Selection
context** controls how much text selection actions and sentence completions
send for new drafts. **Full** (the default) includes the whole draft and the
agent's conversation or hand-off summary. Repeated clicks can cost tokens
even when the provider caches the conversation.

**Window** starts each request without chat history or a hand-off summary.
It includes the selected text and up to 2,000 characters on either side,
the target format and your drafting instructions. This can miss decisions
made in chat. Both modes keep the answers out of the draft's chat history.
To set Window for all new drafts in `settings.json`, use

```json
{ "defaults": { "selection_context": "window" } }
```

A directory rule can override this with `"selection_context": "full"`.

A draft can start with YAML frontmatter for fields kept apart from the body,
such as `title` for PRs and issues or `subject`, `to` and `cc` for emails.

## Troubleshooting

Errors and crash reports go to `draftmux.log` in
`~/Library/Application Support/Draftmux` on macOS, `~/.local/share/Draftmux`
on Linux and `~\.local\share\Draftmux` on Windows. Once the log passes 1 MB,
the app moves it to `draftmux.log.1` on its next start.

`draftmux` commands start the app and reach it through a local socket, so
they need to run outside an agent's shell sandbox. If a command reports that
it can't connect to `draftmux.sock`, quit Draftmux and run the command again
from a shell without a sandbox.

## Development

Needs the Rust toolchain in `rust-toolchain.toml`, plus full Xcode on macOS.

```sh
cargo run -- app
```

This uses your real drafts. On macOS, `just dev-app` builds and opens a separate
`Draftmux Dev.app` with its own data directory.

### Checks

Install Just and Python 3, then run `just install-quality-tools` for Checkle
(0.1.2 or newer) and cargo-machete. Run `just install-hooks` once per clone.

| Command | Coverage |
| --- | --- |
| `just check` | Formatting, unused dependencies, strict Clippy for all non-GPUI packages and tests for changed non-GPUI packages |
| `just check-all` | Same checks with every non-GPUI package's tests |
| `just check-app` | Strict Clippy and tests for all GPUI packages, including `shell-env` |
| `just check-pkg draftmux-core markup` | Strict Clippy and tests for one or more Cargo package names, including GPUI if selected |
| `just check-fast-readonly` | Formatting and unused dependencies, as in the local pre-commit gate |

Checkle runs checks in parallel and stops on the first failure. Local logs
are in `target/check-logs/`. The Rust checks select packages explicitly, so
`cargo run` still defaults to the app. CI and `just clippy` cover the workspace.

`just check` counts branch changes since the merge base with `main`, plus
staged, unstaged and untracked files. On `main` it compares with the upstream
to include unpushed commits. Shared inputs such as `Cargo.lock`, or a missing
base, select all non-GPUI packages. For a crate change, only that package's
tests run. Use `just check-all` for downstream coverage and `just check-app`
for packages that depend on GPUI directly or through other workspace crates.

### Remote checks

With [rroute](https://github.com/raine/rroute) installed, the four Rust
checks use `RROUTE_HOST` or discover the configured SSH alias `cachy-remote`.
Set `RROUTE_HOST=''` to disable discovery. The optional `wake-relay` alias
is used when `RROUTE_WAKE_RELAY` is unset. Package selection runs locally
before upload, so the worker needs no Git history. The fast read-only
command requires an explicit host for remote execution.

```sh
RROUTE_HOST=linux-builder just check
RROUTE=0 just check-app
```

Routing requires matching rroute builds and rsync 3.x (3.1 or later) on both
machines. Apple openrsync is unsupported. Install the same quality tools
and Rust toolchain on the worker, plus the [Linux CI dependencies](.github/workflows/ci.yml)
for GPUI. Set `RROUTE=0` to run locally or `RROUTE=1` to require the worker.
Automatic mode falls back locally when the client or worker is unavailable.
Check failures propagate. Each remote run pulls logs into its own directory
under `.rroute-check-logs/`. For a custom fast check log path, use

```sh
RROUTE_HOST=linux-builder rroute run check-fast-readonly -- --log-dir=custom
```

Relative paths resolve from the worker checkout. If your path is outside
`.rroute-check-logs/`, retrieve the logs from the worker yourself. A later
upload can remove logs stored in the worker checkout. The pre-commit gate
always runs locally.

## License

MIT. See [LICENSE](LICENSE).
