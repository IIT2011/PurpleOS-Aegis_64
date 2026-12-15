# Pairing OpenCode with Purple Studio

The AI ASSISTANT panel (right side) walks you through 4 live-checked
steps. States update in the panel as you complete them
(`[OK]` green, `[!!]` red, `[--]` not done yet).

## Steps

1. **Binary found** — checked automatically at startup
   (`opencode --version`). Fix if red: install OpenCode, put it on
   PATH, or type its full path in the binary field
   (or set `STUDIO_OPENCODE_BIN` before launching).
2. **Authenticated** — click **Check auth**. Runs `opencode auth list`;
   green when a stored provider is listed. If red: run
   `opencode auth login` in a terminal once, then re-check.
3. **Model (optional)** — leave empty for OpenCode's default, or type
   `provider/model` (see `opencode models`).
4. **Test prompt** — click **Send test prompt**. Studio runs
   `opencode run "Reply with exactly: STUDIO_OK"`; green `[OK]` means
   end-to-end pairing works. Panel banner flips to
   **"Paired — ready to code."**

## Coding with it

- Open your project in the Project panel (OpenCode runs there)
- Tick **auto-approve permissions** if you want hands-off edits
- Ask in plain words; watch files change live in the editor tabs
  (the watcher reloads OpenCode's writes as they happen)

## Other backends

- **MCP server**: backend dropdown → command line of any MCP server +
  tool name → **Connect MCP** (tools list appears in chat).
- **HTTP API**: OpenAI-compatible endpoint + model; key from
  `$OPENAI_API_KEY` env only (never typed/stored in the GUI).

Security note: prompts/edits use your local OpenCode config, session,
and provider auth exactly as in a terminal. The GUI stores no keys.
