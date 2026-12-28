# Contributing

Issues, test results, documentation, and code are welcome. State the tool, the commit, the distribution and kernel, the receiver's USB ID if one is involved, and exact steps. Redact serial numbers, MAC addresses, and personal paths from public logs.

## Pull requests

1. Explain what changes and why, and what you really tested. A test against the fake service or fake files is not a hardware result.
2. Run the [checks](README.md#checks), and `python3 -I -m py_compile capture/*.py` after changing those scripts.
3. Add tests where they protect against a real mistake.
4. Preserve license and copyright notices on ported code. Name the upstream project, source file or commit, and your modifications in the PR and in `NOTICE.md`.
5. This project is itself written with Claude and Codex, so AI help is welcome. Disclose material agent or AI assistance in the PR. The contributor remains responsible for understanding the code, verifying provenance, testing, and responding to review.

Tools must never load, unload, bind, unbind or detach a kernel driver, and must never log firmware bytes. Driver logic belongs in ruxone-us or the kernel modules.

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/): `feat(scope): ...`, `fix(scope): ...`, `docs: ...`.

## Files

Do not commit firmware, captures, logs with addresses or serial numbers, or generated build output.

Markdown files have one line per paragraph or list item, without line wrapping. `scripts/lint-md.sh` checks them and `scripts/lint-md.sh --fix` corrects them. It needs Node.js.
