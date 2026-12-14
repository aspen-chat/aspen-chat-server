#!/usr/bin/env python3
"""Checks that a deployment on a three-server NATS JetStream cluster keeps its events in order and
replays them, while each server of the cluster is restarted in turn, against the services in
docker-compose.yaml.

    scripts/check_nats_cluster.py --bin target/debug

It runs a deployment of `stack.Stack`'s whose NATS is a cluster of three servers in containers of
its own, each keeping JetStream's memory streams, as `deploy/aws` runs them, and gives both
servers every cluster server's address (`nats_url`) and `[nats] replicas = 3`. Then it checks:

- the two streams and every bucket the servers made are kept on all three servers;
- a member's event stream, open throughout, receives every message posted in the order it was
  posted, with rising sequences, while each NATS server in turn stops, comes back with nothing in
  memory, and catches up, as a rolling update replaces them, including messages posted while one
  is down, and has each step's within `CAUGHT_UP_SECONDS` of its last post, whichever server holds
  the API server's consumer; a post refused with `serverBusy` while a stream elects its leader is
  sent again, as an app sends it;
- a second connection that resumes from before the last restart is replayed exactly the events
  the first received after that point, in the same order;
- the streams are still on all three servers afterwards.

Needs what `stack.Stack` needs.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

from stack import IMAGES, Failed, Ports, Stack, WebSocket, start_services, wait_for, wait_for_services

PORTS = Ports(nats=14622, api=18600, voice=19601, api_metrics=19664, voice_metrics=19665, rtc_min=46600,
              rtc_max=46799, transfer=13879, relay_min=46800, relay_max=46899)
# Each cluster server's client and monitoring ports on this machine, the first client port the
# stack's own.
CLIENT_PORTS = [PORTS.nats, PORTS.nats + 1, PORTS.nats + 2]
MONITOR_PORTS = [18622, 18623, 18624]
PASSWORD = "nats-cluster-check-password"
REPLICAS = 3
# The streams the API servers make (`app::ASPEN_NATS_STREAM_NAME`, `voice_protocol::control::REPORT_STREAM`)
# and the buckets' streams (`KV_` and `app::deployment_settings`'s, `app::fleet`'s, and
# `aspen_limits::suspension`'s names).
STREAMS = ["aspen_omni_stream", "aspen_voice_reports", "KV_aspen_settings", "KV_aspen_fleet", "KV_aspen_rate_limits"]
# Messages posted at each step.
BATCH = 5
# How long the open stream may take to receive what was posted after a server came back. A
# server's reading of the stream notices a lost consumer within two of its heartbeats
# (`aspen_bus`'s `ORDERED_HEARTBEAT`, a second) and opens another; this leaves room for that and a
# slow machine, and is far short of the half minute a reading that waits out its pull request
# takes.
CAUGHT_UP_SECONDS = 10
# How long a post may go on being refused while the cluster elects a stream's leader, which takes
# a few seconds.
ELECTION_SECONDS = 20


def say(message: str) -> None:
    print(f"nats cluster: {message}", flush=True)


class ClusterStack(Stack):
    """A stack whose NATS is a JetStream cluster of three servers on a Docker network of its own,
    each advertising its client port on this machine, where the servers reach it."""

    def node(self, index: int) -> str:
        return f"{self.nats}-{index + 1}"

    @property
    def network(self) -> str:
        return f"{self.nats}-net"

    def nats_urls(self) -> list[str]:
        return [f"nats://127.0.0.1:{port}" for port in CLIENT_PORTS]

    def start_nats(self) -> None:
        subprocess.run(["docker", "network", "rm", self.network], capture_output=True)
        subprocess.run(["docker", "network", "create", self.network], check=True, capture_output=True)
        config = self.work / "nats"
        config.mkdir(exist_ok=True)
        routes = json.dumps([f"nats-route://route:route-password@{self.node(other)}:6222" for other in range(3)])
        for index in range(3):
            (config / f"{index + 1}.conf").write_text(
                f'server_name: "{self.node(index)}"\n'
                "listen: 0.0.0.0:4222\n"
                f'client_advertise: "127.0.0.1:{CLIENT_PORTS[index]}"\n'
                "http: 0.0.0.0:8222\n"
                'authorization { token: "aspen_test" }\n'
                'jetstream { store_dir: "/tmp/jetstream", max_memory_store: 512MB, max_file_store: 1GB }\n'
                "cluster {\n"
                '  name: "aspen"\n'
                "  listen: 0.0.0.0:6222\n"
                f"  routes: {routes}\n"
                '  authorization { user: "route", password: "route-password" }\n'
                "}\n"
            )
        for index in range(3):
            self.start_node(index)
        for index in range(3):
            wait_for(f"NATS server {index + 1} to be current with its cluster", lambda: healthy(index), 60)

    def start_node(self, index: int) -> None:
        subprocess.run(
            ["docker", "run", "-d", "--name", self.node(index), "--network", self.network,
             "-p", f"127.0.0.1:{CLIENT_PORTS[index]}:4222", "-p", f"127.0.0.1:{MONITOR_PORTS[index]}:8222",
             "-v", f"{self.work / 'nats'}:/etc/aspen-nats:ro", IMAGES["nats"], "-c", f"/etc/aspen-nats/{index + 1}.conf"],
            check=True, capture_output=True,
        )

    def stop_node(self, index: int) -> None:
        """Stops a cluster server and removes it, with what it kept in memory and on disk, so it
        starts again empty, as a rolling update's replacement does."""
        subprocess.run(["docker", "stop", self.node(index)], check=True, capture_output=True)
        subprocess.run(["docker", "rm", self.node(index)], check=True, capture_output=True)

    def stop(self, drop: bool = False) -> None:
        super().stop(drop)
        subprocess.run(["docker", "rm", "-f", *(self.node(index) for index in range(3))], capture_output=True)
        subprocess.run(["docker", "network", "rm", self.network], capture_output=True)


