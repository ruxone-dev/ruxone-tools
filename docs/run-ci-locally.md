# Running the GitHub workflows on your own machine

`ci/run-local.py` runs the jobs of a ruxone repository's workflows in Docker, without GitHub and its minutes. It reads the workflow files themselves, so there is no second list of checks to keep up to date.

You need Docker, Git, Python 3 with PyYAML, and the repositories side by side. Fetch them first: a job that uses ruxone-us takes its `origin/main` as you last fetched it.

```sh
ruxone-tools/ci/run-local.py ruxone-apps            # Check, which every push starts
ruxone-tools/ci/run-local.py ruxone-apps all        # Check, Build and Package
ruxone-tools/ci/run-local.py ruxone-us package --job 'fedora*'
ruxone-tools/ci/run-local.py ruxone --ref origin/main --base origin/main~3
```

On GitHub, `Build` and `Package` run for a release, when started by hand, and in a public repository for a pull request that changes what they build. In a private one they would use most of the build minutes, so there run them here before you merge a change to what they build. The command checks the commit, not changes you have not committed. It ends with one line per job; the logs and the built packages are in a new directory in `~/.cache/ruxone-ci/`, which you can delete at any time. The first run also builds the image of the runner (`ci/Dockerfile`). Images stay as they were first downloaded: use `--pull` now and then, and before a release, to get the current ones.

A job works in a fresh clone and cannot see your checkout, but it gets Docker's socket, as the jobs start containers themselves. That is as much power as you have with Docker, so run only commits you trust.

## Differences from GitHub

- The container has the tools our workflows use, not everything on GitHub's machine, and it uses your kernel.
- Time limits are three times as long.
- `Release` and `Prepare release` are not run: they write to GitHub.
- Checkouts of the other repositories come from your disk.
- Commit messages are checked from `--base` to `--ref`.
- An action, a key or a value in a workflow that it does not know stops it with an error. Jobs that their own condition skips are counted separately.

Behind a proxy with its own certificate (`https_proxy` and `SSL_CERT_FILE` are set) the containers use both.
