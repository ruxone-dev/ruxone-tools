# ruxone-tools agent instructions

- These are developer tools for the ruxone drivers: `ruxone-us` (userspace) and the kernel modules `ruxone` and `ruxone-c`. They depend on the `../ruxone-us` crates by path; keep driver logic in those crates (or in the kernel modules) and only tool logic here.
- Tools must never load, unload, bind, unbind or detach a kernel driver, and must never log firmware bytes.
- Keep Microsoft firmware, captures, tool logs, MAC addresses and controller serials out of Git.
- Run `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` and `python3 -I -m py_compile capture/*.py`. A tool change is not a hardware result; state what was run on hardware.
- Use Conventional Commits. Record the source and licence of ported code in `NOTICE.md`.
- If this checkout sits in a project directory with its own `AGENTS.md` (`../AGENTS.md`), follow that file too.
- Markdown: one line per paragraph or list item, no line wrapping. Run `scripts/lint-md.sh --fix` after changing an `.md` file.
