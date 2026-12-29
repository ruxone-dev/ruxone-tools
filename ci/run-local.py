#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Run a repository's GitHub workflows on this machine, in Docker.

It reads .github/workflows/*.yml itself, so there is no second list of checks:
each job gets a container like GitHub's runner and a clean clone of the commit.
Without WORKFLOW it runs Check, as a push does. Build and Package run on GitHub
only for a release or by hand, so ask for them when you changed what they build.

Only what our workflows use is understood; anything else stops with an error
instead of being skipped. Nothing is uploaded.
"""

import argparse
import concurrent.futures
import fnmatch
import itertools
import os
import pathlib
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

import yaml

HERE = pathlib.Path(__file__).resolve().parent
SIDE_BY_SIDE = HERE.parent.parent


class Unsupported(Exception):
    """The workflows use something that this script does not know."""


class Problem(Exception):
    """Something on this machine is missing or in the way."""


def output(*command, **options):
    return subprocess.run(command, check=True, text=True, stdout=subprocess.PIPE, **options).stdout.strip()


def git(repository, *command):
    return output("git", "-C", str(repository), *command)


# --- expressions -----------------------------------------------------------

TOKEN = re.compile(r"\s*('(?:[^']|'')*'|\|\||&&|==|!=|[!()]|[A-Za-z_][\w.-]*)")


def evaluate(expression, context):
    """The part of GitHub's expression language that the workflows use."""
    tokens, position = [], 0
    expression = expression.strip()
    while position < len(expression):
        match = TOKEN.match(expression, position)
        if not match:
            raise Unsupported(f"expression: {expression}")
        tokens.append(match[1])
        position = match.end()

    def take(expected=None):
        if not tokens or (expected and tokens[0] != expected):
            raise Unsupported(f"expression: {expression}")
        return tokens.pop(0)

    def value():
        token = take()
        if token == "!":
            return not value()
        if token == "(":
            inner = either()
            take(")")
            return inner
        if token[0] == "'":
            return token[1:-1].replace("''", "'")
        if not re.match(r"(github|matrix|runner|secrets|steps|needs)\.", token):
            raise Unsupported(f"expression: {expression}")
        found = context
        for part in token.split("."):
            # A matrix row may lack a key and a step an output; GitHub gives an empty value too.
            if part not in found and not token.startswith("matrix.") and ".outputs." not in token:
                raise Unsupported(f"unknown value: {token}")
            found = found.get(part)
        return found

    def comparison():
        left = value()
        while tokens and tokens[0] in ("==", "!="):
            same = take() == "=="
            left = (left == value()) == same
        return left

    def both():
        left = comparison()
        while tokens and tokens[0] == "&&":
            take()
            right = comparison()
            left = left and right
        return left

    def either():
        left = both()
        while tokens and tokens[0] == "||":
            take()
            right = both()
            left = left or right
        return left

    result = either()
    if tokens:
        raise Unsupported(f"expression: {expression}")
    return result


def fill(text, context):
    def one(match):
        found = evaluate(match[1], context)
        return "" if found is None else str(found)

    return re.sub(r"\$\{\{(.*?)\}\}", one, str(text))


def condition(text, context):
    if text is None:
        return True
    text = str(text).strip()
    if text.startswith("${{") and text.endswith("}}"):
        text = text[3:-2]
    return bool(evaluate(text, context))


# --- workflows -------------------------------------------------------------


KNOWN_WORKFLOW = {"name", True, "permissions", "jobs"}  # YAML reads the key "on" as true
KNOWN_JOB = {"name", "if", "needs", "runs-on", "env", "permissions", "timeout-minutes", "strategy", "outputs", "steps"}
KNOWN_STEP = {"name", "id", "if", "uses", "with", "run", "env", "working-directory"}
# What a checkout does not need here is allowed, but has no effect.
KNOWN_WITH = {
    "actions/checkout": {"repository", "ref", "path", "fetch-depth", "ssh-key", "persist-credentials"},
    "actions/upload-artifact": {"name", "path", "if-no-files-found", "retention-days"},
    "actions/download-artifact": {"name", "path"},
}


def remove_containers(label):
    found = output("docker", "ps", "-aq", "--filter", f"label={label}").split()
    if found:
        subprocess.run(["docker", "rm", "-f", *found], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


class Job:
    def __init__(self, run, workflow, key, spec, matrix):
        self.run, self.workflow, self.key, self.spec, self.matrix = run, workflow, key, spec, matrix
        self.context = {**run.context, "matrix": matrix, "steps": {}, "needs": {}}
        self.outputs = {}
        name = fill(spec.get("name", key), self.context)
        self.name = f"{workflow}/{name}"
        slug = re.sub(r"[^\w.-]+", "-", self.name)
        self.directory = run.scratch / slug
        self.log = run.results / f"{slug}.log"
        self.context["runner"] = {"temp": str(self.directory / "temp")}
        unknown = set(spec) - KNOWN_JOB
        if unknown or spec.get("runs-on") != "ubuntu-latest":
            raise Unsupported(f"{self.name}: {', '.join(sorted(unknown)) or spec.get('runs-on')}")
        for step in spec["steps"]:
            if set(step) - KNOWN_STEP:
                raise Unsupported(f"{self.name}: {', '.join(sorted(set(step) - KNOWN_STEP))}")
            if "uses" in step:
                action = step["uses"].split("@")[0]
                if action not in KNOWN_WITH or set(step.get("with", {})) - KNOWN_WITH[action]:
                    raise Unsupported(f"{self.name}: {action} with {', '.join(step.get('with', {}))}")

    def execute(self):
        """True, or the name of the step that failed."""
        workspace, temp = self.directory / "work", self.directory / "temp"
        workspace.mkdir(parents=True)
        temp.mkdir()
        (self.directory / "summary").touch()
        self.run.own(self.directory)
        container = f"{self.run.label}-{self.directory.name}"
        label = f"ruxone-ci.job={container}"
        deadline = time.monotonic() + 60 * float(self.spec.get("timeout-minutes", 90)) * self.run.patience
        with self.log.open("w") as log:
            try:
                subprocess.run(
                    ["docker", "run", "-d", "--rm", "--init", "--name", container,
                     "--label", label, "-e", f"CI_LABEL={label}",
                     "-v", f"{self.directory}:{self.directory}",
                     "-v", "/var/run/docker.sock:/var/run/docker.sock",
                     # One for each job: cargo's lock is not in this directory.
                     "-v", f"{self.run.image}-{self.run.name}-{self.key}:/home/runner/.cargo/registry",
                     "-w", str(workspace), *self.run.container_options(), self.run.image, *self.run.container_command()],
                    check=True, stdout=subprocess.DEVNULL, stderr=log)
                for step in self.spec["steps"]:
                    title = step.get("name") or step.get("uses") or step["run"].strip().split("\n")[0]
                    if not condition(step.get("if"), self.context):
                        log.write(f"\n=== skipped by its condition: {title}\n")
                        continue
                    log.write(f"\n=== {title}\n")
                    log.flush()
                    if self.run.stopped.is_set():
                        return "interrupted"
                    self.context["steps"][step.get("id")] = {"outputs": {}}
                    if "uses" in step:
                        self.action(step, workspace, log)
                    elif not self.command(step, container, workspace, log, deadline):
                        return "interrupted" if self.run.stopped.is_set() else title
                self.outputs = {k: fill(v, self.context) for k, v in self.spec.get("outputs", {}).items()}
                return "interrupted" if self.run.stopped.is_set() else True
            finally:
                remove_containers(label)

    def command(self, step, container, workspace, log, deadline):
        given = self.directory / "output"
        given.write_text("")
        self.run.own(given)
        environment = {
            "CI": "true", "GITHUB_OUTPUT": given, "GITHUB_WORKSPACE": workspace, "GITHUB_SHA": self.run.head,
            "RUNNER_TEMP": self.directory / "temp", "GITHUB_STEP_SUMMARY": self.directory / "summary",
            **{k: fill(v, self.context) for k, v in {**self.spec.get("env", {}), **step.get("env", {})}.items()},
        }
        options = itertools.chain.from_iterable(("-e", f"{k}={v}") for k, v in environment.items())
        where = workspace / fill(step.get("working-directory", "."), self.context)
        try:
            done = subprocess.run(
                ["docker", "exec", *options, "-w", str(where), container, "bash", "-e", "-c", fill(step["run"], self.context)],
                stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL,
                # Ctrl-C ends docker exec with success, so it must not get there.
                start_new_session=True, timeout=max(1, deadline - time.monotonic()))
        except subprocess.TimeoutExpired:
            log.write("\nFAIL: the time limit is over\n")
            return False
        lines = given.read_text().splitlines()
        if any("<<" in line.split("=")[0] for line in lines):
            raise Unsupported(f"{self.name}: an output of several lines")
        self.context["steps"][step.get("id")]["outputs"] = dict(line.split("=", 1) for line in lines if line)
        return done.returncode == 0

    def action(self, step, workspace, log):
        action = step["uses"].split("@")[0]
        given = {k: fill(v, self.context) for k, v in step.get("with", {}).items()}
        if action == "actions/checkout":
            name = given.get("repository", self.run.name).split("/")[-1]
            commit = given.get("ref") or self.run.commit_of(name)
            target = workspace / given.get("path", ".")
            target.mkdir(exist_ok=True)
            source = str(self.run.checkout(name))
            wanted = [commit, self.run.base] if name == self.run.name else [commit]
            for command in (["init", "--quiet"], ["fetch", "--quiet", "--tags", source, *wanted],
                            ["checkout", "--quiet", "--detach", commit]):
                subprocess.run(["git", "-c", "safe.directory=*", "-C", str(target), *command], check=True, stdout=log, stderr=log)
            self.run.own(target)
            log.write(f"{name} {commit}\n")
        elif action == "actions/upload-artifact":
            source = pathlib.Path(given["path"])
            if not any(source.iterdir()):
                raise RuntimeError(f"{self.name}: nothing in {source}")
            shutil.copytree(source, self.run.results / "packages" / self.workflow / given["name"])
        elif action == "actions/download-artifact":
            shutil.copytree(self.run.results / "packages" / self.workflow / given["name"], given["path"], dirs_exist_ok=True)
        else:
            raise Unsupported(f"{self.name}: {action}")


class Run:
    def __init__(self, options):
        self.name = pathlib.Path(options.repository).name
        self.head = git(self.checkout(self.name), "rev-parse", f"{options.ref}^{{commit}}")
        self.base = git(self.checkout(self.name), "rev-parse", f"{options.base}^{{commit}}")
        self.us = options.us
        self.patience = 3  # a time limit is for GitHub's machines
        self.uid = os.getuid() or 1001
        self.label = f"ruxone-ci-{os.getpid()}"
        self.image = f"ruxone-ci-runner-{self.uid}"
        self.stopped = threading.Event()
        started = time.strftime("%Y%m%d-%H%M%S")
        self.results = pathlib.Path(options.results or f"~/.cache/ruxone-ci/{self.name}-{self.head[:12]}-{started}").expanduser().absolute()
        # Not /tmp, which can be in memory.
        self.scratch = pathlib.Path("/var/tmp") / self.label
        self.proxy = os.environ.get("https_proxy") or os.environ.get("HTTPS_PROXY")
        self.context = {
            "github": {
                "sha": self.head, "repository_owner": "local", "event_name": "pull_request",
                "event": {"before": self.base, "repository": {"visibility": "public"}, "pull_request": {"base": {"sha": self.base}, "head": {"sha": self.head}}},
            },
            "secrets": {},
        }

    def prepare(self):
        if self.results.exists() and any(self.results.iterdir()):
            raise Problem(f"{self.results} is not empty")
        self.results.mkdir(parents=True, exist_ok=True)
        self.scratch.mkdir(mode=0o755)

    def checkout(self, name):
        found = SIDE_BY_SIDE / name
        if not (found / ".git").exists():
            raise Problem(f"no checkout of {name} at {found}")
        return found

    def commit_of(self, name):
        return self.head if name == self.name else git(self.checkout(name), "rev-parse", f"{self.us}^{{commit}}")

    def own(self, path):
        if os.getuid() == 0:
            subprocess.run(["chown", "-R", f"{self.uid}:{self.uid}", str(path)], check=True)

    def container_options(self):
        options = ["--group-add", str(os.stat("/var/run/docker.sock").st_gid)]
        if self.proxy:
            certificate = os.environ.get("SSL_CERT_FILE", "/etc/ssl/certs/ca-certificates.crt")
            entry = self.scratch / "proxy-entry.sh"
            if not entry.exists():
                shutil.copy(HERE / "proxy-entry.sh", entry)
            options += ["--network", "host", "-v", f"{certificate}:/proxy-ca.crt:ro",
                        "-e", f"CI_HOST_CA={certificate}", "-e", f"CI_HOST_ENTRY={entry}"]
            options += [f"-e{name}={self.proxy}" for name in ("https_proxy", "HTTPS_PROXY")]
            options += [f"-e{name}=/proxy-ca.crt" for name in
                        ("SSL_CERT_FILE", "CURL_CA_BUNDLE", "CARGO_HTTP_CAINFO", "GIT_SSL_CAINFO", "NODE_EXTRA_CA_CERTS")]
        return options

    def container_command(self):
        return (["/opt/ci/proxy-entry.sh"] if self.proxy else []) + ["sleep", "infinity"]

    def build_image(self, plan, pull):
        if pull:
            for image in sorted({j.matrix["image"] for j in plan if "image" in j.matrix}):
                subprocess.run(["docker", "pull", "--quiet", f"docker.io/{image}"], check=True)
        command = ["docker", "build", "--quiet", *(["--pull", "--no-cache"] if pull else []), "-t", self.image, "--build-arg", f"RUNNER_UID={self.uid}"]
        with tempfile.TemporaryDirectory() as context:
            for name in ("Dockerfile", "proxy-entry.sh", "docker-in-job"):
                shutil.copy(HERE / name, context)
            if self.proxy:
                certificate = os.environ.get("SSL_CERT_FILE", "/etc/ssl/certs/ca-certificates.crt")
                shutil.copy(certificate, pathlib.Path(context) / "proxy-ca.crt")
                recipe = pathlib.Path(context) / "Dockerfile"
                text = recipe.read_text().replace(
                    "ARG RUNNER_UID=1001\n",
                    "ARG RUNNER_UID=1001\nCOPY proxy-ca.crt /proxy-ca.crt\nCOPY proxy-entry.sh /opt/ci/\n"
                    f"ENV SSL_CERT_FILE=/proxy-ca.crt https_proxy={self.proxy}\n"
                    "RUN /opt/ci/proxy-entry.sh true\n")
                recipe.write_text(text)
                command += ["--network", "host"]
            subprocess.run([*command, context], check=True, stdout=subprocess.DEVNULL)

    def jobs_of(self, workflow, spec):
        jobs = {}
        for key, job in spec["jobs"].items():
            strategy = job.get("strategy", {})
            if set(strategy.get("matrix", {"include": 0})) != {"include"}:
                raise Unsupported(f"{workflow}/{key}: matrix")
            rows = strategy.get("matrix", {}).get("include", [{}])
            jobs[key] = [Job(self, workflow, key, job, row) for row in rows]
        return jobs

    def clean(self):
        if not self.scratch.exists():
            return
        # Containers that run as root leave files of root.
        subprocess.run(["docker", "run", "--rm", "--user", "0", "-v", f"{self.scratch}:/scratch", "--entrypoint", "find",
                        self.image, "/scratch", "-mindepth", "1", "-delete"], stdout=subprocess.DEVNULL)
        shutil.rmtree(self.scratch, ignore_errors=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("repository", help="its directory beside ruxone-tools, for example ruxone-apps")
    parser.add_argument("workflow", nargs="*", help="check, build, package; or all three with: all")
    parser.add_argument("--ref", default="HEAD", help="commit to check (default HEAD of that checkout)")
    parser.add_argument("--base", default="origin/main", help="commit messages after this one are checked (default origin/main)")
    parser.add_argument("--us", default="origin/main", metavar="REF", help="commit of ruxone-us for the others (default origin/main)")
    parser.add_argument("--job", action="append", metavar="PATTERN", help="only these jobs, for example 'fedora*'; and what they need")
    parser.add_argument("--parallel", type=int, default=2, metavar="N", help="jobs at a time (default 2)")
    parser.add_argument("--results", metavar="DIR", help="empty or new directory for logs and packages (default a new one in ~/.cache/ruxone-ci)")
    parser.add_argument("--pull", action="store_true", help="first get the current images of the distributions and the runner")
    parser.add_argument("--list", action="store_true", help="only show which jobs would run")
    options = parser.parse_args()

    def stop(*_):
        raise KeyboardInterrupt

    signal.signal(signal.SIGTERM, stop)
    run = Run(options)
    try:
        return work(run, options)
    finally:
        run.clean()


def work(run, options):
    checkout = run.checkout(run.name)
    listed = git(checkout, "ls-tree", "--name-only", run.head, ".github/workflows/").splitlines()
    present = [pathlib.PurePath(f).stem for f in listed]
    wanted = options.workflow
    others = [w for w in ("build", "package") if w in present]
    if not wanted:
        wanted = ["check"]
        if others:
            print(f"Only check; {' and '.join(others)}: add the name, or all")
    elif wanted == ["all"]:
        wanted = ["check", *others]
    print(f"{run.name} {run.head[:12]}, commits after {run.base[:12]}")
    if git(checkout, "status", "--porcelain"):
        print("Note: changes that are not committed are not checked.")

    plan = []
    for name in wanted:
        if name not in present:
            raise Problem(f"{run.name} has no workflow {name}")
        spec = yaml.safe_load(git(checkout, "show", f"{run.head}:.github/workflows/{name}.yml"))
        if set(spec) - KNOWN_WORKFLOW:
            raise Unsupported(f"{name}: {', '.join(map(str, set(spec) - KNOWN_WORKFLOW))}")
        jobs = run.jobs_of(name, spec)
        chosen = {key: [j for j in js if not options.job or any(fnmatch.fnmatch(j.name.split("/", 1)[1], p) for p in options.job)]
                  for key, js in jobs.items()}
        for key, js in jobs.items():
            needs = [n for n in [spec["jobs"][key].get("needs")] if n]
            if any(not isinstance(n, str) for n in needs):
                raise Unsupported(f"{name}/{key}: needs")
            if chosen[key]:
                for n in needs:
                    chosen[n] = jobs[n]
        plan += [j for js in chosen.values() for j in js]
    if not plan:
        raise Problem("no job to run")
    if options.list:
        print("\n".join(j.name for j in plan))
        return 0

    run.prepare()
    run.build_image(plan, options.pull)
    results, lock, finished = {}, threading.Lock(), {j: threading.Event() for j in plan}

    def one(job):
        needed = [j for j in plan if j.workflow == job.workflow and j.key == job.spec.get("needs")]
        for other in needed:
            finished[other].wait()
        started = time.monotonic()
        try:
            if run.stopped.is_set():
                result = "interrupted"
            elif any(results[j] is not True for j in needed):
                result = f"{job.spec['needs']} failed"
            elif not condition(job.spec.get("if"), job.context):
                result = None
            else:
                # Of a matrix job the last value that is not empty counts, as on GitHub.
                outputs = {}
                for other in needed:
                    outputs.update({k: v for k, v in other.outputs.items() if v})
                job.context["needs"] = {job.spec.get("needs"): {"outputs": outputs}}
                result = job.execute()
        except Exception as error:  # reported as this job's failure
            result = f"{type(error).__name__}: {error}"
        with lock:
            results[job] = result
            minutes, seconds = divmod(round(time.monotonic() - started), 60)
            word = {True: "ok:  ", None: "skip:"}.get(result, "FAIL:")
            print(f"{word} {job.name} ({minutes}m{seconds:02}s)" + (f": {result}, see {job.log}" if word == "FAIL:" else ""), flush=True)
            finished[job].set()

    # The plan lists a job after the one it needs, so waiting never blocks all.
    with concurrent.futures.ThreadPoolExecutor(options.parallel) as pool:
        waiting = [pool.submit(one, job) for job in plan]
        try:
            for future in waiting:
                future.result()
        except KeyboardInterrupt:
            run.stopped.set()
            print("Stopping.", flush=True)
            for job in plan:
                remove_containers(f"ruxone-ci.job={run.label}-{job.directory.name}")
    passed = sum(r is True for r in results.values())
    skipped = sum(r is None for r in results.values())
    print(f"{passed} of {len(plan)} jobs passed" + (f", {skipped} skipped" if skipped else "") + f"; logs in {run.results}")
    return 0 if passed + skipped == len(plan) else 1


if __name__ == "__main__":
    try:
        sys.exit(main())
    except Unsupported as error:
        sys.exit(f"Not supported here, extend ci/run-local.py: {error}")
    except Problem as error:
        sys.exit(f"Error: {error}")
