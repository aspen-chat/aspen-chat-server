#!/usr/bin/env python3
"""Two Aspen deployments on one machine, federating over real TLS, for developing federation.

    scripts/dev_federation.py up       # certificates, services, databases, and both servers
    scripts/dev_federation.py check    # exercises federation between them
    scripts/dev_federation.py down     # stops the servers and their services

The deployments are `alpha.localhost:8443` and `beta.localhost:8444`. Names under `localhost`
resolve to the loopback address on their own, and each server presents a certificate for its
name from the development certificate authority (`scripts/dev_ca.py`), which each trusts for
calls to the other through `[federation.development] extra_root_certificates`. To reach them from
a browser or another tool, trust `target/dev-ca/ca.pem` there. Nothing here serves plain HTTP.

Each is a detached `stack.Stack`: a database of its own (`aspen_dev_alpha`, `aspen_dev_beta`) in
the docker-compose PostgreSQL, and a NATS and a Valkey of its own in containers it starts, so
neither shares an event stream, rate limits, or fleet heartbeats with the other or with a
development stack on the usual ports, and no voice server. Everything else it makes is in
`target/dev-federation/`: each deployment's `aspen.toml`, its server's log (`api.log`), and the
server's pid, by which a later run finds it. The servers are the debug builds in `target/debug`
(`cargo build` first), or, with `--alpha-bin` and `--beta-bin`, builds of other versions, which is
how two versions are checked against each other; `up` leaves them running and `down` stops them,
and `up` does not move a running server to another build: it says to run `down` first. Databases
are kept between runs; `down --drop` drops them too.

Needs Python 3.10, `openssl`, and `docker compose` with the database and SeaweedFS services up
(`up --start-services` starts them).
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import urllib.parse
from dataclasses import dataclass
from pathlib import Path

from dev_ca import CA, issue
from stack import Failed, Ports, Stack, clean_env, start_services, wait_for_services
from web_client import built_or_stand_in

REPO = Path(__file__).resolve().parent.parent
WORK = REPO / "target" / "dev-federation"
BIN = REPO / "target" / "debug"
PASSWORD = "dev-federation-password"


@dataclass(frozen=True)
class Deployment:
    name: str
    port: int
    nats_port: int
    valkey_port: int
    metrics_port: int
    # `settings set` flags giving its federation gates, which are deployment settings.
    gates: tuple[str, ...]

    @property
    def host(self) -> str:
        return f"{self.name}.localhost"

    @property
    def domain(self) -> str:
        return f"{self.host}:{self.port}"

    @property
    def dir(self) -> Path:
        return WORK / self.name

    @property
    def database(self) -> str:
        return stack_of(self).database


# Alpha lets its users go only where it allows and takes anyone's; beta shares one block list
# between both directions. Their bots stay home, but alpha takes others' bots unless blocked.
ALPHA = Deployment("alpha", 8443, 4231, 6391, 19471, (
    "--users-emigration", "allowList", "--users-immigration", "open",
    "--bots-emigration", "closed", "--bots-immigration", "blockList",
))
BETA = Deployment("beta", 8444, 4232, 6392, 19472, (
    "--users-emigration", "blockList", "--users-immigration", "blockList", "--users-shared-list", "true",
))
DEPLOYMENTS = [ALPHA, BETA]
# What both deployments' aspen.toml adds to a stack's.
SETTINGS = (
    # Checks run back to back, registering and contacting more often than a person would.
    "[rate_limits]\n"
    "enabled = false\n"
    "[federation.development]\n"
    f"extra_root_certificates = [{json.dumps(str(CA))}]\n"
    "allow_private_addresses = true\n"
)


def say(message: str) -> None:
    print(f"dev-federation: {message}", flush=True)


def run(*args: str, **kwargs) -> subprocess.CompletedProcess:
    return subprocess.run(list(args), capture_output=True, text=True, **kwargs)


def bin_of(deployment: Deployment) -> Path:
    """The build a deployment runs: the one `up` was given for it, or `target/debug`."""
    chosen = deployment.dir / "bin"
    return Path(chosen.read_text().strip()) if chosen.exists() else BIN


# Each deployment's stack, made once a run, after `up` has recorded the build it runs.
STACKS: dict[str, Stack] = {}


def stack_of(deployment: Deployment) -> Stack:
    if deployment.name not in STACKS:
        web_client, _ = built_or_stand_in(WORK / "web-client")
        STACKS[deployment.name] = Stack(
            bin_of(deployment), f"dev_{deployment.name}",
            Ports(nats=deployment.nats_port, api=deployment.port, voice=0, api_metrics=deployment.metrics_port,
                  voice_metrics=0, rtc_min=0, rtc_max=0, transfer=0, relay_min=0, relay_max=0,
                  valkey=deployment.valkey_port),
            SETTINGS, public_host=deployment.host, web_client=web_client, detached=deployment.dir, voice=False,
            tls=issue(deployment.host), listen=("::1", "127.0.0.1"),
        )
    return STACKS[deployment.name]


def running_pid(deployment: Deployment) -> int | None:
    """The pid of `deployment`'s server, while it runs."""
    return stack_of(deployment).running("api")