def monitor(index: int, path: str) -> tuple[int, dict]:
    try:
        with urllib.request.urlopen(f"http://127.0.0.1:{MONITOR_PORTS[index]}{path}", timeout=5) as response:
            return response.status, json.load(response)
    except urllib.error.HTTPError as error:
        return error.code, json.load(error)


def healthy(index: int) -> bool:
    """Whether the server is current with its cluster's metadata and every stream it keeps."""
    return monitor(index, "/healthz")[0] == 200


def replicas(index: int) -> dict[str, int]:
    """How many servers keep each stream, as server `index` knows the stream's configuration."""
    found = {}
    for account in monitor(index, "/jsz?accounts=true&streams=true&config=true")[1].get("account_details", []):
        for stream in account.get("stream_detail", []):
            found[stream["name"]] = stream["config"]["num_replicas"]
    return found


def expect(condition: bool, what: str) -> None:
    if not condition:
        raise Failed(what)
    say(f"ok: {what}")


class Reader:
    """An identified event stream connection, keeping each event's sequence."""

    def __init__(self, stack: Stack, token: str, resume_after: int | None = None):
        self.socket = WebSocket(f"ws://127.0.0.1:{stack.ports.api}/api/v1/events")
        identify = {"type": "identify", "sessionToken": token}
        if resume_after is not None:
            identify["resumeAfter"] = resume_after
        self.socket.send(identify)
        self.ready = self.socket.receive(10)
        if not self.ready or self.ready.get("type") != "ready":
            raise Failed(f"the event stream answered {self.ready}, closed {self.socket.closed}")
        self.events: list[tuple[int, dict]] = []

    def gather(self, seconds: float) -> None:
        deadline = time.monotonic() + seconds
        while (left := deadline - time.monotonic()) > 0:
            frame = self.socket.receive(left)
            if frame is None:
                if self.socket.closed is not None:
                    raise Failed(f"the event stream closed with {self.socket.closed}")
                continue
            if frame.get("type") == "event":
                self.events.append((frame["sequence"], frame["event"]))

    def gather_messages(self, channel: str, count: int, seconds: float) -> None:
        """Gathers until `count` messages of `channel` have come, or `seconds` pass."""
        deadline = time.monotonic() + seconds
        while len(self.messages(channel)) < count and (left := deadline - time.monotonic()) > 0:
            self.gather(min(left, 0.25))

    def messages(self, channel: str) -> list[tuple[int, str]]:
        """The sequence and id of every message created in `channel`, in the order received."""
        return [(sequence, event["id"]) for sequence, event in self.events
                if event.get("serverEvent") == "message" and event.get("type") == "create"
                and event.get("channelId") == channel]


