# Project rules for AI agents and contributors

## No hardcoded commands — system files are the source of truth

- Every user-facing command must be registered in **`/System/CLI/cmd.dtbase`**
  (generated from `COMMANDS` in `scripts/generate_cmd_dtbase.py` and
  Creator-signed during the normal signed build). Never hand-edit
  `build/cmd.dtbase`.
- **Never embed/hardcode commands in code**: no command-name match arms,
  command lists, or help text hardcoded in the shell/kernel. A command that
  is not present in `cmd.dtbase` does not exist.
- Kernel code may only bind a handler implementation to a record's
  `target` string (e.g. `ring0:zyrix`) obtained via
  `cmddb::lookup(name)`. Routing, availability, help, and usage text come
  from the signed database file, resolved at runtime.
- Legacy hardcoded arms in `src/kernel/shell.rs` are migration debt: do
  not add new ones. When touching an existing command, migrate it to
  cmddb-lookup + target dispatch instead of growing the hardcoded match.
- The same principle applies elsewhere: prefer stored system files
  (`cmd.dtbase`, `sources.dtbase`, repository config, `trust.policy`) over
  embedded constants. Do not embed command, policy, or repository data in
  code unless the project owner explicitly says otherwise.
- Command policy (GUI availability, subcommand allowlists, file-argument
  roles, filesystem operations, read-only verbs) lives as `key=value`
  attributes on `cmd.dtbase` records and is read through
  `cmddb::CmdRecord::policy_value`; see `docs/PURPLE_GUI_ABI.md`. Do not
  reintroduce command-name lists or help text in the shell.

### ZYRIX note

- `zyrix` is a single `cmd.dtbase` record (`ring0:zyrix`); its verbs are
  subcommands handled by the ZYRIX coordinator. The Ring-3
  `gui_command` path must not resolve `ring0:zyrix` — privileged console
  operations stay on the local serial console (plus the app-id-gated
  `0x111F` dispatch for the future Package Center GUI).