def tls_context():
    return stack_of(ALPHA).tls


def request(method: str, url: str, body: dict | None = None, token: str | None = None,
            device: bool = True) -> tuple[int, str]:
    """`url` is one of the two deployments'. Without `token`, presents a device credential of
    that deployment unless `device` is off."""
    host = urllib.parse.urlsplit(url).netloc
    deployment = next((d for d in DEPLOYMENTS if d.domain == host), None)
    if deployment is None:
        raise Failed(f"{url} is neither deployment's")
    return stack_of(deployment).request(method, url, body, token, device=device)


def restart(deployment: Deployment, extra_env: dict[str, str] | None = None) -> None:
    """Starts `deployment` again, with `extra_env` laid over its configuration."""
    say(f"restarting {deployment.name}")
    stack_of(deployment).restart_api(extra_env)


def up(args: argparse.Namespace) -> None:
    if args.start_services:
        say("starting the database and SeaweedFS")
        start_services()
        wait_for_services()
    for deployment, given in [(ALPHA, args.alpha_bin), (BETA, args.beta_bin)]:
        deployment.dir.mkdir(parents=True, exist_ok=True)
        bins = Path(given).resolve() if given is not None else BIN.resolve()
        program = stack_of(deployment).running_program("api")
        # A running server stays the build it was started from, so recording another for it
        # would migrate its database with that one's migrator and have `check` take it for it.
        if program is not None and program.parent != bins:
            raise Failed(
                f"{deployment.name} is running the build in {program.parent}, not {bins}: "
                f"run `{sys.argv[0]} down` first, then `up` with the builds to run"
            )
        (deployment.dir / "bin").write_text(str(bins))
    STACKS.clear()
    if not built_or_stand_in(WORK / "web-client")[1]:
        say("the deployments serve a stand-in web client; `pnpm build` in client/ for the real one")
    for deployment in DEPLOYMENTS:
        if running_pid(deployment) is not None:
            say(f"{deployment.name} is already running")
        else:
            say(f"starting {deployment.name} at https://{deployment.domain}")
        stack_of(deployment).start()
        terminal(deployment, "settings", "set", *deployment.gates)
    say("both deployments are up:")
    for deployment in DEPLOYMENTS:
        print(f"  https://{deployment.domain}  log {deployment.dir / 'api.log'}")
    print(f"  trust {CA} to reach them from elsewhere")


def down(args: argparse.Namespace) -> None:
    for deployment in DEPLOYMENTS:
        say(f"stopping {deployment.name}")
        stack_of(deployment).stop(drop=args.drop)
        if args.drop:
            say(f"dropped the database {deployment.database}")


def terminal(deployment: Deployment, *args: str) -> str:
    """Runs an operator command on `deployment` and returns what it printed."""
    try:
        return stack_of(deployment).command(*args)
    except Failed as failure:
        raise Failed(f"on {deployment.name}: {failure}") from None


def api(deployment: Deployment, method: str, path: str, body: dict | None = None, token: str | None = None,
        expect: tuple = (200, 201, 204)) -> dict:
    status, text = request(method, f"https://{deployment.domain}/api/v1{path}", body, token)
    if status not in expect:
        raise Failed(f"{deployment.name}: {method} {path}: {status} {text[:400]}")
    return json.loads(text) if text else {}


def sign_in(deployment: Deployment, name: str) -> str:
    status, _ = request("POST", f"https://{deployment.domain}/api/v1/users", {"name": name, "password": PASSWORD})
    if status not in (201, 409):
        raise Failed(f"registering {name} on {deployment.name} answered {status}")
    return api(deployment, "POST", "/auth/login", {"username": name, "password": PASSWORD})["sessionToken"]


def expect(condition: bool, what: str) -> None:
    if not condition:
        raise Failed(what)
    say(f"ok: {what}")


def main() -> int:
    from dev_federation_check import check

    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    start = commands.add_parser("up", help="start both deployments")
    start.add_argument("--alpha-bin", help="directory of the builds alpha runs (target/debug by default)")
    start.add_argument("--beta-bin", help="directory of the builds beta runs, such as an older release's")
    start.add_argument("--start-services", action="store_true",
                       help="docker compose up the database and SeaweedFS first, and wait for them")
    start.set_defaults(run=up)
    commands.add_parser("check", help="exercise federation between them").set_defaults(run=check)
    stop = commands.add_parser("down", help="stop both deployments")
    stop.add_argument("--drop", action="store_true", help="drop their databases too")
    stop.set_defaults(run=down)
    args = parser.parse_args()
    try:
        args.run(args)
    except Failed as failure:
        say(f"FAILED: {failure}")
        return 1
    except subprocess.CalledProcessError as error:
        say(f"FAILED: {' '.join(error.cmd)}: {error.stderr}")
        return 1
    return 0


if __name__ == "__main__":
    # dev_federation_check imports this module by name. Registering the script under that name
    # keeps one copy of its state (the servers it started) and of `Failed`, which `main` catches.
    sys.modules.setdefault("dev_federation", sys.modules[__name__])
    sys.exit(main())