def post(stack: Stack, token: str, channel: str, posted: list[str], what: str) -> None:
    """Posts `BATCH` messages, each sent again, as an app sends it, while it is refused with
    `serverBusy`: while the cluster elects a new leader for a stream whose leader was lost, NATS
    takes no events, and a post is refused having kept nothing."""
    for number in range(BATCH):
        path = f"/channels/{channel}/messages"
        body = {"content": f"{what} {number}", "attachments": []}
        deadline = time.monotonic() + ELECTION_SECONDS
        while True:
            status, text = stack.request("POST", path, body, token)
            if status == 503 and json.loads(text).get("code") == "serverBusy" and time.monotonic() < deadline:
                say(f"a post {what} was refused with serverBusy; sending it again")
                time.sleep(1)
                continue
            if status != 201:
                raise Failed(f"POST {path}: {status} {text[:300]}")
            break
        posted.append(json.loads(text)["id"])


def check(stack: ClusterStack) -> None:
    for index in range(3):
        # The fleet's bucket is made by the API server's first heartbeat, a moment after it serves.
        wait_for(f"server {index + 1} to keep both streams and every bucket on all three servers",
                 lambda: all(replicas(index).get(name) == REPLICAS for name in STREAMS), 30)
        say(f"ok: server {index + 1} keeps both streams and every bucket on all three servers")

    name = f"natscluster{os.getpid()}"
    stack.api("POST", "/users", {"name": name, "password": PASSWORD})
    token = stack.api("POST", "/auth/login", {"username": name, "password": PASSWORD})["sessionToken"]
    club = stack.api("POST", "/communities", {"name": "NATS cluster"}, token=token)
    channel = next(c["id"] for c in stack.api("GET", f"/communities/{club['id']}/channels", token=token)["data"]
                   if c["ty"] == "text")

    reader = Reader(stack, token)
    posted: list[str] = []
    post(stack, token, channel, posted, "before any restart")
    resume_after = None
    for index in range(3):
        reader.gather(1)
        if index == 2:
            # The last sequence received before the last restart, which a resume starts after.
            resume_after = reader.events[-1][0]
        say(f"stopping NATS server {index + 1}")
        stack.stop_node(index)
        post(stack, token, channel, posted, f"while server {index + 1} is down")
        stack.start_node(index)
        wait_for(f"NATS server {index + 1} to catch up with its cluster", lambda: healthy(index), 90)
        post(stack, token, channel, posted, f"after server {index + 1} came back")
        reader.gather_messages(channel, len(posted), CAUGHT_UP_SECONDS)
        expect([id for _, id in reader.messages(channel)] == posted,
               f"within {CAUGHT_UP_SECONDS} s of the last post, the open stream received every message posted "
               f"before, while, and after server {index + 1} was down")
    reader.gather(3)

    received = reader.messages(channel)
    expect([id for _, id in received] == posted,
           f"the open stream received all {len(posted)} messages, each once, in the order they were posted")
    sequences = [sequence for sequence, _ in reader.events]
    expect(sequences == sorted(set(sequences)), "every event it received came with a higher sequence than the last")

    resumed = Reader(stack, token, resume_after)
    expect(resumed.ready.get("resumed") is True, "a connection resuming from before the last restart is resumed")
    resumed.gather(3)
    expect(resumed.events == [(sequence, event) for sequence, event in reader.events if sequence > resume_after],
           "and is replayed exactly what the open stream received after that point, in the same order")

    for index in range(3):
        held = replicas(index)
        expect(all(held.get(name) == REPLICAS for name in STREAMS[:2]),
               f"after every restart, server {index + 1} still keeps both streams on all three")


def main() -> None:
    parser = argparse.ArgumentParser(description="Check events keep their order and replay on a NATS cluster.")
    parser.add_argument("--bin", type=Path, required=True, help="the directory holding the binaries")
    parser.add_argument("--start-services", action="store_true", help="docker compose up the services first")
    args = parser.parse_args()
    if shutil.which("docker") is None:
        sys.exit("nats cluster: docker is required")
    if args.start_services:
        start_services()
    try:
        wait_for_services()
        settings = (
            "[nats]\n"
            f'monitor_url = "http://127.0.0.1:{MONITOR_PORTS[0]}"\n'
            f"replicas = {REPLICAS}\n"
        )
        with ClusterStack(args.bin.resolve(), "natscluster", PORTS, settings) as stack:
            check(stack)
        say("passed")
    except Failed as failure:
        say(f"FAILED: {failure}")
        sys.exit(1)


if __name__ == "__main__":
    main()
