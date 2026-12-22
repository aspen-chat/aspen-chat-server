#!/usr/bin/env python3
"""Checks that taking access away, or giving it, reaches everything already open.

    scripts/check_permissions.py --bin target/debug

Every change to who may see or do what is tried against a deployment of its own (`stack.Stack`,
or with `--ul` `stack.UlStack`, Aspen Ultra Lite),
watching each place someone on either side of the change could notice it: REST reads, an open
event stream, a call in progress on the voice server, the operator commands, and attachments.
`AGENTS.md`'s revocation checklist names what each feature must answer; this is where the
answers are checked. Add a scenario here with each feature that grants or shows something.

Needs Python 3.10 and nothing beyond its standard library but the `openssl` command, which the
stand-in identity provider signs with and the development authority issues its certificate with
(`oidc_provider_stand_in`, `dev_ca`), and what the deployment needs: for the full one,
`docker compose` with the database, valkey, and seaweedfs services up (`--start-services` starts
them) and the NATS image the stack runs its own of.
"""

from __future__ import annotations

import argparse
import base64
import datetime
import hashlib
import html.parser
import json
import shutil
import ssl
import struct
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
import zlib
from collections.abc import Callable
from pathlib import Path

from software_authenticator import totp
from software_passkey import SoftwarePasskey, b64url
import dev_ca
import oidc_provider_stand_in
import stack as deployments
from stack import REPO, Deployment, EventStream, Failed, Ports, WebSocket, valkey_integer, wait_for

PORTS = Ports(nats=14322, api=18100, voice=19101, api_metrics=19564, voice_metrics=19565, rtc_min=45200, rtc_max=45399,
              transfer=13578, relay_min=46100, relay_max=46199)
PASSWORD = "check-permissions-password"
# An Android app the deployment names (`[auth] android_apps`), whose passkey ceremonies it accepts.
ANDROID_APP = ("org.example.fork", bytes(range(32)))
# Scenarios make several accounts and many changes in moments, as no person would. Mail goes to
# an SMTP port nothing listens on, so what is queued stays among the jobs to be read. The stand-in
# identity provider is on this machine, with a certificate from the development authority
# (`oidc_provider_stand_in`).
SETTINGS = ("[rate_limits]\nenabled = false\n"
            "[email]\nsmtp_url = \"smtp://127.0.0.1:9\"\nfrom = \"Aspen <noreply@localhost>\"\n"
            f"[auth]\nandroid_apps = [\"{ANDROID_APP[0]}={ANDROID_APP[1].hex()}\"]\n"
            f"[identity_providers]\nallow_private_addresses = true\nca_file = {json.dumps(str(dev_ca.CA))}\n")
# Where the stand-in identity provider listens (`oidc_provider_stand_in`).
OIDC_PORT = 18443


def eventually(probe, seconds: float = 15) -> bool:
    """Whether `probe` comes true within `seconds`, as what a job does after a request does."""
    try:
        wait_for("it", probe, seconds)
        return True
    except Failed:
        return False


def say(message: str) -> None:
    print(f"permissions: {message}", flush=True)


def field_of(body: str, name: str) -> object:
    """`name` in a response body that is a JSON object, or None when the body is not one."""
    try:
        answer = json.loads(body)
    except ValueError:
        return None
    return answer.get(name) if isinstance(answer, dict) else None


def code_of(body: str) -> object:
    """The `code` of a refusal's Problem."""
    return field_of(body, "code")


class Checks:
    def __init__(self) -> None:
        self.failed: list[str] = []
        self.passed = 0

    def __call__(self, what: str, ok: bool, detail: object = "") -> None:
        if ok:
            self.passed += 1
            print(f"  ok    {what}", flush=True)
        else:
            self.failed.append(what)
            print(f"  FAIL  {what}{f'  ({detail})' if detail != '' else ''}", flush=True)


def soon(condition, seconds: float = 5) -> bool:
    """Whether `condition` holds within `seconds`."""
    deadline = time.monotonic() + seconds
    while not condition():
        if time.monotonic() > deadline:
            return False
        time.sleep(0.05)
    return True


def of(events: list[dict], kind: str, **fields) -> list[dict]:
    """The events of `kind` that carry each of `fields` with that value. An update leaves out what
    did not change, so `field=None` finds only an event that says the field is now null."""
    return [e for e in events
            if e.get("serverEvent") == kind and all(k in e and e[k] == v for k, v in fields.items())]


class World:
    """An owner and a member of one community, each signed in, the member's stream open."""

    def __init__(self, stack: Deployment, run: str):
        self.stack = stack
        self.run = run
        self.owner = self.account("owner")
        self.member = self.account("member")
        made = stack.api("POST", "/communities", {"name": f"Permissions {run}"}, self.owner["token"])
        self.community = made.get("id") or made["data"]["id"]
        invite = stack.api("POST", f"/communities/{self.community}/invites", {}, self.owner["token"])
        stack.api("PUT", f"/communities/{self.community}/members/@me",
                  {"inviteCode": invite.get("code") or invite.get("id")}, self.member["token"])
        roles = stack.api("GET", f"/communities/{self.community}/roles", token=self.owner["token"])["data"]
        self.everyone = next(r["id"] for r in roles if r["everyone"])
        self.stream = stack.events(self.member["token"])
        self.stream.gather(0.5)

    def account(self, role: str) -> dict:
        name = f"{role}{self.run}"
        user = self.stack.api("POST", "/users", {"name": name, "password": PASSWORD})
        return {"id": user["id"], "name": name, **self.sign_in(name)}

    def sign_in(self, name: str, password: str = PASSWORD) -> dict:
        signed = self.stack.api("POST", "/auth/login", {"username": name, "password": password})
        return {"token": signed["sessionToken"], "refresh": signed["refreshToken"]}

    def as_owner(self, method: str, path: str, body: dict | None = None):
        return self.stack.api(method, path, body, self.owner["token"])

    def channel(self, name: str, ty: str = "text", overrides: list | None = None, category: str | None = None) -> str:
        body = {"name": name, "ty": ty, "community": self.community, "sortIndex": 1}
        if overrides is not None:
            body["overrides"] = overrides
        if category is not None:
            body["parentCategory"] = category
        return self.as_owner("POST", "/channels", body)["id"]

    def role(self, name: str, permissions: list[str] | None = None) -> str:
        return self.as_owner("POST", f"/communities/{self.community}/roles",
                             {"name": name, "permissions": permissions or []})["id"]

    def give(self, role: str) -> None:
        self.as_owner("PUT", f"/communities/{self.community}/members/{self.member['id']}/roles/{role}")

    def recruit(self, role: str) -> dict:
        """Another account, joined to the community."""
        joiner = self.account(role)
        invite = self.as_owner("POST", f"/communities/{self.community}/invites", {})
        self.stack.api("PUT", f"/communities/{self.community}/members/@me",
                       {"inviteCode": invite.get("code") or invite.get("id")}, joiner["token"])
        return joiner

    def post(self, channel: str, content: str) -> str:
        return self.as_owner("POST", f"/channels/{channel}/messages", {"content": content, "attachments": []})["id"]

    def member_sees(self, channel: str) -> bool:
        return self.stack.status("GET", f"/channels/{channel}", token=self.member["token"]) == 200

    def listed(self, channel: str) -> bool:
        read = self.stack.api("GET", f"/communities/{self.community}?include=channels,roles",
                              token=self.member["token"])
        included = read.get("included", {})
        return any(c["id"] == channel for c in included.get("channels", [])) or any(
            o["channel"] == channel for o in included.get("channelOverrides", []))

    def hears_message(self, channel: str) -> bool:
        posted = self.post(channel, "can you hear this?")
        return bool(of(self.stream.gather(1.0), "message", id=posted))


def private_channels(world: World, check: Checks) -> None:
    say("a channel made private")
    secret = world.channel("secret", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    got = world.stream.gather(1.0)
    check("its creation and overrides do not reach the member",
          not of(got, "channel") and not of(got, "channelOverride"), [e["serverEvent"] for e in got])
    check("the member cannot read it", not world.member_sees(secret))
    check("nor find it, or its overrides, in the community's read", not world.listed(secret))
    check("nor read its read state",
          world.stack.status("GET", f"/channels/{secret}/read-states/@me", token=world.member["token"]) == 404)
    check("nor hear what is said in it", not world.hears_message(secret))


def granting_and_revoking(world: World, check: Checks) -> None:
    say("access given by a role and an override, then taken away")
    staff = world.role("Staff")
    secret = world.channel("staff-only", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", {"allow": ["viewChannel"], "deny": []})
    check("an override for a role the member lacks does not reach them",
          not of(world.stream.gather(0.8), "channelOverride"))
    world.give(staff)
    world.stream.gather(0.8)
    check("given the role, the member reads the channel", world.member_sees(secret))
    check("and finds it in the community's read", world.listed(secret))
    check("and hears what is said in it", world.hears_message(secret))
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", {"allow": [], "deny": ["viewChannel"]})
    got = world.stream.gather(1.0)
    check("an override shutting the member out reaches them, so they can let it go",
          len(of(got, "channelOverride", channel=secret)) == 1, [e["serverEvent"] for e in got])
    check("and then they cannot read it", not world.member_sees(secret))
    check("nor hear it", not world.hears_message(secret))
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", {"allow": ["viewChannel"], "deny": []})
    got = world.stream.gather(1.0)
    check("letting the role back in reaches the member, about a channel they did not have",
          len(of(got, "channelOverride", channel=secret)) == 1 and world.member_sees(secret))
    world.as_owner("DELETE", f"/roles/{staff}")
    got = world.stream.gather(1.0)
    check("deleting the role reaches the member", bool(of(got, "role", id=staff)))
    check("and with it they cannot read the channel", not world.member_sees(secret))
    check("nor hear it", not world.hears_message(secret))


def edits_after_send(world: World, check: Checks) -> None:
    say("editing a message once Send messages is taken away")
    stack, member = world.stack, world.member
    quiet = world.channel("quiet")
    said = stack.api("POST", f"/channels/{quiet}/messages", {"content": "before", "attachments": []},
                     member["token"])["id"]
    world.as_owner("PUT", f"/channels/{quiet}/overrides/{world.everyone}", {"allow": [], "deny": ["sendMessages"]})
    check("the member cannot put new words in their message",
          stack.status("PATCH", f"/messages/{said}", {"content": "after"}, member["token"]) == 403)
    check("but may clear what it said",
          stack.status("PATCH", f"/messages/{said}", {"content": ""}, member["token"]) == 200)
    world.as_owner("DELETE", f"/channels/{quiet}/overrides/{world.everyone}")
    check("and with Send messages back, edits it again",
          stack.status("PATCH", f"/messages/{said}", {"content": "again"}, member["token"]) == 200)


def moves_and_categories(world: World, check: Checks) -> None:
    say("a channel moved into a hidden category and out, and the category deleted")
    hidden = world.as_owner("POST", f"/communities/{world.community}/categories", {"name": "Mods", "sortIndex": 9})["id"]
    world.as_owner("PUT", f"/categories/{hidden}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    lounge = world.channel("lounge")
    world.stream.gather(0.8)
    world.as_owner("PATCH", f"/channels/{lounge}", {"parentCategory": hidden})
    check("the move into the hidden category reaches the member once",
          len(of(world.stream.gather(1.0), "channel", id=lounge)) == 1)
    world.as_owner("PATCH", f"/channels/{lounge}", {"name": "lounge-renamed"})
    check("and nothing about it after", not of(world.stream.gather(0.8), "channel"))
    check("nor what is said in it", not world.hears_message(lounge))
    world.as_owner("PATCH", f"/channels/{lounge}", {"parentCategory": None})
    check("moving it out reaches the member again", len(of(world.stream.gather(1.0), "channel", id=lounge)) == 1)
    world.as_owner("PATCH", f"/channels/{lounge}", {"parentCategory": hidden})
    world.stream.gather(0.8)
    world.as_owner("DELETE", f"/categories/{hidden}")
    got = world.stream.gather(1.0)
    check("deleting the category moves its channel out, into the member's view",
          any(e.get("parentCategory", "unset") is None for e in of(got, "channel", id=lounge)) and world.member_sees(lounge))


def hidden_categories(world: World, check: Checks) -> None:
    say("a category hidden by its own overrides, then shown, then hidden again")
    stack, member = world.stack, world.member["token"]

    def listed(category: str) -> bool:
        read = stack.api("GET", f"/communities/{world.community}?include=categories,roles", token=member)
        included = read.get("included", {})
        return any(c["id"] == category for c in included.get("categories", [])) or any(
            o["category"] == category for o in included.get("categoryOverrides", []))

    hidden = world.as_owner("POST", f"/communities/{world.community}/categories", {"name": "Secret", "sortIndex": 9})["id"]
    world.stream.gather(0.5)
    world.as_owner("PUT", f"/categories/{hidden}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    got = world.stream.gather(1.0)
    check("hiding it reaches the member once, so they can let it go",
          len(of(got, "categoryOverride", category=hidden)) == 1, [e["serverEvent"] for e in got])
    world.as_owner("PATCH", f"/categories/{hidden}", {"name": "Secret plans"})
    check("and nothing about it after", not of(world.stream.gather(0.8), "category"))
    check("they do not find it, or its overrides, in the community's read", not listed(hidden))
    check("nor read it, its channels, or fold it",
          stack.status("GET", f"/categories/{hidden}", token=member) == 404
          and stack.status("GET", f"/categories/{hidden}/channels", token=member) == 404
          and stack.status("PUT", f"/categories/{hidden}/collapses/@me", token=member) == 404)
    check("nor mute it, or choose what it tells of",
          stack.status("PUT", f"/categories/{hidden}/mutes/@me", {}, token=member) == 404
          and stack.status("PUT", f"/categories/{hidden}/notification-settings/@me", {"level": "all"},
                           token=member) == 404)
    folded = stack.api("PUT", f"/communities/{world.community}/category-collapses/@me", token=member)
    check("folding every category leaves it out", hidden not in folded["categories"], folded)
    check("and tells their devices nothing of it",
          all(hidden not in e.get("categories", []) for e in of(world.stream.gather(0.8), "categoryCollapseChanged")))
    stack.api("DELETE", f"/communities/{world.community}/category-collapses/@me", token=member)
    world.stream.gather(0.5)
    inside = world.channel("let-in", category=hidden,
                           overrides=[{"role": world.everyone, "allow": ["viewChannel"], "deny": []}])
    world.stream.gather(0.8)
    check("a channel in it whose own override lets them view it is theirs, the category still not",
          world.member_sees(inside) and not listed(hidden))
    world.as_owner("DELETE", f"/categories/{hidden}/overrides/{world.everyone}")
    got = world.stream.gather(1.0)
    check("showing it reaches the member, about a category they did not have",
          len(of(got, "categoryOverride", category=hidden)) == 1 and listed(hidden))
    stack.api("PUT", f"/categories/{hidden}/mutes/@me", {}, token=member)
    world.as_owner("PUT", f"/categories/{hidden}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.8)
    read = stack.api("GET", f"/communities/{world.community}?include=mutes", token=member)
    check("a mute of it made while shown is not read back once it is hidden again",
          all(m["category"] != hidden for m in read.get("included", {}).get("categoryMutes", [])), read)
    world.as_owner("DELETE", f"/categories/{hidden}/overrides/{world.everyone}")
    world.stream.gather(0.8)
    world.as_owner("PUT", f"/categories/{hidden}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.8)
    world.as_owner("DELETE", f"/categories/{hidden}")
    got = world.stream.gather(1.0)
    check("deleting it while hidden does not tell them of it", not of(got, "category", id=hidden))


def hidden_managers(world: World, check: Checks) -> None:
    say("managing channels and categories hidden from the manager")
    member = world.member["token"]
    world.give(world.role("Managers", ["manageChannels", "manageCategories"]))
    secret = world.channel("not-for-managers", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    world.stream.gather(0.8)
    unhide = {"allow": ["viewChannel"], "deny": []}
    check("Manage channels does not reach an override of a channel its holder may not view",
          world.stack.status("PUT", f"/channels/{secret}/overrides/{world.everyone}", unhide, member) == 404)
    check("nor clear one",
          world.stack.status("DELETE", f"/channels/{secret}/overrides/{world.everyone}", token=member) == 404)
    check("nor rename, move, or delete the channel",
          world.stack.status("PATCH", f"/channels/{secret}", {"name": "found"}, member) == 404
          and world.stack.status("PATCH", f"/channels/{secret}", {"parentCategory": None}, member) == 404
          and world.stack.status("DELETE", f"/channels/{secret}", token=member) == 404)
    check("which stays hidden from them", not world.member_sees(secret))
    hidden = world.as_owner("POST", f"/communities/{world.community}/categories", {"name": "Hidden", "sortIndex": 9})["id"]
    world.as_owner("PUT", f"/categories/{hidden}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    inside = world.channel("inside-hidden", category=hidden)
    world.stream.gather(0.8)
    check("Manage categories does not reach the overrides of a category that hides itself from its holder",
          world.stack.status("PUT", f"/categories/{hidden}/overrides/{world.everyone}", unhide, member) == 404
          and world.stack.status("DELETE", f"/categories/{hidden}/overrides/{world.everyone}", token=member) == 404)
    check("nor delete that category, which would move its channels into view",
          world.stack.status("DELETE", f"/categories/{hidden}", token=member) == 404)
    check("whose channels stay hidden from them", not world.member_sees(inside))
    open_channel = world.channel("for-managers")
    check("while a channel they may view is theirs to manage",
          world.stack.status("PATCH", f"/channels/{open_channel}", {"name": "managed"}, member) == 200)
    check("but not to file in a category hidden from them",
          world.stack.status("PATCH", f"/channels/{open_channel}", {"parentCategory": hidden}, member) == 404)
    check("nor is a channel made there",
          world.stack.status("POST", "/channels", {"name": "smuggled", "ty": "text", "community": world.community,
                                                   "sortIndex": 1, "parentCategory": hidden}, member) == 404)


def role_grants(world: World, check: Checks) -> None:
    say("giving a role whose permissions the giver lacks, in a community and the deployment")
    stack, member = world.stack, world.member
    world.give(world.role("Assigners", ["assignRoles"]))
    # Each role is made just above everyone's, so these two rank below Assigners.
    powerful = world.role("Powerful", ["manageChannels"])
    plain = world.role("Plain")
    world.stream.gather(0.5)
    mine = f"/communities/{world.community}/members/{member['id']}/roles"
    check("Assign roles does not give a role allowing what its holder lacks",
          stack.status("PUT", f"{mine}/{powerful}", token=member["token"]) == 403)
    check("but gives one allowing nothing more", stack.status("PUT", f"{mine}/{plain}", token=member["token"]) == 201)
    world.give(powerful)
    check("and takes one away by rank alone", stack.status("DELETE", f"{mine}/{powerful}", token=member["token"]) == 204)
    stack.command("admin", "grant", world.owner["name"])
    stack.command("admin", "allow", "moderateCommunities")
    mods = world.as_owner("POST", "/admin/roles", {"name": f"Mods{world.run}",
                                                   "permissions": ["moderateCommunities"]})["id"]
    world.as_owner("PUT", f"/admin/users/{member['id']}/roles/{mods}")
    deleters = world.role("Deleters", ["manageMessages"])
    check("moderating the deployment hands on none of its powers through a role",
          stack.status("PUT", f"{mine}/{deleters}", token=member["token"]) == 403)
    third = world.account("third")
    invite = world.as_owner("POST", f"/communities/{world.community}/invites", {})
    stack.api("PUT", f"/communities/{world.community}/members/@me",
              {"inviteCode": invite.get("code") or invite.get("id")}, third["token"])
    roles = world.as_owner("GET", f"/communities/{world.community}/roles")["data"]
    moderator = next(r["id"] for r in roles if r["name"] == "Moderator")
    world.as_owner("PUT", f"/communities/{world.community}/members/{third['id']}/roles/{moderator}")
    check("nor ranks its holder above roles for taking them away",
          stack.status("DELETE", f"/communities/{world.community}/members/{third['id']}/roles/{moderator}",
                       token=member["token"]) == 403)
    world.as_owner("DELETE", f"/admin/users/{member['id']}/roles/{mods}")
    world.as_owner("DELETE", f"/admin/roles/{mods}")
    stack.command("admin", "deny", "moderateCommunities")
    keepers = world.as_owner("POST", "/admin/roles", {"name": f"Keepers{world.run}",
                                                      "permissions": ["manageDeploymentRoles"]})["id"]
    settings = world.as_owner("POST", "/admin/roles", {"name": f"Settings{world.run}",
                                                       "permissions": ["manageDeploymentSettings"]})["id"]
    world.as_owner("PUT", f"/admin/users/{member['id']}/roles/{keepers}")
    theirs = f"/admin/users/{member['id']}/roles/{settings}"
    check("Manage deployment roles does not give a role allowing what its holder lacks",
          stack.status("PUT", theirs, token=member["token"]) == 403)
    world.as_owner("PUT", theirs)
    check("but takes one away by rank alone", stack.status("DELETE", theirs, token=member["token"]) == 204)
    world.as_owner("DELETE", f"/admin/roles/{settings}")
    world.as_owner("DELETE", f"/admin/roles/{keepers}")
    stack.command("admin", "revoke", world.owner["name"])


def poll_votes(world: World, check: Checks) -> None:
    say("a vote withdrawn after the poll's channel is hidden")
    stack, member = world.stack, world.member
    ballot = world.channel("ballot")
    poll = world.as_owner("POST", f"/channels/{ballot}/polls", {
        "question": "Which?", "options": [{"label": "this"}, {"label": "that"}], "multipleChoice": False,
        "allowWriteIns": False, "anonymous": False, "durationSeconds": 3600})["id"]
    vote = f"/polls/{poll}/votes/0/@me"
    check("the member votes", stack.status("PUT", vote, token=member["token"]) == 201)
    world.as_owner("PUT", f"/channels/{ballot}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    check("hidden from the poll's channel, they cannot withdraw their vote",
          stack.status("DELETE", vote, token=member["token"]) == 404)
    check("which still counts", world.as_owner("GET", f"/polls/{poll}")["data"]["results"][0]["count"] == 1)


def poll_write_ins(world: World, check: Checks) -> None:
    say("an answer written in takes posting in the poll's channel")
    stack, member = world.stack, world.member
    ballot = world.channel("write-ins")
    poll = world.as_owner("POST", f"/channels/{ballot}/polls", {
        "question": "Which?", "options": [{"label": "this"}, {"label": "that"}], "multipleChoice": False,
        "allowWriteIns": True, "anonymous": False, "durationSeconds": 3600})["id"]
    world.as_owner("PUT", f"/channels/{ballot}/overrides/{world.everyone}", {"allow": [], "deny": ["sendMessages"]})
    check("without Send messages, the member cannot write an answer in",
          stack.status("POST", f"/polls/{poll}/write-ins", {"label": "another"}, member["token"]) == 403)
    check("though they may still vote", stack.status("PUT", f"/polls/{poll}/votes/0/@me", token=member["token"]) == 201)
    world.as_owner("PUT", f"/channels/{ballot}/overrides/{world.everyone}", {"allow": [], "deny": []})
    check("given it back, they may",
          stack.status("POST", f"/polls/{poll}/write-ins", {"label": "another"}, member["token"]) == 201)


def deleted_parents(world: World, check: Checks) -> None:
    say("a thread whose channel is deleted")
    stack, member = world.stack, world.member["token"]
    doomed = world.channel("doomed")
    starter = world.post(doomed, "start a thread here")
    thread = stack.api("PUT", f"/messages/{starter}/thread", token=member)["id"]
    reply = stack.api("POST", f"/channels/{thread}/messages", {"content": "a reply", "attachments": []}, member)["id"]
    world.as_owner("DELETE", f"/channels/{doomed}")
    world.stream.gather(0.8)
    check("goes with it: the thread is not found",
          stack.status("GET", f"/channels/{thread}", token=member) == 404
          and stack.status("GET", f"/channels/{thread}/messages", token=member) == 404)
    check("nor is a reply in it", stack.status("GET", f"/messages/{reply}", token=member) == 404)
    check("and nobody posts in it",
          stack.status("POST", f"/channels/{thread}/messages", {"content": "still here?", "attachments": []},
                       member) == 404)


def first_replies(world: World, check: Checks) -> None:
    say("a thread made by its first reply")
    stack, member = world.stack, world.member["token"]
    talk = world.channel("first-replies")
    starter = world.post(talk, "start a thread by replying")

    def reply(content: str, echo: bool = False) -> int:
        return stack.status("POST", f"/messages/{starter}/thread/messages",
                            {"content": content, "attachments": [], "echoToParent": echo}, member)

    def thread_of(message: str) -> str | None:
        return world.as_owner("GET", f"/messages/{message}")["data"]["thread"]

    def thread_of_starter() -> str | None:
        return thread_of(starter)

    world.as_owner("PUT", f"/channels/{talk}/overrides/{world.everyone}", {"allow": [], "deny": ["startThreads"]})
    world.stream.gather(0.8)
    check("without Start threads, the first reply is refused and makes no thread",
          reply("refused") == 403 and thread_of_starter() is None)
    world.as_owner("PUT", f"/channels/{talk}/overrides/{world.everyone}", {"allow": [], "deny": ["sendInThreads"]})
    world.stream.gather(0.8)
    check("nor without Send in threads", reply("refused") == 403 and thread_of_starter() is None)
    world.as_owner("PUT", f"/channels/{talk}/overrides/{world.everyone}", {"allow": [], "deny": ["sendMessages"]})
    world.stream.gather(0.8)
    check("nor echoed to a channel they may not send in",
          reply("refused", echo=True) == 403 and thread_of_starter() is None)
    world.as_owner("DELETE", f"/channels/{talk}/overrides/{world.everyone}")
    world.stream.gather(0.8)
    posted = stack.api("POST", f"/messages/{starter}/thread/messages",
                       {"content": "the first reply", "attachments": []}, member)
    thread = posted["channelId"]
    got = world.stream.gather(1.0)
    made = [e for e in got if e.get("serverEvent") in ("channel", "message") and e.get("type") == "create"]
    check("given them, the reply makes its thread, heard as the thread and then the reply",
          thread_of_starter() == thread
          and [(e["serverEvent"], e["id"]) for e in made] == [("channel", thread), ("message", posted["id"])], got)
    again = stack.api("POST", f"/messages/{starter}/thread/messages",
                      {"content": "a second reply", "attachments": []}, member)
    check("a later reply goes to the same thread",
          again["channelId"] == thread and stack.api("GET", f"/channels/{thread}", token=member)["replyCount"] == 2)
    world.as_owner("PUT", f"/channels/{talk}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.8)
    other = world.post(talk, "out of sight")
    check("a message the member may not see starts no thread for them",
          stack.status("POST", f"/messages/{other}/thread/messages",
                       {"content": "hidden", "attachments": []}, member) == 404
          and thread_of(other) is None)
    world.as_owner("DELETE", f"/channels/{talk}/overrides/{world.everyone}")
    world.stream.gather(0.8)


def thread_echoes(world: World, check: Checks) -> None:
    say("a thread reply echoed to its channel after it was posted")
    member = world.member["token"]
    talk = world.channel("talk")
    starter = world.post(talk, "start a thread here")
    thread = world.stack.api("PUT", f"/messages/{starter}/thread", token=member)["id"]
    reply = world.stack.api("POST", f"/channels/{thread}/messages", {"content": "a reply", "attachments": []},
                            member)["id"]
    world.stream.gather(0.8)
    check("someone other than the reply's author cannot echo it",
          world.stack.status("PUT", f"/messages/{reply}/echo", token=world.owner["token"]) == 403)
    world.as_owner("PUT", f"/channels/{talk}/overrides/{world.everyone}", {"allow": [], "deny": ["sendMessages"]})
    world.stream.gather(0.8)
    check("nor can its author while they may not send messages in the channel",
          world.stack.status("PUT", f"/messages/{reply}/echo", token=member) == 403)
    world.as_owner("DELETE", f"/channels/{talk}/overrides/{world.everyone}")
    world.stream.gather(0.8)
    echo = world.stack.api("PUT", f"/messages/{reply}/echo", token=member)
    got = world.stream.gather(1.0)
    check("once they may, the echo is made in the channel",
          echo.get("kind") == "threadEcho" and echo.get("echoOf") == reply and echo.get("channelId") == talk)
    check("and its creation and the reply's new echo reach the stream",
          bool(of(got, "message", id=echo["id"], type="create"))
          and bool(of(got, "message", id=reply, type="update", echo=echo["id"])), got)
    check("echoing it again answers the same echo",
          world.stack.api("PUT", f"/messages/{reply}/echo", token=member).get("id") == echo["id"])
    world.as_owner("DELETE", f"/messages/{echo['id']}")
    got = world.stream.gather(1.0)
    check("a moderator deleting the echo alone frees the reply, announced",
          bool(of(got, "message", id=echo["id"], type="delete"))
          and bool(of(got, "message", id=reply, type="update", echo=None))
          and world.stack.api("GET", f"/messages/{reply}", token=member)["data"].get("echo") is None, got)
    again = world.stack.api("PUT", f"/messages/{reply}/echo", token=member)
    check("after which its author may echo it again", again.get("id") not in (None, echo["id"]))
    world.stream.gather(0.8)
    world.as_owner("DELETE", f"/messages/{reply}")
    got = world.stream.gather(1.0)
    check("deleting the reply takes its echo with it",
          bool(of(got, "message", id=again["id"], type="delete"))
          and world.stack.status("GET", f"/messages/{again['id']}", token=member) == 404)

def replies(world: World, check: Checks) -> None:
    say("replies to messages: where they may point, whom they tag, and what is left of a deleted original")
    stack, member = world.stack, world.member["token"]
    talk = world.channel("replies")
    hidden = world.channel("hidden-replies", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    original = world.post(talk, "a question")
    secret = world.post(hidden, "out of sight")
    world.stream.gather(0.8)

    def reply(to: str, content: str = "an answer", **more) -> tuple[int, dict]:
        status, body = stack.request("POST", f"/channels/{talk}/messages",
                                     {"content": content, "attachments": [], "replyTo": to, **more}, member)
        return status, json.loads(body) if body else {}

    status, tagged = reply(original)
    got = world.stream.gather(1.0)
    check("a reply names what it answers and tags its author",
          status == 201 and tagged.get("replyTo") == original
          and tagged["mentions"]["users"] == [world.owner["id"]], tagged)
    check("and its creation carries the reply to the stream",
          bool(of(got, "message", id=tagged.get("id"), type="create", replyTo=original)), got)
    status, quiet = reply(original, tagReplied=False)
    check("a reply told not to tag tags no one", status == 201 and quiet["mentions"]["users"] == [], quiet)
    edited = stack.api("PATCH", f"/messages/{tagged['id']}", {"content": "an edited answer"}, member)
    check("an edit that tags afresh still tags the original's author",
          edited["mentions"]["users"] == [world.owner["id"]], edited)
    world.as_owner("PUT", f"/channels/{talk}/overrides/{world.everyone}", {"allow": [], "deny": ["mentionMembers"]})
    world.stream.gather(0.8)
    status, untagged = reply(original)
    check("without Mention members, a reply tags no one", status == 201 and untagged["mentions"]["users"] == [],
          untagged)
    world.as_owner("PUT", f"/channels/{talk}/overrides/{world.everyone}", {"allow": [], "deny": ["sendMessages"]})
    world.stream.gather(0.8)
    check("without Send messages, no reply is posted", reply(original)[0] == 403)
    world.as_owner("DELETE", f"/channels/{talk}/overrides/{world.everyone}")
    world.stream.gather(0.8)
    elsewhere, unknown = reply(secret), reply(str(uuid.uuid4()))
    check("a reply to a message of a channel the member cannot see is refused as one to no message is",
          elsewhere[0] == 400 and unknown[0] == 400
          and elsewhere[1].get("code") == unknown[1].get("code")
          and elsewhere[1].get("detail") == unknown[1].get("detail"), (elsewhere, unknown))
    world.as_owner("DELETE", f"/messages/{original}")
    world.stream.gather(0.8)
    read = stack.api("GET", f"/messages/{quiet['id']}?include=linked", token=member)
    included = read.get("included", {})
    check("once the original is deleted, a reply's read says so and shows nothing of it",
          read["data"].get("replyTo") == original
          and included.get("linkedMessages") == [{"id": original, "state": "deleted", "community": None}]
          and all(m["id"] != original for m in included.get("messages", [])), included)
    check("and nobody replies to it any more", reply(original)[0] == 400)
    world.as_owner("PUT", f"/channels/{talk}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.8)
    check("a member shut out of the channel reads none of its replies",
          stack.status("GET", f"/messages/{quiet['id']}?include=linked", token=member) == 404)
    world.as_owner("DELETE", f"/channels/{talk}/overrides/{world.everyone}")
    world.stream.gather(0.8)


def join(stack: Deployment, token: str) -> WebSocket:
    """Joins a call on `stack`'s voice server with a join token."""
    socket = WebSocket(stack.voice_socket)
    socket.send({"type": "identify", "token": token})
    return socket


def frame_of(socket: WebSocket, kind: str, seconds: float = 5) -> dict | None:
    """The next frame of `kind` the voice server sends within `seconds`."""
    deadline = time.monotonic() + seconds
    while (left := deadline - time.monotonic()) > 0:
        frame = socket.receive(left)
        if frame is None and socket.closed is not None:
            return None
        if frame is not None and frame.get("type") == kind:
            return frame
    return None


def in_call(world: World) -> bool:
    """Whether the community's record of its calls shows the member in one."""
    read = world.stack.api("GET", f"/communities/{world.community}?include=voice", token=world.owner["token"])
    return any(p["user"] == world.member["id"] for p in read.get("included", {}).get("voiceParticipants", []))


def calls(world: World, check: Checks) -> None:
    say("a call in progress as what the member may do there changes")
    stack = world.stack
    room = world.channel("call", ty="voice")
    world.stream.gather(0.5)

    def offer() -> dict:
        return stack.api("POST", f"/channels/{room}/voice/join", {}, world.member["token"])

    # The voice server is offered once it has reported in.
    wait_for("a voice server offer",
             lambda: stack.status("POST", f"/channels/{room}/voice/join", {}, world.member["token"]) == 200, 90)

    first = offer()
    server = first["candidates"][0]["id"]
    stranger = stack.api("POST", f"/voice-servers/{server}/failures", None, world.owner["token"])
    check("a failure report from someone no offer sent to the voice server counts for nothing",
          stranger.get("counted") is False and stranger.get("failures") == 0, stranger)
    offered = stack.api("POST", f"/voice-servers/{server}/failures", None, world.member["token"])
    check("one from someone an offer sent there counts", offered.get("counted") is True, offered)
    call = join(stack, first["token"])
    check("the member joins the call", frame_of(call, "ready") is not None)
    # Replayed at once, while the token is far from expiring, so that having been used is the
    # only thing wrong with it.
    replay = join(stack, first["token"])
    refused = frame_of(replay, "error")
    check("the token they joined with admits no second connection",
          refused is not None and refused.get("fatal") is True, refused)
    replay.close()
    wait_for("the call's record to show the member", lambda: in_call(world), 30)
    # The join is noted just after its record is made; the failure reports are limited, so wait
    # once rather than asking over and over.
    time.sleep(1)
    joined = stack.api("POST", f"/voice-servers/{server}/failures", None, world.member["token"])
    check("a failure report from someone who joined a call there counts for nothing",
          joined.get("counted") is False, joined)
    stack.api("PATCH", f"/channels/{room}/voice/participants/{world.member['id']}", {"muted": True},
              world.owner["token"], expect=(202,))
    muted = frame_of(call, "participantState")
    check("a moderator's mute reaches the call", muted is not None and muted["muted"] is True, muted)
    call.send({"type": "setState", "muted": False, "deafened": False})
    still = frame_of(call, "participantState")
    check("and the member cannot unmute themself", still is not None and still["muted"] is True, still)
    stack.api("PATCH", f"/channels/{room}/voice/participants/{world.member['id']}", {"muted": False},
              world.owner["token"], expect=(202,))
    lifted = frame_of(call, "participantState")
    check("until the moderator unmutes them", lifted is not None and lifted["muted"] is False, lifted)
    # A moderator's mute is the community's: it outlasts the call until a moderator lifts it.
    stack.api("PATCH", f"/channels/{room}/voice/participants/{world.member['id']}", {"muted": True},
              world.owner["token"], expect=(202,))
    frame_of(call, "participantState")
    call.close()
    wait_for("the member's leaving to be recorded", lambda: not in_call(world), 30)
    muted_offer = offer()
    check("the next join offer says the mute stands", muted_offer.get("serverMuted") is True, muted_offer)
    call = join(stack, muted_offer["token"])
    check("the member joins again", frame_of(call, "ready") is not None)

    def recorded_muted() -> bool:
        read = stack.api("GET", f"/communities/{world.community}?include=voice", token=world.owner["token"])
        return any(p["user"] == world.member["id"] and p["muted"]
                   for p in read.get("included", {}).get("voiceParticipants", []))

    check("and is recorded muted from the start", soon(recorded_muted, 15))
    mutes = f"/communities/{world.community}/voice-mutes"
    check("the community's mutes are not the member's to list",
          stack.status("GET", mutes, token=world.member["token"]) == 403)
    listed = stack.api("GET", mutes, token=world.owner["token"])["data"]
    check("its call moderators see the member among them",
          any(mute["user"] == world.member["id"] for mute in listed), listed)
    check("a member cannot lift their own mute",
          stack.status("DELETE", f"{mutes}/{world.member['id']}", token=world.member["token"]) == 403)
    stack.api("DELETE", f"{mutes}/{world.member['id']}", token=world.owner["token"], expect=(204,))
    lifted = frame_of(call, "participantState", 10)
    check("lifting it from the community's list reaches the call",
          lifted is not None and lifted["muted"] is False, lifted)
    # A hold, as a phone puts the call on, is the member's own state beside their mute: the call
    # is told, a client open throughout hears it, and a fresh read agrees, both ways.
    watching = stack.events(world.owner["token"])

    def recorded_held() -> bool | None:
        read = stack.api("GET", f"/communities/{world.community}?include=voice", token=world.owner["token"])
        return next((p.get("held") for p in read.get("included", {}).get("voiceParticipants", [])
                     if p["user"] == world.member["id"]), None)

    for held in (True, False):
        call.send({"type": "setState", "muted": True, "deafened": False, "held": held})
        state = frame_of(call, "participantState")
        check(f"{'holding' if held else 'ending the hold'} reaches the call, the member's mute beside it",
              state is not None and state.get("held") is held and state["muted"] is True, state)
        seen: list[dict] = []
        heard = soon(lambda: bool(seen.extend(watching.gather(0.2)) or any(
            e.get("serverEvent") == "voiceParticipant" and e.get("type") == "update"
            and e.get("user") == world.member["id"] and e.get("held") is held for e in seen)), 15)
        check("a client open throughout is told", heard, seen)
        # The event is published before its transaction commits, so a read made as it is heard
        # may still see the state before it; the read agrees once the commit lands.
        check("as a fresh read says", soon(lambda: recorded_held() is held, 5), recorded_held())
    watching.close()
    callers = world.role("Call moderators", ["manageCalls"])
    world.give(callers)
    owner_seat = f"/channels/{room}/voice/participants/{world.owner['id']}"
    check("Manage calls does not let a member mute the owner",
          stack.status("PATCH", owner_seat, {"muted": True}, token=world.member["token"]) == 403)
    check("nor remove the owner from a call",
          stack.status("DELETE", owner_seat, token=world.member["token"]) == 403)
    world.as_owner("DELETE", f"/roles/{callers}")
    world.as_owner("PUT", f"/channels/{room}/overrides/{world.everyone}", {"allow": [], "deny": ["speak"]})
    changed = frame_of(call, "grantsChanged")
    check("taking Speak away reaches the call at once", changed is not None and not changed["grants"]["speak"], changed)
    world.as_owner("PUT", f"/channels/{room}/overrides/{world.everyone}", {"allow": [], "deny": ["joinVoice"]})
    kicked = frame_of(call, "kicked")
    check("taking Join voice away removes them, saying why",
          kicked is not None and kicked.get("reason") == "accessLost", kicked)
    check("and closes their socket, so it can act in the call no more",
          soon(lambda: call.receive(0.2) is None and call.closed is not None, 10), call.closed)
    call.close()
    # A token issued before a change is brought in line once its join is recorded.
    world.as_owner("DELETE", f"/channels/{room}/overrides/{world.everyone}")
    early = offer()
    world.as_owner("PUT", f"/channels/{room}/overrides/{world.everyone}", {"allow": [], "deny": ["speak"]})
    late = join(stack, early["token"])
    check("a join on a token from before the change succeeds", frame_of(late, "ready") is not None)
    changed = frame_of(late, "grantsChanged", 15)
    check("and is then told it may not speak", changed is not None and not changed["grants"]["speak"], changed)
    world.as_owner("DELETE", f"/channels/{room}/overrides/{world.everyone}")
    frame_of(late, "grantsChanged", 5)
    # A sign-in ending takes the participant that joined on its token out of the call.
    late.close()
    second = world.sign_in(world.member["name"])
    stale = stack.api("POST", f"/channels/{room}/voice/join", {}, second["token"])
    elsewhere = join(stack, stack.api("POST", f"/channels/{room}/voice/join", {}, second["token"])["token"])
    check("another sign-in of the member joins the call", frame_of(elsewhere, "ready") is not None)
    stack.api("POST", "/auth/logout", {"refreshToken": second["refresh"]}, second["token"])
    kicked = frame_of(elsewhere, "kicked", 10)
    check("signing out takes that sign-in out of the call, saying why",
          kicked is not None and kicked.get("reason") == "signedOut", kicked)
    elsewhere.close()
    after = join(stack, stale["token"])
    check("a token issued to the sign-in before it ended still joins", frame_of(after, "ready") is not None)
    kicked = frame_of(after, "kicked", 15)
    check("but is taken out once its join is recorded",
          kicked is not None and kicked.get("reason") == "signedOut", kicked)
    after.close()
    late = join(stack, offer()["token"])
    check("the member's own sign-in joins again", frame_of(late, "ready") is not None)
    world.as_owner("PUT", f"/communities/{world.community}/bans/{world.member['id']}", {})
    kicked = frame_of(late, "kicked", 10)
    check("a ban from the community removes them from its calls",
          kicked is not None and kicked.get("reason") == "accessLost", kicked)
    late.close()
    world.as_owner("DELETE", f"/communities/{world.community}/bans/{world.member['id']}")


def lost_voice_servers(world: World, check: Checks) -> None:
    say("a call whose voice server stops, named unreachable by one of its people")
    stack = world.stack
    if not isinstance(stack, deployments.Stack):
        # aspen-ul's voice server is within it, so it cannot stop while the API answers.
        say("skipped: the voice server cannot stop on its own in aspen-ul")
        return
    room = world.channel("lost", ty="voice")
    wait_for("a voice server offer",
             lambda: stack.status("POST", f"/channels/{room}/voice/join", {}, world.member["token"]) == 200, 90)
    offered = stack.api("POST", f"/channels/{room}/voice/join", {}, world.member["token"])
    server = offered["candidates"][0]["id"]
    call = join(stack, offered["token"])
    check("the member joins a call", frame_of(call, "ready") is not None)

    def recorded() -> list[dict]:
        read = stack.api("GET", f"/communities/{world.community}?include=voice", token=world.owner["token"])
        return [s for s in read.get("included", {}).get("voiceSessions", []) if s["channel"] == room]

    wait_for("the call to be recorded", lambda: bool(recorded()), 30)
    session = recorded()[0]["id"]
    check("an offer the member reads carries how long to wait out a server that answers",
          isinstance(offered.get("offerSilenceSeconds"), int), offered)
    world.stream.gather(0.5)
    named = stack.api("POST", f"/channels/{room}/voice/join?unreachable={server}", {}, world.member["token"])
    got = world.stream.gather(2.0)
    check("naming a voice server that answers its probes ends nothing",
          named.get("session", {}).get("id") == session and not of(got, "voiceSessionEnded")
          and [s["id"] for s in recorded()] == [session], (named, got))
    # Killed, so it says nothing of its calls as it goes, as a machine that fails does not.
    for process, log in stack.processes:
        if log.name.startswith("voice") and process.poll() is None:
            process.kill()
            process.wait(timeout=30)
    call.close()
    check("a server killed ends nothing of itself", not of(world.stream.gather(2.0), "voiceSessionEnded"))
    named = stack.status("POST", f"/channels/{room}/voice/join?unreachable={server}", {}, world.member["token"])
    got = world.stream.gather(2.0)
    check("naming one that does not answer ends its call as lost, for the open stream",
          bool(of(got, "voiceSessionEnded", id=session, reason="serverLost"))
          and bool(of(got, "voiceSession", type="delete", id=session)), (named, got))
    check("announcing none of its people one by one", not of(got, "voiceParticipant"), got)
    check("and a fresh read finds no call", recorded() == [])
    check("nor is the server offered any more",
          stack.status("POST", f"/channels/{room}/voice/join", {}, world.member["token"]) != 200)
    restarted = stack._spawn([str(stack.bins / "voice_server")], "voice-again.log")
    stack._wait_serving("the voice server", f"http://127.0.0.1:{stack.ports.voice}/health", restarted, 60)
    wait_for("the voice server to be offered again once it reports",
             lambda: stack.status("POST", f"/channels/{room}/voice/join", {}, world.member["token"]) == 200, 60)
    check("it is offered again once it reports",
          stack.api("POST", f"/channels/{room}/voice/join", {}, world.member["token"])["candidates"][0]["id"] == server)


def attachments(world: World, check: Checks) -> None:
    say("an attachment, before it is sent and after")
    stack = world.stack
    handle = world.as_owner("POST", "/attachments", {"fileName": "notes.txt", "mimeType": "text/plain",
                                                     "byteSize": len(b"secret notes")})
    put = urllib.request.Request(handle["uploadUrl"], data=b"secret notes", method="PUT",
                                 headers={"content-type": "text/plain"})
    urllib.request.urlopen(put, timeout=15).close()
    confirmed = world.as_owner("POST", f"/attachments/{handle['id']}/confirm")
    path = f"/attachments/{handle['id']}"
    again = urllib.request.Request(handle["uploadUrl"], data=b"swapped note", method="PUT",
                                   headers={"content-type": "text/plain"})
    urllib.request.urlopen(again, timeout=15).close()
    with urllib.request.urlopen(confirmed["downloadUrl"], timeout=15) as read:
        check("its upload link, used again once it is confirmed, changes nothing anyone reads",
              read.read() == b"secret notes")
    check("its uploader reads it", stack.status("GET", path, token=world.owner["token"]) == 200)
    check("nobody else reads it before it is sent", stack.status("GET", path, token=world.member["token"]) == 404)
    check("nor deletes it", stack.status("DELETE", path, token=world.member["token"]) == 404)
    check("nor describes it",
          stack.status("PATCH", path, {"description": "theirs"}, world.member["token"]) == 404)
    check("its uploader describes it",
          stack.status("PATCH", path, {"description": "my notes"}, world.owner["token"]) == 200)
    general = world.channel("pictures")
    posting = {"content": "mine now", "attachments": [handle["id"]]}
    check("nor sends it as their own",
          stack.status("POST", f"/channels/{general}/messages", posting, world.member["token"]) == 400)
    world.as_owner("POST", f"/channels/{general}/messages", {"content": "notes", "attachments": [handle["id"]]})
    check("once sent, whoever may view the channel reads it",
          stack.status("GET", path, token=world.member["token"]) == 200)
    check("and its description stays as it was sent",
          stack.status("PATCH", path, {"description": "changed"}, world.owner["token"]) == 404)
    world.as_owner("PUT", f"/channels/{general}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    check("and nobody once they may not", stack.status("GET", path, token=world.member["token"]) == 404)


def uploads(world: World, check: Checks) -> None:
    say("uploads: their size, and what a browser opening one may run")
    stack = world.stack
    page = b"<html><script>alert(document.domain)</script></html>"
    handle = world.as_owner("POST", "/attachments",
                            {"fileName": "page.html", "mimeType": "text/html", "byteSize": len(page)})
    check("a page is uploaded as a file to save", handle.get("contentType") == "application/octet-stream", handle)

    def put(data: bytes, content_type: str) -> int:
        request = urllib.request.Request(handle["uploadUrl"], data=data, method="PUT",
                                         headers={"content-type": content_type})
        try:
            with urllib.request.urlopen(request, timeout=15) as response:
                return response.status
        except urllib.error.HTTPError as error:
            return error.code
    check("storage refuses it sent as a page", put(page, "text/html") == 403)
    check("or longer than declared", put(page + b" ", "application/octet-stream") == 403)
    check("and takes it as declared", put(page, "application/octet-stream") == 200)
    confirmed = world.as_owner("POST", f"/attachments/{handle['id']}/confirm")
    check("its record keeps the type its sender gave", confirmed["mimeType"] == "text/html")
    with urllib.request.urlopen(confirmed["downloadUrl"], timeout=15) as read:
        check("and it is served as a file, not a page",
              read.headers.get_content_type() == "application/octet-stream")
    check("a type that would read as a page too is refused",
          stack.status("POST", "/attachments", {"fileName": "a.txt", "mimeType": "text/plain;x=,text/html",
                                                "byteSize": 1}, world.owner["token"]) == 400)
    text = world.as_owner("POST", "/attachments", {"fileName": "a.txt", "byteSize": 1,
                                                   "mimeType": "text/plain; charset=utf-8; name=a.html"})
    check("and plain text is sent as plain text alone",
          text.get("contentType") == "text/plain; charset=utf-8", text)
    check("a file over the deployment's limit is refused before it is sent",
          stack.status("POST", "/attachments", {"fileName": "huge.bin", "mimeType": "application/zip",
                                                "byteSize": 1 << 40}, world.owner["token"]) == 400)
    check("as is an icon over 8 MiB",
          stack.status("POST", "/icons", {"mimeType": "image/png", "byteSize": 9 << 20},
                       world.owner["token"]) == 400)


def picture(width: int = 1600, height: int = 1200) -> bytes:
    """A PNG with detail everywhere, as a photo has, large enough that its preview is kept."""
    rows = b"".join(
        b"\x00" + bytes(((x * 7 + y * 3) & 0xFF, (x ^ y) & 0xFF, (x * y >> 4) & 0xFF)[i % 3]
                         for x in range(width) for i in range(3))
        for y in range(height))

    def chunk(kind: bytes, data: bytes) -> bytes:
        return (struct.pack(">I", len(data)) + kind + data
                + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF))
    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows, 6))
            + chunk(b"IEND", b""))


def webp_size(webp: bytes) -> tuple[int, int] | None:
    """The width and height a lossy or lossless WebP's first chunk gives."""
    kind = webp[12:16]
    if kind == b"VP8 " and webp[23:26] == b"\x9d\x01\x2a":
        width, height = struct.unpack("<HH", webp[26:30])
        return width & 0x3FFF, height & 0x3FFF
    if kind == b"VP8L" and webp[20] == 0x2F:
        bits = int.from_bytes(webp[21:25], "little")
        return (bits & 0x3FFF) + 1, ((bits >> 14) & 0x3FFF) + 1
    if kind == b"VP8X":
        return int.from_bytes(webp[24:27], "little") + 1, int.from_bytes(webp[27:30], "little") + 1
    return None


def upload_picture(world: World, token: str, png: bytes) -> str:
    handle = world.stack.api("POST", "/attachments",
                             {"fileName": "photo.png", "mimeType": "image/png", "byteSize": len(png)}, token)
    put = urllib.request.Request(handle["uploadUrl"], data=png, method="PUT", headers={"content-type": "image/png"})
    urllib.request.urlopen(put, timeout=15).close()
    world.stack.api("POST", f"/attachments/{handle['id']}/confirm", token=token)
    return handle["id"]


def previews(world: World, check: Checks) -> None:
    say("previews of pictures, and messages held for them")
    stack = world.stack
    png = picture()
    secret = world.channel("secret previews",
                           overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    hidden = upload_picture(world, world.owner["token"], png)
    world.as_owner("POST", f"/channels/{secret}/messages", {"content": "hidden", "attachments": [hidden]})
    made = soon(lambda: "preview" in stack.api("GET", f"/attachments/{hidden}", token=world.owner["token"]), 30)
    check("a preview is made of a picture sent", made)
    got = world.stream.gather(1.0)
    check("its event does not reach a member who may not view the channel",
          not of(got, "attachmentPreviewed", attachment=hidden), [e["serverEvent"] for e in got])
    check("nor may they read it", stack.status("GET", f"/attachments/{hidden}", token=world.member["token"]) == 404)

    shared = world.channel("shared previews")
    world.stream.gather(0.5)
    mine = upload_picture(world, world.owner["token"], png)
    status, _ = stack.request("POST", f"/channels/{shared}/messages",
                              {"content": "held", "attachments": [mine], "mayHold": True}, world.owner["token"])
    check("a message sent while its picture's preview is made is held", status == 202, status)
    first = []
    soon(lambda: bool(first.extend(world.stream.gather(0.2)) or of(first, "message", content="held")), 30)
    check("nobody else hears of it until it is posted",
          not of(first, "heldMessagePosted") and not of(first, "heldMessageFailed"),
          [e["serverEvent"] for e in first])
    check("and then they hear of it, with its preview on the attachment",
          bool(of(first, "message", content="held"))
          and "preview" in stack.api("GET", f"/attachments/{mine}", token=world.member["token"]))

    starter = world.post(shared, "a thread whose first reply waits")
    waiting = upload_picture(world, world.owner["token"], png)
    status, body = stack.request("POST", f"/messages/{starter}/thread/messages",
                                 {"content": "held first reply", "attachments": [waiting], "mayHold": True},
                                 world.owner["token"])
    thread = json.loads(body).get("channelId") if status == 202 else None
    starter_thread = stack.api("GET", f"/messages/{starter}", token=world.member["token"])["data"]["thread"]
    check("a first reply held for its preview makes its thread, and waits in it",
          status == 202 and thread is not None and starter_thread == thread, (status, body))
    replies = []
    soon(lambda: bool(replies.extend(world.stream.gather(0.2))
                      or of(replies, "message", content="held first reply")), 30)
    check("and is posted there once the preview is made",
          bool(of(replies, "message", content="held first reply", channelId=thread)),
          [e["serverEvent"] for e in replies])

    theirs = upload_picture(world, world.member["token"], png)
    status, body = stack.request("POST", f"/channels/{shared}/messages",
                                 {"content": "not allowed", "attachments": [theirs], "mayHold": True},
                                 world.member["token"])
    held = json.loads(body) if status == 202 else {}
    check("the member's own is held too", status == 202, status)
    # A first reply held, which makes its thread; and a reply held in a thread that has one.
    lone_starter = world.post(shared, "a thread only a held reply is in")
    status, body = stack.request("POST", f"/messages/{lone_starter}/thread/messages",
                                 {"content": "lone reply", "attachments": [upload_picture(world, world.member["token"], png)],
                                  "mayHold": True}, world.member["token"])
    lone_thread = json.loads(body).get("channelId") if status == 202 else None
    kept_starter = world.post(shared, "a thread with a reply in it")
    kept_thread = world.as_owner("POST", f"/messages/{kept_starter}/thread/messages",
                                 {"content": "posted reply", "attachments": []})["channelId"]
    status, body = stack.request("POST", f"/channels/{kept_thread}/messages",
                                 {"content": "second reply", "attachments": [upload_picture(world, world.member["token"], png)],
                                  "mayHold": True}, world.member["token"])
    kept_held = json.loads(body) if status == 202 else {}
    check("held first replies make their threads", lone_thread is not None and kept_held != {}, body)
    world.as_owner("PUT", f"/channels/{shared}/overrides/{world.everyone}",
                   {"allow": [], "deny": ["sendMessages", "sendInThreads"]})
    owner_stream = stack.events(world.owner["token"])
    seen = []
    dropped = soon(lambda: bool(seen.extend(world.stream.gather(0.2))
                                or (of(seen, "heldMessageFailed", held=held.get("id"))
                                    and len(of(seen, "heldMessageFailed")) >= 3)), 30)
    check("losing the right to post drops it, and its author is told why",
          dropped and bool(of(seen, "heldMessageFailed", held=held.get("id"))[0].get("detail")),
          [e["serverEvent"] for e in seen])
    check("a dropped first reply takes the thread it made, and every client hears so",
          bool(of(seen, "channel", type="delete", id=lone_thread))
          and bool(of(seen, "message", type="update", id=lone_starter, thread=None))
          and stack.status("GET", f"/channels/{lone_thread}", token=world.owner["token"]) == 404
          and world.as_owner("GET", f"/messages/{lone_starter}")["data"]["thread"] is None,
          [(e["serverEvent"], e.get("type")) for e in seen])
    check("a dropped reply leaves a thread that has another",
          not of(seen, "channel", type="delete", id=kept_thread)
          and stack.status("GET", f"/channels/{kept_thread}", token=world.owner["token"]) == 200)
    check("and nobody else ever sees it", not of(owner_stream.gather(1.0), "message", content="not allowed"))
    owner_stream.close()
    check("nor is it in the channel",
          all(m["content"] != "not allowed" for m in
              stack.api("GET", f"/channels/{shared}/messages", token=world.owner["token"])["data"]))


def upload_icon(world: World, token: str, png: bytes) -> str:
    handle = world.stack.api("POST", "/icons", {"mimeType": "image/png", "byteSize": len(png)}, token)
    put = urllib.request.Request(handle["uploadUrl"], data=png, method="PUT", headers={"content-type": "image/png"})
    urllib.request.urlopen(put, timeout=15).close()
    world.stack.api("POST", f"/icons/{handle['id']}/confirm", token=token)
    return handle["id"]


def icons(world: World, check: Checks) -> None:
    say("icons: only pictures, and only the uploader's to give")
    stack = world.stack
    png = picture(16, 16)
    check("an icon that is not a picture every browser shows safely is refused",
          stack.status("POST", "/icons", {"mimeType": "image/svg+xml", "byteSize": 1}, world.owner["token"]) == 400
          and stack.status("POST", "/icons", {"mimeType": "text/html", "byteSize": 1}, world.owner["token"]) == 400)
    check("an upload whose size is not given is refused",
          stack.status("POST", "/icons", {"mimeType": "image/png"}, world.owner["token"]) == 400
          and stack.status("POST", "/attachments", {"fileName": "a.png", "mimeType": "image/png"},
                           world.owner["token"]) == 400)
    handle = world.as_owner("POST", "/icons", {"mimeType": "image/png", "byteSize": len(png)})
    put = urllib.request.Request(handle["uploadUrl"], data=png, method="PUT", headers={"content-type": "image/png"})
    urllib.request.urlopen(put, timeout=15).close()
    check("nobody else confirms another's upload",
          stack.status("POST", f"/icons/{handle['id']}/confirm", token=world.member["token"]) == 404)
    world.as_owner("POST", f"/icons/{handle['id']}/confirm")
    icon = handle["id"]
    check("nor gives it to their own profile",
          stack.status("PATCH", "/users/@me", {"icon": icon}, world.member["token"]) == 400)
    check("nor to a community they make",
          stack.status("POST", "/communities", {"name": "Not mine", "icon": icon}, world.member["token"]) == 400)
    manager = world.role("icon managers", ["manageCommunity"])
    world.give(manager)
    check("nor, managing the community, to it",
          stack.status("PATCH", f"/communities/{world.community}", {"icon": icon}, world.member["token"]) == 400)
    world.as_owner("PATCH", f"/communities/{world.community}", {"icon": icon})
    check("though a manager may keep the icon another gave it",
          stack.status("PATCH", f"/communities/{world.community}", {"icon": icon, "name": "Kept"},
                       world.member["token"]) == 200)
    check("its uploader gives it to their own profile",
          stack.status("PATCH", "/users/@me", {"icon": icon}, world.owner["token"]) == 200)
    own = upload_icon(world, world.member["token"], png)
    check("and a manager their own upload to the community",
          stack.status("PATCH", f"/communities/{world.community}", {"icon": own}, world.member["token"]) == 200)
    stored_as = stack.api("GET", f"/icons/{icon}", token=world.owner["token"])["mimeType"]
    with urllib.request.urlopen(f"{stack.base}/api/v1/federation/icons/{icon}", timeout=15) as avatar:
        check("an avatar served from the web client's origin can run nothing there",
              avatar.headers.get("x-content-type-options") == "nosniff"
              and "sandbox" in (avatar.headers.get("content-security-policy") or "")
              and avatar.headers.get("content-type") == stored_as)
    large = picture(1600, 1200)
    fitted = upload_icon(world, world.owner["token"], large)
    record = stack.api("GET", f"/icons/{fitted}", token=world.owner["token"])
    with urllib.request.urlopen(record["downloadUrl"], timeout=15) as stored:
        served = stored.read()
    check("a large picture is stored as an icon fitted within 512 pixels, as WebP",
          record["mimeType"] == "image/webp" and served[:4] == b"RIFF" and served[8:12] == b"WEBP"
          and webp_size(served) == (512, 384) and len(served) < len(large))


def operators(world: World, check: Checks) -> None:
    say("the operator commands")
    stack = world.stack
    hidden = world.channel("hidden-from-all", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    world.stream.gather(0.5)
    stack.command("admin", "grant", world.member["name"])
    stack.command("admin", "allow", "moderateCommunities")
    got = world.stream.gather(1.0)
    check("granting moderation from the terminal reaches the member",
          any("moderateCommunities" in e.get("permissions", []) for e in of(got, "deploymentAccessChanged")), got)
    check("who then hears even hidden channels", world.hears_message(hidden))
    stack.command("admin", "revoke", world.member["name"])
    got = world.stream.gather(1.0)
    check("revoking it from the terminal reaches them", bool(of(got, "deploymentAccessChanged")))
    check("who then no longer hears them", not world.hears_message(hidden))
    stack.command("communities", "set-owner", world.community, world.member["name"])
    got = world.stream.gather(1.0)
    check("naming an owner from the terminal is announced",
          bool(of(got, "community", id=world.community, owner=world.member["id"])))
    check("and the new owner reads hidden channels", world.member_sees(hidden))
    stack.command("communities", "set-owner", world.community, world.owner["name"])
    world.stream.gather(0.5)


def deployment_settings(world: World, check: Checks) -> None:
    say("the deployment's settings, changed while people use it")
    stack = world.stack
    check("changing them takes Manage deployment settings",
          stack.status("PATCH", "/admin/settings", {"fileTransfers": False}, world.owner["token"]) == 403)
    stack.command("admin", "grant", world.owner["name"])
    room = world.channel("files", ty="voice")
    wait_for("a voice server offer",
             lambda: stack.status("POST", f"/channels/{room}/voice/join", {}, world.member["token"]) == 200, 90)
    call = join(stack, stack.api("POST", f"/channels/{room}/voice/join", {}, world.member["token"])["token"])
    check("the member joins a call", frame_of(call, "ready") is not None)
    wait_for("the call's record to show the member", lambda: in_call(world), 30)
    # The owner joins too and takes a file the member offers.
    owners_call = join(stack, stack.api("POST", f"/channels/{room}/voice/join", {}, world.owner["token"])["token"])
    check("the owner joins the same call", frame_of(owners_call, "ready") is not None)
    offer = str(uuid.uuid4())
    call.send({"type": "offerFile", "offer": offer, "name": "notes.txt", "size": 5, "allowDirect": True,
               "validForSeconds": 60})
    check("the member's offer reaches the owner", frame_of(owners_call, "fileOffered") is not None)
    owners_call.send({"type": "acceptFile", "offer": offer, "mode": "directPreferred"})
    check("and the owner's acceptance starts a transfer", frame_of(call, "transferStarting") is not None)
    world.as_owner("PATCH", "/admin/settings", {"fileTransfers": False})
    changed = frame_of(call, "grantsChanged", 10)
    check("turning file transfers off reaches a call at once",
          changed is not None and not changed["grants"]["transferFiles"], changed)
    ended = frame_of(call, "transferEnded", 10)
    check("and ends the transfers its people are sending, telling the sender",
          ended is not None and ended.get("reason") == "notPermitted", ended)
    ended = frame_of(owners_call, "transferEnded", 10)
    check("and the receiver", ended is not None and ended.get("reason") == "notPermitted", ended)
    owners_call.close()
    check("and join offers grant them no more",
          not stack.api("POST", f"/channels/{room}/voice/join", {}, world.member["token"])["transferFiles"])
    world.as_owner("PATCH", "/admin/settings", {"fileTransfers": True})
    changed = frame_of(call, "grantsChanged", 10)
    check("turning them on again reaches it too", changed is not None and changed["grants"]["transferFiles"], changed)
    call.close()
    stack.command("settings", "set", "--require-two-factor", "true")
    world.stream.gather(3.0)
    check("requiring two factors from the terminal closes the stream of a member without one",
          world.stream.closed == 4403, world.stream.closed)
    check("whose requests are refused until they add one",
          stack.status("GET", "/users/@me", token=world.member["token"]) == 403)
    stack.command("settings", "set", "--require-two-factor", "false")
    # Every server reads a change as it commits, a moment after the command returns.
    check("and once it is lifted their session works again",
          soon(lambda: stack.status("GET", "/users/@me", token=world.member["token"]) == 200))
    stack.command("admin", "revoke", world.owner["name"])



class PageHead(html.parser.HTMLParser):
    """What a web client page carries for the sign-in screen: the profile it is served with (in
    the element `spec/web_client_page.json` names) and the pictures it preloads."""

    def __init__(self, page: str):
        super().__init__()
        self.element = json.loads((REPO / "spec" / "web_client_page.json").read_text())["profileElementId"]
        self.profile: list[str] = []
        self.preloads: list[str] = []
        self._in_profile = False
        self.feed(page)

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        named = dict(attrs)
        self._in_profile = tag == "script" and named.get("id") == self.element
        if tag == "link" and named.get("rel") == "preload" and named.get("as") == "image":
            self.preloads.append(named.get("href") or "")

    def handle_endtag(self, tag: str) -> None:
        self._in_profile = False

    def handle_data(self, data: str) -> None:
        if self._in_profile:
            self.profile.append(data)


def deployment_profile(world: World, check: Checks) -> None:
    say("the deployment's profile, which the sign-in screen shows before anything else")
    stack = world.stack

    def profile() -> dict:
        status, text = stack.request("GET", "/deployment", device=False)
        if status != 200:
            raise Failed(f"GET /deployment without a device credential answered {status} {text[:200]}")
        return json.loads(text)

    def page() -> PageHead:
        with urllib.request.urlopen(f"{stack.base}/", timeout=15) as response:
            return PageHead(response.read().decode())

    stack.command("admin", "grant", world.owner["name"])
    icon = upload_icon(world, world.owner["token"], picture(64, 64))
    world.as_owner("PATCH", "/deployment", {"displayName": "Checked <deployment> & co", "icon": icon})
    read = profile()
    check("it is read without a device credential, and the server that made a change answers with it",
          read["displayName"] == "Checked <deployment> & co" and read["icon"]["id"] == icon, read)
    head = page()
    check("the web client's page is served holding it, as its own read gives it",
          len(head.profile) == 1 and json.loads(head.profile[0]) == read, head.profile)
    check("with its icon preloaded", head.preloads == [read["icon"]["downloadUrl"]], head.preloads)
    stack.command("settings", "set", "--display-name", "From the terminal")
    check("a change from the terminal reaches both as it commits",
          soon(lambda: profile()["displayName"] == "From the terminal"
               and json.loads(page().profile[0])["displayName"] == "From the terminal"))
    world.as_owner("PATCH", "/deployment", {"icon": None})
    check("and a page without an icon preloads none",
          profile()["icon"] is None and page().preloads == [])

    # An icon stored as it was uploaded, as every icon confirmed before icons were stored fitted
    # was: an upload marked ready without confirming, which stores nothing anew.
    large = picture(1600, 1200)
    handle = world.as_owner("POST", "/icons", {"mimeType": "image/png", "byteSize": len(large)})
    put = urllib.request.Request(handle["uploadUrl"], data=large, method="PUT", headers={"content-type": "image/png"})
    urllib.request.urlopen(put, timeout=15).close()
    old = handle["id"]
    staged = stack.sql(f"SELECT storage_key FROM icon WHERE id = '{old}'")
    stack.sql(f"UPDATE icon SET storage_key = 'uploads/' || storage_key, ready_at = now() WHERE id = '{old}'")
    world.as_owner("PATCH", "/deployment", {"icon": old})
    before = profile()["icon"]
    check("an icon stored before is served as it was uploaded",
          before["id"] == old and before["mimeType"] == "image/png", before)
    stack.sql("INSERT INTO job (id, kind, key, class, due, not_before, payload) "
              "VALUES (gen_random_uuid(), 'shrinkIcons', NULL, 4, now(), now(), '{}')")
    check("the shrinkIcons job stores it fitted, and every server's profile follows",
          soon(lambda: profile()["icon"]["mimeType"] == "image/webp", 30), profile()["icon"])
    record = stack.api("GET", f"/icons/{old}", token=world.owner["token"])
    # Served from the server's origin as the owner's avatar, since its staging key is not public.
    avatar = stack.api("GET", "/users/@me", token=world.owner["token"]).get("icon")
    world.as_owner("PATCH", "/users/@me", {"icon": old})
    with urllib.request.urlopen(f"{stack.base}/api/v1/federation/icons/{old}", timeout=15) as stored:
        served = stored.read()
        served_type = stored.headers.get("content-type")
    check("under the link it had, as WebP within 512 pixels",
          record["mimeType"] == "image/webp" and served_type == "image/webp" and webp_size(served) == (512, 384),
          (record, served_type, webp_size(served), staged))
    check("and the job is done",
          soon(lambda: stack.sql("SELECT count(*) FROM job WHERE kind = 'shrinkIcons'") == "0", 30))
    world.as_owner("PATCH", "/users/@me", {"icon": avatar})
    world.as_owner("PATCH", "/deployment", {"icon": None, "displayName": None})
    stack.command("admin", "revoke", world.owner["name"])


def deployment_documents(world: World, check: Checks) -> None:
    say("the deployment's Privacy Policy and Terms of Use")
    stack = world.stack
    policy = "/deployment/documents/privacyPolicy"
    check("anyone reads one not yet published, as none, signed out", stack.api("GET", policy)["body"] is None)
    check("publishing one takes Manage deployment settings",
          stack.status("PUT", policy, {"body": "# Privacy"}, world.owner["token"]) == 403)
    stack.command("admin", "grant", world.owner["name"])
    check("which an administrator has", stack.status("PUT", policy, {"body": "# Privacy"}, world.owner["token"]) == 200)
    check("and then anyone reads it, signed out", stack.api("GET", policy)["body"] == "# Privacy")
    check("and signed in", stack.api("GET", policy, token=world.member["token"])["body"] == "# Privacy")
    stack.command("admin", "revoke", world.owner["name"])
    check("once the role is taken, the next change is refused",
          stack.status("PUT", policy, {"body": "# Changed"}, world.owner["token"]) == 403)
    check("and so is withdrawing it", stack.status("DELETE", policy, token=world.owner["token"]) == 403)
    check("leaving it as it was", stack.api("GET", policy)["body"] == "# Privacy")
    terms = stack.work / "terms.md"
    terms.write_text("# Terms\n\nBe kind.\n")
    stack.command("documents", "set", "termsOfUse", str(terms))
    check("the terminal publishes one from a file",
          stack.api("GET", "/deployment/documents/termsOfUse")["body"] == "# Terms\n\nBe kind.\n")
    stack.command("documents", "withdraw", "termsOfUse")
    stack.command("documents", "withdraw", "privacyPolicy")
    check("and withdraws them", stack.api("GET", policy)["body"] is None
          and stack.api("GET", "/deployment/documents/termsOfUse")["body"] is None)

def sign_ins(world: World, check: Checks) -> None:
    say("sign-ins ending while their streams are open")
    stack = world.stack
    second = world.sign_in(world.member["name"])
    other = stack.events(second["token"])
    stack.api("POST", "/auth/logout", {"refreshToken": second["refresh"]}, second["token"])
    other.gather(1.0)
    world.stream.gather(0.2)
    check("signing out closes that sign-in's stream as unauthorized", other.closed == 4401, other.closed)
    check("and leaves the member's other one open", world.stream.closed is None, world.stream.closed)
    third = world.sign_in(world.member["name"])
    another = stack.events(third["token"])
    stack.api("PUT", "/users/@me/password", {"oldPassword": PASSWORD, "newPassword": PASSWORD + "!"},
              world.member["token"])
    another.gather(1.0)
    world.stream.gather(0.2)
    check("a password change closes every other sign-in's stream", another.closed == 4401, another.closed)
    check("but not the one that changed it", world.stream.closed is None, world.stream.closed)
    stack.api("PUT", "/users/@me/password", {"oldPassword": PASSWORD + "!", "newPassword": PASSWORD},
              world.member["token"])
    fourth = world.sign_in(world.member["name"])
    yet_another = stack.events(fourth["token"])
    stack.api("POST", "/auth/reauthenticate", {"method": "password", "secret": PASSWORD}, world.member["token"])
    stack.api("DELETE", "/users/@me/sign-ins", token=world.member["token"])
    yet_another.gather(1.0)
    world.stream.gather(0.2)
    check("signing out everywhere else closes every other sign-in's stream",
          yet_another.closed == 4401, yet_another.closed)
    check("and their refresh tokens give no new session",
          stack.status("POST", "/auth/token-refresh", {"refreshToken": fourth["refresh"]}) == 401)
    check("but leaves the caller's own sign-in", world.stream.closed is None, world.stream.closed)


def removal(world: World, check: Checks) -> None:
    say("the member removed")
    open_channel = world.channel("after-removal")
    world.stream.gather(0.5)
    world.as_owner("DELETE", f"/communities/{world.community}/members/{world.member['id']}")
    check("removal reaches the member",
          bool(of(world.stream.gather(1.0), "userCommunity", type="delete", user=world.member["id"])))
    check("who then cannot read the community's channels", not world.member_sees(open_channel))
    check("nor hear them", not world.hears_message(open_channel))


def presence(world: World, check: Checks) -> None:
    say("presence, told only to those who share a community and are not blocked")
    stranger = world.account("stranger")

    def status_of(token: str, user: str) -> str:
        return world.stack.api("GET", f"/users/statuses?ids={user}", token=token)["data"][0]["onlineStatus"]

    def profile_status(token: str, user: str) -> str:
        return world.stack.api("GET", f"/users/{user}", token=token)["onlineStatus"]

    # The owner's requests mark them connected.
    world.as_owner("GET", "/users/@me")
    check("a member sees the owner connected",
          status_of(world.member["token"], world.owner["id"]) != "offline"
          and profile_status(world.member["token"], world.owner["id"]) != "offline")
    check("someone who shares nothing with them sees them offline",
          status_of(stranger["token"], world.owner["id"]) == "offline"
          and profile_status(stranger["token"], world.owner["id"]) == "offline")
    counted = world.channel("presence-count")
    made = world.stack.api("POST", "/users/@me/dms", {"recipients": [world.owner["id"]]}, world.member["token"])
    dm = made.get("id") or made["data"]["id"]

    def online_in(channel: str) -> int:
        return world.stack.api("GET", f"/channels/{channel}/presence", token=world.member["token"])["online"]

    def in_sample(token: str, user: str) -> bool:
        read = world.stack.api("GET", "/users/@me/communities?include=members", token=token)
        return any(m["user"] == user and m["community"] == world.community
                   for m in read["included"].get("userCommunities", []))

    world.as_owner("GET", "/users/@me")
    owner_counted = 1 if status_of(world.member["token"], world.owner["id"]) == "online" else 0
    in_channel, in_dm = online_in(counted), online_in(dm)
    check("a member finds the owner in the member sample", in_sample(world.member["token"], world.owner["id"]))
    world.as_owner("PUT", f"/users/@me/blocks/{world.member['id']}")
    check("once the owner blocks the member, the member sees them offline",
          status_of(world.member["token"], world.owner["id"]) == "offline")
    check("and counted in no channel's presence",
          online_in(counted) == in_channel - owner_counted and online_in(dm) == in_dm - owner_counted,
          (in_channel, in_dm, owner_counted, online_in(counted), online_in(dm)))
    check("nor in the member sample, whose order would say when they were last seen",
          not in_sample(world.member["token"], world.owner["id"]))
    world.as_owner("DELETE", f"/users/@me/blocks/{world.member['id']}")
    check("and unblocked, connected again", status_of(world.member["token"], world.owner["id"]) != "offline")
    check("and in the member sample again", in_sample(world.member["token"], world.owner["id"]))
    # A DM between them shares their presence whatever their communities; the database stands in
    # for one they never had, so that the community alone is what the removal takes away.
    world.stack.sql(f"DELETE FROM dm_recipient WHERE channel = '{dm}'")
    world.as_owner("DELETE", f"/communities/{world.community}/members/{world.member['id']}")
    world.stream.gather(0.5)
    check("removed from the community, the member sees the owner offline",
          status_of(world.member["token"], world.owner["id"]) == "offline")


def lost_presence_keys(world: World, check: Checks) -> None:
    if world.stack.ul:
        # Its short-lived store is its own memory, which loses nothing while it runs, and with
        # which every connection ends.
        say("an invisible user whose presence keys Valkey lost: not for aspen-ul, which has no Valkey to lose them")
        return
    say("an invisible user whose presence keys Valkey lost, coming back, is never shown online")

    def status_of(token: str) -> str:
        return world.stack.api("GET", f"/users/statuses?ids={world.owner['id']}", token=token)["data"][0]["onlineStatus"]

    def valkey(command: str, *kinds: str) -> int:
        """What Valkey answers `command` over the owner's presence keys of `kinds` with, a count.
        The keys are `app::user_status`'s and `app::presence_override::override_key`'s."""
        keys = [f"user:{world.owner['id']}:{kind}" for kind in kinds]
        return valkey_integer(command, *keys)

    world.as_owner("PUT", "/users/@me/presence-override", {"presenceOverride": "invisible"})
    check("Valkey holds what they chose", valkey("EXISTS", "override") == 1)
    # Their request may have brought them online, which is written just after it is answered;
    # deleted before that, the keys would be made again at once.
    time.sleep(1)
    valkey("DEL", "online", "active", "override", "listed")
    check("and loses it with their other presence keys",
          valkey("EXISTS", "online", "active", "override", "listed") == 0)
    # Past MARK_EVERY, so the server marks the owner online afresh when they come back.
    time.sleep(16)
    seen: list[str] = []
    stop = threading.Event()

    def poll() -> None:
        while not stop.is_set():
            seen.append(status_of(world.member["token"]))

    poller = threading.Thread(target=poll)
    poller.start()
    stream = world.stack.events(world.owner["token"])
    time.sleep(3)
    stop.set()
    poller.join()
    check("the member reads them as offline throughout, before and after the copy of what they chose",
          bool(seen) and all(s == "offline" for s in seen), {s: seen.count(s) for s in set(seen)})
    check("and they read themself as invisible once back", status_of(world.owner["token"]) == "invisible")
    check("having come back online in Valkey, with what they chose copied there again",
          soon(lambda: valkey("EXISTS", "online", "override") == 2, 5), valkey("EXISTS", "online", "override"))
    stream.close()
    world.as_owner("DELETE", "/users/@me/presence-override")


def lost_presence_hints(world: World, check: Checks) -> None:
    if world.stack.ul:
        # Its servers are one process, whose hints go through its own memory and are never lost.
        say("presence hints lost between servers: not for aspen-ul, which has one server and no NATS")
        return
    say("a presence hint lost between servers is noticed by number, and everything watched told again")
    owner = world.owner["id"]

    def valkey(command: str, kind: str) -> int:
        """`command` over the owner's presence key `kind`, as in `lost_presence_keys`."""
        return valkey_integer(command, f"user:{owner}:{kind}")

    def told(seconds: float = 3.0) -> str | None:
        """What the member's stream, watching the owner, is told of them next, within `seconds`."""
        seen = len(world.stream.ephemeral)
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            world.stream.gather(0.2)
            for event in world.stream.ephemeral[seen:]:
                for status in event.get("statuses", []) if event.get("type") == "presence" else []:
                    if status["id"] == owner:
                        return status["onlineStatus"]
        return None

    # A process of NATS's own numbering: hints from no server, so what they say is only whether
    # one was missed. Its first batch is taken up wherever it starts.
    origin = str(uuid.uuid4())

    def hint(sequence: int, lost: bool = False) -> None:
        headers = {"Aspen-Presence-Origin": origin, "Aspen-Presence-Sequence": str(sequence)}
        if lost:
            headers["Aspen-Presence-Lost"] = "1"
        world.stack.publish_core("aspen.presence", headers, b"[]")

    world.as_owner("PUT", "/users/@me/presence-override", {"presenceOverride": "invisible"})
    # Connected and using Aspen, so that without what they chose they are online, and without
    # their activity away.
    connected = world.stack.events(world.owner["token"])
    connected.send({"type": "activity"})
    world.stream.send({"type": "watchPresence", "userIds": [owner]})
    world.stream.gather(1.5)
    world.stream.send({"type": "watchPresence", "userIds": []})
    world.stream.gather(1.5)
    world.stream.send({"type": "watchPresence", "userIds": [owner]})
    check("the member watches the invisible owner, told of them as offline", told() == "offline")
    check("the owner is online and active, with what they chose in Valkey",
          eventually(lambda: [valkey("EXISTS", kind) for kind in ("online", "active", "override")] == [1, 1, 1]),
          [valkey("EXISTS", kind) for kind in ("online", "active", "override")])

    # Changed in Valkey alone, as a change whose hint was lost would be.
    valkey("DEL", "override")
    check("a change no hint tells is told to no one", told() is None)
    hint(1)
    check("nor is it told on a first numbered batch", told() is None)
    hint(3)
    now = told()
    check("a batch whose number shows one was missed has the change told", now == "online", now)

    valkey("DEL", "active")
    check("again, a change no hint tells is told to no one", told() is None)
    hint(4, lost=True)
    now = told()
    check("a batch marked as following hints its publisher lost has it told", now == "away", now)
    connected.close()
    world.as_owner("DELETE", "/users/@me/presence-override")
    world.stream.send({"type": "watchPresence", "userIds": []})


def chosen_presence(world: World, check: Checks) -> None:
    say("a chosen status: what it was reaches only its chooser, and invisible is offline to the rest")

    def status_of(token: str, user: str) -> str:
        return world.stack.api("GET", f"/users/statuses?ids={user}", token=token)["data"][0]["onlineStatus"]

    def chosen(body: dict | None) -> None:
        if body is None:
            world.as_owner("DELETE", "/users/@me/presence-override")
        else:
            world.as_owner("PUT", "/users/@me/presence-override", body)

    counted = world.channel("chosen-presence-count")

    def online_in() -> int:
        return world.stack.api("GET", f"/channels/{counted}/presence", token=world.member["token"])["online"]

    world.as_owner("GET", "/users/@me")
    world.stream.gather(0.5)

    def told(seconds: float = 2.5) -> str | None:
        """What the member's stream, watching the owner, is told of them next, within `seconds`."""
        seen = len(world.stream.ephemeral)
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            world.stream.gather(0.2)
            for event in world.stream.ephemeral[seen:]:
                for status in event.get("statuses", []) if event.get("type") == "presence" else []:
                    if status["id"] == world.owner["id"]:
                        return status["onlineStatus"]
        return None

    heard = len(world.stream.ephemeral)
    world.stream.send({"type": "watchPresence", "userIds": [world.owner["id"]]})
    check("a connection's first watch list is told only of changes, which its client reads whole",
          told() is None)
    check("and the server says when it took the list up",
          any(e.get("type") == "presenceWatching" for e in world.stream.ephemeral[heard:]))
    world.stream.send({"type": "watchPresence", "userIds": []})
    world.stream.gather(1.5)
    world.stream.send({"type": "watchPresence", "userIds": [world.owner["id"]]})
    first = told()
    check("a member whose watch list adds the owner is told their presence at once",
          first not in (None, "offline"), first)
    world.as_owner("PUT", "/users/@me/presence-override", {"presenceOverride": "doNotDisturb"})
    check("and of their choosing do not disturb within moments", told() == "doNotDisturb")
    world.as_owner("PUT", f"/users/@me/blocks/{world.member['id']}")
    check("once the owner blocks them, they are told the owner is offline", told() == "offline")
    world.as_owner("DELETE", f"/users/@me/blocks/{world.member['id']}")
    check("and unblocked, of their presence again", told() == "doNotDisturb")
    world.as_owner("PUT", "/users/@me/presence-override", {"presenceOverride": "invisible", "durationSeconds": 2})
    check("a timed status is told", told() == "offline")
    ended = told(5)
    check("and so is its running out", ended not in (None, "offline"), ended)
    world.as_owner("DELETE", "/users/@me/presence-override")
    told()
    before = online_in()
    owner_counted = 1 if status_of(world.member["token"], world.owner["id"]) == "online" else 0
    chosen({"presenceOverride": "invisible"})
    check("an invisible owner reads as offline to a member, alone and in their profile",
          status_of(world.member["token"], world.owner["id"]) == "offline"
          and world.stack.api("GET", f"/users/{world.owner['id']}", token=world.member["token"])["onlineStatus"]
          == "offline")
    check("and as invisible to themself", status_of(world.owner["token"], world.owner["id"]) == "invisible")
    check("and is counted online in no channel", online_in() == before - owner_counted,
          (before, owner_counted, online_in()))
    check("nor does the member's stream hear what they chose",
          not of(world.stream.gather(1.0), "presenceOverrideChanged"))
    chosen({"presenceOverride": "doNotDisturb"})
    check("in do not disturb, the member sees it", status_of(world.member["token"], world.owner["id"]) == "doNotDisturb")
    made = world.stack.api("POST", "/users/@me/dms", {"recipients": [world.owner["id"]]}, world.member["token"])
    dm = made.get("id") or made["data"]["id"]

    def call_rings_owner() -> bool:
        """Whether the member's starting a call in their DM rings the owner; the call then ends."""
        wait_for("a voice server offer", lambda: world.stack.status(
            "POST", f"/channels/{dm}/voice/join", {}, world.member["token"]) == 200, 90)
        world.stream.gather(0.5)
        call = join(world.stack, world.stack.api("POST", f"/channels/{dm}/voice/join", {}, world.member["token"])["token"])
        frame_of(call, "ready")
        events = world.stream.gather(2.0)
        call.close()
        wait_for("the call to end", lambda: bool(of(world.stream.gather(1.0), "voiceSessionEnded")), 30)
        return bool(of(events, "voiceRing", type="create", user=world.owner["id"]))

    check("a DM call rings no one in do not disturb", not call_rings_owner())
    chosen(None)
    check("and rings them once it ends", call_rings_owner())
    chosen({"presenceOverride": "doNotDisturb"})
    chosen({"presenceOverride": "away", "durationSeconds": 1})
    check("a timed status shows while it lasts", status_of(world.member["token"], world.owner["id"]) == "away")
    world.as_owner("GET", "/users/@me")
    check("and ends by itself", eventually(
        lambda: status_of(world.member["token"], world.owner["id"]) in ("online", "away")
        and world.as_owner("GET", "/users/@me/presence-override")["presenceOverride"] is None, 5))
    check("thirty days is the longest asked for",
          world.stack.status("PUT", "/users/@me/presence-override",
                             {"presenceOverride": "away", "durationSeconds": 30 * 86400 + 1},
                             world.owner["token"]) == 400)
    chosen({"presenceOverride": "invisible"})
    chosen(None)
    check("ending it shows them connected again", status_of(world.member["token"], world.owner["id"]) != "offline")


def channel_online(world: World, check: Checks) -> None:
    say("a channel's online count: the reader always among it, told at once and as it changes, to its viewers alone")
    counted = world.channel("online-count")
    hidden = world.channel("online-count-hidden")
    seers = world.role("online-seers")
    seen = world.channel("online-count-seen", overrides=[
        {"role": world.everyone, "allow": [], "deny": ["viewChannel"]},
        {"role": seers, "allow": ["viewChannel"], "deny": []}])
    world.give(seers)
    # A count is told to a connection at most once each ten seconds (`channel_presence::live::
    # TOLD_EVERY`), and what an event changed is counted again ten seconds after.
    told_every = 10.0

    def online_in(channel: str) -> int:
        return world.stack.api("GET", f"/channels/{channel}/presence", token=world.member["token"])["online"]

    def member_chooses(body: dict | None) -> None:
        if body is None:
            world.stack.api("DELETE", "/users/@me/presence-override", token=world.member["token"])
        else:
            world.stack.api("PUT", "/users/@me/presence-override", body, world.member["token"])

    def told(seconds: float) -> dict[str, int]:
        """The last count the member's stream is told of each channel within `seconds`."""
        seen_before = len(world.stream.ephemeral)
        world.stream.gather(seconds)
        return {e["channelId"]: e["online"] for e in world.stream.ephemeral[seen_before:]
                if e.get("type") == "channelOnline"}

    def told_until(channel: str, want, seconds: float = 2 * told_every + 5) -> int | None:
        """The last count told of `channel` once one satisfies `want`, gathering for at most
        `seconds`; the last told, or `None`, when none does."""
        last = None
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            last = told(0.5).get(channel, last)
            if last is not None and want(last):
                return last
        return last

    before = online_in(counted)
    check("a reader is counted online in what they read", before >= 1, before)
    for chosen in ("away", "invisible"):
        member_chooses({"presenceOverride": chosen})
        check(f"and still counted there while they show {chosen}", online_in(counted) == before,
              (before, online_in(counted)))
    member_chooses(None)

    world.as_owner("GET", "/users/@me")
    world.as_owner("PUT", "/users/@me/presence-override", {"presenceOverride": "invisible"})
    world.stream.send({"type": "viewing", "channelIds": [counted, hidden, seen]})
    # The connection takes one viewing list a second and looks each channel up; the count follows
    # at once, with no read of the client's.
    first = told(3.0)
    check("a member viewing channels is told each one's count at once",
          first.get(counted) == online_in(counted) and first.get(seen) == online_in(seen), (first, online_in(seen)))

    world.as_owner("PUT", f"/channels/{hidden}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.as_owner("PUT", "/users/@me/presence-override", {"presenceOverride": "doNotDisturb"})
    heard = told(told_every + 3)
    check("a member viewing a channel is told its count as the owner's presence changes it, within ten seconds",
          counted in heard and heard[counted] == online_in(counted), (heard, online_in(counted)))
    check("and nothing of a channel they may no longer view, though their client still names it",
          hidden not in heard, heard)

    # Another member arrives, connected throughout, and may view `seen` by a role.
    base = online_in(seen)
    joiner = world.recruit("online-joiner")
    joined = world.stack.events(joiner["token"])
    # Connected is away until the client says its person is using it.
    joined.send({"type": "activity"})
    world.as_owner("PUT", f"/communities/{world.community}/members/{joiner['id']}/roles/{seers}")
    check("the joiner, connected and active, is counted where they may now read",
          eventually(lambda: online_in(seen) == base + 1), (base, online_in(seen)))
    with_joiner = told_until(seen, lambda count: count == base + 1)
    check("a member who may newly view a channel is counted there, as a fresh read counts",
          with_joiner == base + 1 and with_joiner == online_in(seen), (base, with_joiner, online_in(seen)))
    world.as_owner("DELETE", f"/communities/{world.community}/members/{joiner['id']}/roles/{seers}")
    without = told_until(seen, lambda count: count == base)
    check("their role taken, the channel hidden from them, the open viewer is told a count without them, "
          "though nobody's presence changed",
          without == base and without == online_in(seen), (with_joiner, without, online_in(seen)))
    check("and a fresh read of what the joiner may no longer view is refused",
          world.stack.status("GET", f"/channels/{seen}/presence", token=joiner["token"]) in (403, 404))
    joined.close()

    told(told_every + 3)
    owner_counted = online_in(counted)
    world.as_owner("PUT", f"/users/@me/blocks/{world.member['id']}")
    blocked = told_until(counted, lambda count: count < owner_counted)
    check("once the owner blocks them, they are told a count without the owner",
          blocked == owner_counted - 1 and blocked == online_in(counted), (owner_counted, blocked, online_in(counted)))
    world.as_owner("DELETE", f"/users/@me/blocks/{world.member['id']}")
    world.as_owner("DELETE", "/users/@me/presence-override")


def plugin_catalogue(world: World, check: Checks) -> None:
    say("the plugin catalogue's revision, which every ready names, moves with the plugins the deployment runs")
    start_plugin(world, word_filter(), WORD_FILTER_ID)

    def revision() -> str:
        return world.stack.api("GET", "/plugins", token=world.member["token"])["revision"]

    running_revision = revision()
    check("the catalogue names its revision, the same at every read",
          isinstance(running_revision, str) and len(running_revision) == 32 and revision() == running_revision,
          running_revision)
    fresh = world.stack.events(world.member["token"])
    check("and a stream's ready names the same", fresh.ready.get("pluginCatalogue") == running_revision, fresh.ready)
    fresh.close()
    world.stream.gather(0.5)
    world.stream.ephemeral.clear()
    world.stack.command("plugins", "disable", WORD_FILTER_ID)
    check("turned off, the plugin is no longer listed", eventually(
        lambda: all(p["id"] != WORD_FILTER_ID
                    for p in world.stack.api("GET", "/plugins", token=world.member["token"])["data"])))
    off_revision = revision()
    check("and the catalogue's revision moved", off_revision != running_revision, (running_revision, off_revision))
    world.stream.gather(1.0)
    check("a stream open throughout is told the catalogue changed",
          any(e.get("type") == "pluginCatalogueChanged" for e in world.stream.ephemeral), world.stream.ephemeral)
    later = world.stack.events(world.member["token"])
    check("and a stream opened after names the revision a fresh read gives",
          later.ready.get("pluginCatalogue") == off_revision, later.ready)
    later.close()
    world.stack.command("plugins", "enable", WORD_FILTER_ID)
    running(world, WORD_FILTER_ID)
    check("turned on again, the revision moves again", revision() != off_revision)


def typing(world: World, check: Checks) -> None:
    say("typing, told only to those who may view the channel, and only by those who may send there")
    owner = world.stack.events(world.owner["token"])
    hidden = world.channel("typing-hidden", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    quiet = world.channel("typing-quiet", overrides=[{"role": world.everyone, "allow": [], "deny": ["sendMessages"]}])
    general = world.channel("typing-open")
    world.stream.gather(0.5)
    owner.gather(0.2)

    def heard(stream, channel: str, user: str, seconds: float = 1.0) -> list[bool]:
        stream.ephemeral.clear()
        stream.gather(seconds)
        return [e["typing"] for e in stream.ephemeral
                if e.get("type") == "typing" and e.get("channelId") == channel and e.get("userId") == user]

    def type_in(stream, channel: str, typing: bool = True) -> None:
        stream.send({"type": "typing" if typing else "stoppedTyping", "channelId": channel})

    def view(stream, *channels: str) -> None:
        # A client hears typing only in the channels it says it has open.
        stream.send({"type": "viewing", "channelIds": list(channels)})
        stream.gather(0.2)

    view(world.stream, general, hidden, quiet)
    view(owner, general, hidden, quiet)
    type_in(owner, general)
    check("a member hears the owner typing", heard(world.stream, general, world.owner["id"]) == [True])
    check("the owner is not told of their own typing", heard(owner, general, world.owner["id"], 0.3) == [])
    type_in(owner, general, False)
    check("and hears them stop", heard(world.stream, general, world.owner["id"]) == [False])
    view(world.stream, hidden, quiet)
    type_in(owner, general)
    check("a member without the channel open hears nobody typing there",
          heard(world.stream, general, world.owner["id"]) == [])
    type_in(owner, general, False)
    view(world.stream, general, hidden, quiet)
    type_in(owner, hidden)
    check("typing in a channel the member may not view does not reach them",
          heard(world.stream, hidden, world.owner["id"]) == [])
    type_in(owner, hidden, False)
    type_in(world.stream, general)
    check("the owner hears the member typing where they may send",
          heard(owner, general, world.member["id"]) == [True])
    type_in(world.stream, general, False)
    type_in(world.stream, quiet)
    check("but typing where the member may not send is not passed on",
          heard(owner, quiet, world.member["id"]) == [])
    dm = world.as_owner("POST", "/users/@me/dms", {"recipients": [world.member["id"]]})
    dm = dm.get("id") or dm["data"]["id"]
    world.stream.gather(0.5)
    view(world.stream, general, dm)
    type_in(owner, dm)
    check("the other person of a DM hears the owner typing there", heard(world.stream, dm, world.owner["id"]) == [True])
    type_in(owner, dm, False)
    world.as_owner("PUT", f"/users/@me/blocks/{world.member['id']}")
    # A typist uses what it found of a channel for two seconds, blocks among it.
    world.stream.gather(2.0)
    type_in(owner, general)
    check("someone the owner blocks does not hear them typing", heard(world.stream, general, world.owner["id"]) == [])
    type_in(owner, general, False)
    world.as_owner("DELETE", f"/users/@me/blocks/{world.member['id']}")
    owner.gather(2.0)
    type_in(owner, general)
    world.stream.gather(0.5)
    owner.close()
    check("the owner's connection closing says at once that they stopped",
          heard(world.stream, general, world.owner["id"], 2.0) == [False])
    again = world.stack.events(world.owner["token"])
    world.as_owner("DELETE", f"/communities/{world.community}/members/{world.member['id']}")
    world.stream.gather(0.5)
    type_in(again, general)
    check("removed from the community, the member no longer hears the owner typing",
          heard(world.stream, general, world.owner["id"]) == [])
    again.close()


def channel_mana(world: World, check: Checks) -> None:
    say("channel mana, its level told only to those who may view the channel, what waits dropped once its author may not post")
    # Pools of 100 recharging 10 a second: the owner, holding Bypass, spends one 50 into debt, and
    # what the member sends then waits about six seconds, long enough to change their access first.
    busy = world.channel("mana-busy")
    hidden = world.channel("mana-hidden")
    for channel in (busy, hidden):
        world.as_owner("PATCH", f"/channels/{channel}", {"manaMax": 100, "manaRecharge": 10})
    heard: list[dict] = []

    def spend(channel: str) -> None:
        world.as_owner("POST", f"/channels/{channel}/messages", {"content": "z" * 150, "attachments": []})

    def levels(channel: str, seconds: float = 1.0) -> list[dict]:
        world.stream.ephemeral.clear()
        heard.extend(world.stream.gather(seconds))
        return [e for e in world.stream.ephemeral if e.get("type") == "mana" and e.get("channelId") == channel]

    def view(*channels: str) -> None:
        world.stream.send({"type": "viewing", "channelIds": list(channels)})

    def wait_in(channel: str) -> str | None:
        status, text = world.stack.request("POST", f"/channels/{channel}/messages",
                                           {"content": "waiting my turn", "attachments": []}, world.member["token"])
        return json.loads(text).get("id") if status == 202 else None

    def dropped(held: str | None, seconds: float = 20) -> bool:
        return held is not None and soon(
            lambda: heard.extend(world.stream.gather(0.25)) or bool(of(heard, "heldMessageFailed", held=held)),
            seconds)

    view(busy, hidden)
    world.stream.gather(0.3)
    spend(busy)
    check("a member viewing a channel is told its mana as it is spent", bool(levels(busy)))
    view(hidden)
    # A connection looks a channel up again only five seconds after it last did
    # (`mana::live::LOOKED_UP_FOR`), and takes one viewing list a second.
    world.stream.gather(4.0)
    view(busy, hidden)
    check("and told it again on starting to view it while it is below full", bool(levels(busy)))

    spend(hidden)
    held = wait_in(hidden)
    check("what the member sends to a busy channel waits", held is not None)
    world.as_owner("PUT", f"/channels/{hidden}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    heard.extend(world.stream.gather(0.5))
    spend(hidden)
    check("a member who loses the channel is no longer told its mana", not levels(hidden, 1.5))
    check("nor may read who spent it",
          world.stack.status("GET", f"/channels/{hidden}/mana/top-senders", token=world.member["token"]) == 404)
    # Dropped, unpaid, when its author's credit would pay for it: the drainer checks before paying.
    gone = dropped(held, 20)
    read = world.as_owner("GET", f"/channels/{hidden}/messages?limit=10")
    posted = [m["content"] for m in (read["data"] if isinstance(read, dict) else read)]
    check("and what they had waiting there is dropped, not posted", gone and "waiting my turn" not in posted)

    spend(busy)
    held = wait_in(busy)
    world.as_owner("DELETE", f"/communities/{world.community}/members/{world.member['id']}")
    # At once, by the job their removal saves, not when the drainer reaches it.
    check("a member removed while their message waits has it dropped at once", dropped(held, 3))
    world.stream.gather(0.5)
    spend(busy)
    check("and is no longer told the channel's mana", not levels(busy, 1.5))


def dual_invites(world: World, check: Checks) -> None:
    say("dual invites: an account made and joined at once, and both parts revoked")
    stack = world.stack
    check("making one takes Manage registration invites",
          stack.status("POST", "/admin/registration-invites", {"community": world.community},
                       world.member["token"]) == 403)
    stack.command("admin", "grant", world.owner["name"])
    stranger = world.account("stranger")
    stack.command("admin", "grant", stranger["name"])
    # Refused as not found, or, where the administrators also moderate, for lacking Create invites.
    check("and a community its maker may invite to",
          stack.status("POST", "/admin/registration-invites", {"community": world.community},
                       stranger["token"]) in (403, 404))
    dual = world.as_owner("POST", "/admin/registration-invites", {"maxUses": 2, "community": world.community})
    invite = dual["community"]["invite"]
    world.stream.gather(0.5)
    newcomer = f"new{world.run}"
    stack.api("POST", "/users", {"name": newcomer, "password": PASSWORD, "inviteCode": dual["code"]})
    joined = world.sign_in(newcomer)
    mine = stack.api("GET", "/users/@me/communities", token=joined["token"])
    ids = [c["id"] for c in (mine["data"] if isinstance(mine, dict) else mine)]
    check("the account it makes is in the community", world.community in ids, ids)
    check("and members hear it join", bool(of(world.stream.gather(1.0), "userCommunity", type="create")))
    world.as_owner("DELETE", f"/invites/{invite}")
    late = f"late{world.run}"
    stack.api("POST", "/users", {"name": late, "password": PASSWORD, "inviteCode": dual["code"]})
    mine = stack.api("GET", "/users/@me/communities", token=world.sign_in(late)["token"])
    ids = [c["id"] for c in (mine["data"] if isinstance(mine, dict) else mine)]
    check("its community invite revoked, it makes accounts that join nothing", world.community not in ids, ids)
    again = world.as_owner("POST", "/admin/registration-invites", {"community": world.community})
    # Invites are announced to those who manage them, the owner among them.
    owner_stream = stack.events(world.owner["token"])
    owner_stream.gather(0.5)
    world.as_owner("DELETE", f"/admin/registration-invites/{again['code']}")
    check("revoking a dual invite revokes its community invite",
          stack.status("GET", f"/invites/{again['community']['invite']}", token=world.owner["token"]) == 404)
    check("and the community's invite managers hear that invite go",
          bool(of(owner_stream.gather(1.0), "invite", type="delete", code=again["community"]["invite"])))
    check("the registration link stops working",
          stack.status("GET", f"/registration-invites/{again['code']}") == 404)
    stack.command("admin", "revoke", world.owner["name"])
    stack.command("admin", "revoke", stranger["name"])


def device_links(world: World, check: Checks) -> None:
    say("sign-in codes: the giving sign-in ending before the code is claimed")
    stack = world.stack
    verifier = "v" * 43
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()

    def offered(giver: dict) -> str:
        link = stack.api("POST", "/auth/device-links", {}, giver["token"])["id"]
        stack.api("POST", f"/auth/device-links/{link}/scan", {"deviceName": "Phone", "codeChallenge": challenge})
        stack.api("PUT", f"/auth/device-links/{link}/approval", token=giver["token"])
        return link

    def claim(link: str) -> int:
        return stack.status("POST", f"/auth/device-links/{link}/claim", {"codeVerifier": verifier})

    giver = world.sign_in(world.member["name"])
    link = offered(giver)
    stack.api("POST", "/auth/logout", {"refreshToken": giver["refresh"]}, giver["token"])
    check("a code approved by a sign-in that then signs out signs nothing in", claim(link) == 404)
    giver = world.sign_in(world.member["name"])
    link = offered(giver)
    stack.api("PUT", "/users/@me/password", {"oldPassword": PASSWORD, "newPassword": PASSWORD + "!"},
              world.member["token"])
    check("nor one approved before a password change elsewhere", claim(link) == 404)
    stack.api("PUT", "/users/@me/password", {"oldPassword": PASSWORD + "!", "newPassword": PASSWORD},
              world.member["token"])
    stale = world.sign_in(world.member["name"])
    stack.sql(f"UPDATE refresh_token SET verified_at = now() - interval '1 day' WHERE \"user\" = '{world.member['id']}'")
    refused = stack.request("POST", "/auth/device-links", {}, stale["token"])
    check("a sign-in not verified lately cannot offer itself to another device",
          refused[0] == 403 and code_of(refused[1]) == "reauthenticationRequired", refused)
    asked = stack.api("POST", "/auth/device-links", {"deviceName": "Computer", "codeChallenge": challenge})["id"]
    scanned = stack.request("POST", f"/auth/device-links/{asked}/scan", {}, stale["token"])
    check("nor give itself to a computer that asks",
          scanned[0] == 403 and code_of(scanned[1]) == "reauthenticationRequired", scanned)
    stack.api("POST", "/auth/reauthenticate", {"method": "password", "secret": PASSWORD}, world.member["token"])
    link = offered(world.member)
    got = stack.api("POST", f"/auth/device-links/{link}/claim", {"codeVerifier": verifier})
    check("one whose giver stands signs in", got.get("status") == "signedIn", got)
    check("as the giver", got.get("userId") == world.member["id"], got)
    check("and once", claim(link) == 404)


def device_link_waits(world: World, check: Checks) -> None:
    say("sign-in codes: a read that waits answers as the code moves on, and only to its own side")
    stack = world.stack
    verifier = "w" * 43
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()

    def timed(method: str, path: str, body: dict | None = None, token: str | None = None) -> tuple[int, dict, float]:
        begun = time.monotonic()
        status, text = stack.request(method, path, body, token)
        return status, (json.loads(text) if text else {}), time.monotonic() - begun

    def meanwhile(method: str, path: str, body: dict | None, token: str | None,
                  then: Callable[[], None]) -> tuple[int, dict, float]:
        """`path` asked while `then` runs a second after it is sent."""
        answered: list[tuple[int, dict, float]] = []
        waiting = threading.Thread(target=lambda: answered.append(timed(method, path, body, token)))
        waiting.start()
        time.sleep(1.0)
        then()
        waiting.join(20)
        return answered[0] if answered else (0, {}, 99.0)

    giver = world.sign_in(world.member["name"])
    link = stack.api("POST", "/auth/device-links", {}, giver["token"])["id"]
    progress = f"/auth/device-links/{link}"
    status, said, took = timed("GET", f"{progress}?wait=2&status=waiting", token=giver["token"])
    check("a wait nothing ends answers the code as it stands once its time is up",
          status == 200 and said.get("status") == "waiting" and 1.5 <= took < 10, (status, said, took))
    stranger = world.sign_in(world.owner["name"])
    status, said, took = timed("GET", f"{progress}?wait=10&status=waiting", token=stranger["token"])
    check("someone else's wait on the code is refused at once, as their read of it is",
          status == 404 and said.get("code") == "deviceLinkExpired" and took < 3, (status, said, took))
    status, said, took = meanwhile(
        "GET", f"{progress}?wait=10&status=waiting", None, giver["token"],
        lambda: stack.api("POST", f"{progress}/scan", {"deviceName": "Phone", "codeChallenge": challenge}))
    check("the giver's wait answers as soon as the code is scanned",
          status == 200 and said.get("status") == "scanned" and 0.9 <= took < 5, (status, said, took))
    status, said, took = timed("GET", f"{progress}?wait=10&status=waiting", token=giver["token"])
    check("and a wait from a status the code has left answers at once",
          status == 200 and said.get("status") == "scanned" and took < 3, (status, said, took))
    claim = f"{progress}/claim?wait=10&status=scanned"
    status, said, took = timed("POST", claim, {"codeVerifier": "x" * 43})
    check("a claim with the wrong verifier is refused at once, never waiting",
          status == 403 and said.get("code") == "verificationFailed" and took < 3, (status, said, took))
    status, said, took = meanwhile(
        "POST", claim, {"codeVerifier": verifier}, None,
        lambda: stack.api("PUT", f"{progress}/approval", token=giver["token"]))
    check("the receiver's wait answers with its sign-in as soon as the code is approved",
          status == 200 and said.get("status") == "signedIn" and said.get("userId") == world.member["id"]
          and 0.9 <= took < 5, (status, said.get("status"), took))


def typed_device_links(world: World, check: Checks) -> None:
    say("typed sign-in codes: the same stops as scanned ones, and the receiver confirming its giver")
    stack = world.stack
    verifier = "t" * 43
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
    receiver = {"deviceName": "Television", "codeChallenge": challenge}

    def claim(link: str, account: str | None = None) -> tuple[int, str]:
        body = {"codeVerifier": verifier} if account is None else {"codeVerifier": verifier, "account": account}
        return stack.request("POST", f"/auth/device-links/{link}/claim", body)

    def offered(giver: dict) -> str:
        made = stack.api("POST", "/auth/device-links", {"withCode": True}, giver["token"])
        entered = stack.api("POST", "/auth/device-link-entries", {**receiver, "code": made["code"].lower()})
        stack.api("PUT", f"/auth/device-links/{entered['id']}/approval", token=giver["token"])
        return entered["id"]

    def asked() -> dict:
        return stack.api("POST", "/auth/device-links", {**receiver, "withCode": True})

    giver = world.sign_in(world.member["name"])
    link = offered(giver)
    stack.api("POST", "/auth/logout", {"refreshToken": giver["refresh"]}, giver["token"])
    check("a typed code approved by a sign-in that then signs out signs nothing in", claim(link)[0] == 404)
    giver = world.sign_in(world.member["name"])
    link = offered(giver)
    stack.api("PUT", "/users/@me/password", {"oldPassword": PASSWORD, "newPassword": PASSWORD + "!"},
              world.member["token"])
    check("nor one approved before a password change elsewhere", claim(link)[0] == 404)
    stack.api("PUT", "/users/@me/password", {"oldPassword": PASSWORD + "!", "newPassword": PASSWORD},
              world.member["token"])

    stale = world.sign_in(world.member["name"])
    stack.sql(f"UPDATE refresh_token SET verified_at = now() - interval '1 day' WHERE \"user\" = '{world.member['id']}'")
    waiting = asked()
    typed = stack.request("POST", "/auth/device-link-entries", {"code": waiting["code"]}, stale["token"])
    check("a sign-in not verified lately cannot give itself by typing a code",
          typed[0] == 403 and code_of(typed[1]) == "reauthenticationRequired", typed)
    for sign_in in (stale, world.member):
        stack.api("POST", "/auth/reauthenticate", {"method": "password", "secret": PASSWORD}, sign_in["token"])
    taken = stack.api("POST", "/auth/device-link-entries", {"code": waiting["code"]}, stale["token"])
    check("once verified, the same code is still there to type", taken.get("id") == waiting["id"], taken)
    stack.api("POST", "/auth/logout", {"refreshToken": stale["refresh"]}, stale["token"])

    giver = world.sign_in(world.member["name"])
    waiting = asked()
    stack.api("POST", "/auth/device-link-entries", {"code": waiting["code"]}, giver["token"])
    stack.api("PUT", f"/auth/device-links/{waiting['id']}/approval", token=giver["token"])
    pending = claim(waiting["id"])
    check("a request taken by a typed code asks its receiver to confirm the giver",
          pending[0] == 200 and json.loads(pending[1]).get("status") == "confirmAccount"
          and json.loads(pending[1]).get("userId") == world.member["id"], pending)
    other = claim(waiting["id"], world.owner["id"])
    check("and naming another account signs nothing in",
          other[0] == 200 and json.loads(other[1]).get("status") == "confirmAccount", other)
    got = claim(waiting["id"], world.member["id"])
    check("naming the giver's signs in as the giver",
          got[0] == 200 and json.loads(got[1]).get("userId") == world.member["id"], got)
    giver = world.sign_in(world.member["name"])
    waiting = asked()
    stack.api("POST", "/auth/device-link-entries", {"code": waiting["code"]}, giver["token"])
    stack.api("PUT", f"/auth/device-links/{waiting['id']}/approval", token=giver["token"])
    stack.api("POST", "/auth/logout", {"refreshToken": giver["refresh"]}, giver["token"])
    check("a confirmed giver that signed out signs nothing in", claim(waiting["id"], world.member["id"])[0] == 404)

    offer = stack.api("POST", "/auth/device-links", {"withCode": True}, world.member["token"])
    mistyped = stack.request("POST", "/auth/device-link-entries", {**receiver, "code": "BBBB-BBBB"})
    owner = world.sign_in(world.owner["name"])
    as_giver = stack.request("POST", "/auth/device-link-entries", {"code": offer["code"]}, owner["token"])
    check("a wrong code and an offer's code typed by someone signed in are refused alike",
          mistyped[0] == as_giver[0] == 404
          and code_of(mistyped[1]) == code_of(as_giver[1]) == "deviceLinkCodeUnknown", (mistyped, as_giver))
    entered = stack.request("POST", "/auth/device-link-entries", {**receiver, "code": offer["code"]})
    check("without using the offer up", entered[0] == 200, entered)
    stack.api("DELETE", f"/auth/device-links/{offer['id']}")
    cancelled = stack.request("POST", "/auth/device-link-entries", {**receiver, "code": offer["code"]})
    check("a cancelled link's code matches nothing",
          cancelled[0] == 404 and code_of(cancelled[1]) == "deviceLinkCodeUnknown", cancelled)


def passkeys(world: World, check: Checks) -> None:
    say("passkeys: who reads the accepted list, and what sign-in says of one removed")
    stack = world.stack
    member = world.member
    authenticator = SoftwarePasskey("localhost", f"http://localhost:{PORTS.api}")

    def sign_in(origin: str | None = None) -> tuple[int, str]:
        started = stack.api("POST", "/auth/passkey-ceremonies", {"purpose": "signIn"})
        return stack.request("POST", f"/auth/passkey-ceremonies/{started['id']}/credential",
                             {"credential": authenticator.assert_(started["options"], origin)})

    stack.api("POST", "/auth/reauthenticate", {"method": "password", "secret": PASSWORD}, member["token"])
    started = stack.api("POST", "/auth/passkey-ceremonies", {"purpose": "register", "name": "Script"},
                        member["token"])
    added = stack.api("POST", f"/auth/passkey-ceremonies/{started['id']}/credential",
                      {"credential": authenticator.register(started["options"])}, member["token"])
    check("a passkey registers", added.get("outcome") == "passkeyAdded", added)
    passkey = added.get("passkey", {})
    check("and is known by its credential id", passkey.get("credentialId") == authenticator.id, passkey)
    settings = stack.api("GET", "/users/@me/security", token=member["token"])
    check("the account's own settings give the user handle its passkeys hold",
          settings["passkeyUserHandle"] == b64url(uuid.UUID(member["id"]).bytes), settings)
    check("and the whole accepted list", [p["credentialId"] for p in settings["passkeys"]] == [authenticator.id],
          settings)
    check("no one else reads them", stack.status("GET", f"/users/{member['id']}/security", token=world.owner["token"]) == 403)
    check("nor anyone signed out", stack.status("GET", f"/users/{member['id']}/security") == 401)
    status, body = sign_in()
    check("it signs its account in", status == 200 and json.loads(body).get("userId") == member["id"], (status, body))

    methods = stack.api("GET", "/auth/methods")
    fingerprint = ":".join(f"{byte:02X}" for byte in ANDROID_APP[1])
    named = {"packageName": ANDROID_APP[0], "sha256CertFingerprint": fingerprint}
    check("the deployment names the Android apps it accepts",
          named in (methods.get("passkeys") or {}).get("androidApps", []), methods)
    status, body = stack.request("GET", f"{stack.base}/.well-known/assetlinks.json")
    statements = json.loads(body) if status == 200 else []
    check("in its Digital Asset Links too", {"relation": ["delegate_permission/common.get_login_creds"],
                                             "target": {"namespace": "android_app", "package_name": ANDROID_APP[0],
                                                        "sha256_cert_fingerprints": [fingerprint]}} in statements,
          (status, body))
    status, body = sign_in(f"android:apk-key-hash:{b64url(ANDROID_APP[1])}")
    check("a ceremony that app ran signs in", status == 200, (status, body))
    status, body = sign_in(f"android:apk-key-hash:{b64url(bytes(32))}")
    check("one another app ran does not", status == 400 and code_of(body) == "passkeyRejected", (status, body))

    # The passkey turned two-factor sign-in on, so another sign-in is the passkey's own.
    status, body = sign_in()
    signed = json.loads(body) if status == 200 else {}
    second = {"token": signed.get("sessionToken"), "refresh": signed.get("refreshToken")}
    second_stream = stack.events(second["token"])
    second_stream.gather(0.5)
    named = f"/users/@me/passkeys/{passkey.get('id')}"

    def names(token: str) -> list[str]:
        return [p["name"] for p in stack.api("GET", "/users/@me/security", token=token)["passkeys"]]

    renamed = stack.api("PATCH", named, {"name": "Laptop"}, member["token"])
    check("a rename answers the name", renamed.get("name") == "Laptop", renamed)
    got = second_stream.gather(1.0)
    check("and the account's other devices hear of it",
          len(of(got, "securityChanged", user=member["id"])) == 1, got)
    check("and read it as a fresh read does", names(second["token"]) == ["Laptop"])
    kept = stack.api("PATCH", named, {}, member["token"])
    check("a patch without a name leaves it", kept.get("name") == "Laptop", kept)
    check("and announces nothing", not of(second_stream.gather(0.5), "securityChanged"))
    reset = stack.api("PATCH", named, {"name": None}, member["token"])
    check("a null name gives it the generic one", reset.get("name") == "Passkey", reset)
    check("as does a blank one", stack.api("PATCH", named, {"name": " "}, member["token"]).get("name") == "Passkey")
    second_stream.gather(1.0)
    stack.api("DELETE", named, token=member["token"])
    check("its removal is heard too", bool(of(second_stream.gather(1.0), "securityChanged", user=member["id"])))
    settings = stack.api("GET", "/users/@me/security", token=second["token"])
    check("after removal the accepted list, read from any sign-in, is empty", settings["passkeys"] == [], settings)
    status, body = sign_in()
    check("and signing in with the removed passkey says it is unknown, so the browser forgets it",
          status == 400 and code_of(body) == "passkeyUnknown", (status, body))
    stack.api("POST", "/auth/logout", {"refreshToken": second["refresh"]}, second["token"])
    check("a sign-in that ended reads no list",
          stack.status("GET", "/users/@me/security", token=second["token"]) == 401)


def security_changes(world: World, check: Checks) -> None:
    say("security settings: every change to them reaches the account's open devices")
    stack = world.stack
    holder = world.account("guarded")
    own = stack.events(holder["token"])
    own.gather(0.5)

    def heard(stream: EventStream, what: str) -> None:
        check(f"{what} reaches the account's open devices",
              bool(of(stream.gather(1.0), "securityChanged", user=holder["id"])))

    def security(token: str) -> dict:
        return stack.api("GET", "/users/@me/security", token=token)

    stack.api("POST", "/auth/reauthenticate", {"method": "password", "secret": PASSWORD}, holder["token"])
    secret = stack.api("POST", "/users/@me/totp", {}, holder["token"])["secret"]
    check("an authenticator app not yet confirmed announces nothing", not of(own.gather(0.5), "securityChanged"))
    stack.api("POST", "/users/@me/totp/confirmation", {"code": totp(secret)}, holder["token"])
    # Turning two-factor sign-in on ends every other sign-in, so the first is heard by the one
    # that made it, as another tab of that device would hear it.
    heard(own, "confirming an authenticator app")
    challenge = stack.api("POST", "/auth/login", {"username": holder["name"], "password": PASSWORD})
    signed = stack.api("POST", "/auth/login/second-factor",
                       {"ticket": challenge["ticket"], "method": "totp", "code": totp(secret, 1)})
    other = stack.events(signed["sessionToken"])
    other.gather(0.5)
    check("the other sign-in reads the app", security(signed["sessionToken"]).get("totp") is True)

    codes = stack.api("POST", "/users/@me/recovery-codes", {}, holder["token"])["codes"]
    heard(other, "new recovery codes")
    challenge = stack.api("POST", "/auth/login", {"username": holder["name"], "password": PASSWORD})
    stack.api("POST", "/auth/login/second-factor",
              {"ticket": challenge["ticket"], "method": "recoveryCode", "code": codes[0]})
    heard(other, "a recovery code spent signing in")
    remaining = security(signed["sessionToken"]).get("recoveryCodesRemaining")
    check("which a fresh read counts", remaining == len(codes) - 1, (remaining, len(codes)))

    stack.api("DELETE", "/users/@me/totp", token=holder["token"])
    heard(other, "removing the authenticator app")
    check("which a fresh read shows", security(signed["sessionToken"]).get("totp") is False)

    own.gather(0.3)
    stack.api("PUT", "/users/@me/password", {"oldPassword": PASSWORD, "newPassword": PASSWORD + "!"},
              holder["token"])
    # A password change ends every other sign-in, as `sign_ins` checks.
    heard(own, "a password change")


def patches_that_change_nothing(world: World, check: Checks) -> None:
    say("patches that change nothing: an empty one, or one naming only fields the server does not know or keeps")
    stack = world.stack
    owner = world.owner["token"]
    stack.command("admin", "grant", world.owner["name"])
    channel = world.channel("unchanged")
    sent = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(days=1)
    made = {
        "an admin role": world.as_owner("POST", "/admin/roles", {"name": f"Same{world.run}", "permissions": []}),
        "a report category": world.as_owner("POST", "/admin/report-categories", {"name": f"Same{world.run}"}),
        "a newsletter post": world.as_owner("POST", "/admin/newsletter/posts", {"subject": "Same", "body": "Same"}),
        "a role": world.as_owner("POST", f"/communities/{world.community}/roles", {"name": "Same", "permissions": []}),
        "a category": world.as_owner("POST", f"/communities/{world.community}/categories",
                                     {"name": "Same", "sortIndex": 1}),
        "a message": world.as_owner("POST", f"/channels/{channel}/messages", {"content": "same", "attachments": []}),
        "an invite": world.as_owner("POST", f"/communities/{world.community}/invites", {}),
        "a bot": world.as_owner("POST", "/users/@me/bots", {"name": f"samebot{world.run}"})["bot"],
        "a scheduled message": world.as_owner("POST", f"/channels/{channel}/scheduled-messages",
                                              {"content": "later", "attachments": [],
                                               "sendAt": sent.strftime("%Y-%m-%dT%H:%M:%SZ")}),
    }
    paths = {
        "the federation settings": "/admin/federation",
        "the deployment settings": "/admin/settings",
        "the deployment profile": "/deployment",
        "a community": f"/communities/{world.community}",
        "a membership": f"/communities/{world.community}/members/@me",
        "a profile": "/users/@me",
        "the preferences": "/users/@me/preferences",
        "a channel": f"/channels/{channel}",
        "an admin role": f"/admin/roles/{made['an admin role']['id']}",
        "a report category": f"/admin/report-categories/{made['a report category']['id']}",
        "a newsletter post": f"/admin/newsletter/posts/{made['a newsletter post']['id']}",
        "a role": f"/roles/{made['a role']['id']}",
        "a category": f"/categories/{made['a category']['id']}",
        "a message": f"/messages/{made['a message']['id']}",
        "an invite": f"/invites/{made['an invite'].get('code') or made['an invite'].get('id')}",
        "a bot": f"/bots/{made['a bot']['id']}",
        "a scheduled message": f"/users/@me/scheduled-messages/{made['a scheduled message']['id']}",
        "a voice server": f"/voice-servers/{world.as_owner('GET', '/voice-servers')['data'][0]['id']}",
    }
    for what, path in paths.items():
        for body in ({}, {"aFieldNoServerKnows": True}):
            status, text = stack.request("PATCH", path, body, owner)
            check(f"{what} patched with {json.dumps(body)} is answered", status == 200, (status, text[:300]))
    # A permanent field is one the update request does not list, so it is ignored as an unknown
    # one is: answered with the record as it stands, and unchanged when read afresh.
    permanent = {
        "a profile's name": (paths["a profile"], "name", f"renamed{world.run}"),
        "a bot's name": (f"/users/{made['a bot']['id']}", "name", f"renamedbot{world.run}"),
        "a channel's community": (paths["a channel"], "community", str(uuid.uuid4())),
        "a channel's type": (paths["a channel"], "ty", "voice"),
        "a message's files": (paths["a message"], "attachments", [str(uuid.uuid4())]),
    }
    for what, (path, field, value) in permanent.items():
        before = world.as_owner("GET", path)
        before = before.get("data", before)
        check(f"{what} is held before it is patched", field in before and before[field] != value, before)
        status, text = stack.request("PATCH", path, {field: value}, owner)
        answered = json.loads(text) if status == 200 else {}
        check(f"{what} patched is answered with the record as it stands",
              status == 200 and answered.get(field) == before[field], (status, text[:300]))
        after = world.as_owner("GET", path)
        after = after.get("data", after)
        check(f"{what} patched is unchanged", after.get(field) == before[field], (before[field], after.get(field)))
    # The scenarios after this one count the jobs that post scheduled messages.
    check("the scheduled message is deleted",
          stack.status("DELETE", paths["a scheduled message"], token=owner) == 204)
    stack.command("admin", "revoke", world.owner["name"])


class NoRedirects(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def redirected_to(url: str) -> str:
    """Where `url` sends the browser, as a browser would be sent: the stand-in provider over TLS
    from the development authority, and the chat server's callback."""
    opener = urllib.request.build_opener(
        NoRedirects, urllib.request.HTTPSHandler(context=ssl.create_default_context(cafile=str(dev_ca.CA))))
    try:
        with opener.open(url, timeout=15) as response:
            raise Failed(f"{url} answered {response.status}, not a redirect")
    except urllib.error.HTTPError as error:
        if error.code not in (302, 303):
            raise Failed(f"{url} answered {error.code}: {error.read()[:300]!r}")
        return error.headers["location"]


def provider_flow(stack: Deployment, provider: str, purpose: str, token: str | None = None) -> tuple[int, dict, str, str]:
    """Runs a flow through the stand-in as the web client and the browser would: starts it, follows
    the provider and the callback, and claims what came back. Answers the claim's status and body,
    the flow's id, and its verifier."""
    verifier = base64.urlsafe_b64encode(uuid.uuid4().bytes * 2).rstrip(b"=").decode()
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
    started = stack.api("POST", "/auth/identity-provider-flows",
                        {"provider": provider, "purpose": purpose, "codeChallenge": challenge}, token)
    back = redirected_to(redirected_to(started["authorizeUrl"]))
    returned = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(back).fragment))
    status, text = stack.request("POST", f"/auth/identity-provider-flows/{returned['flow']}/claim",
                                 {"codeVerifier": verifier, "code": returned["code"]}, token)
    return status, json.loads(text) if text else {}, returned["flow"], verifier


def back_channel_logout(stack: Deployment, token: str) -> int:
    data = urllib.parse.urlencode({"logout_token": token}).encode()
    request = urllib.request.Request(f"{stack.base}/auth/oidc/back-channel-logout", data=data, method="POST",
                                     headers={"content-type": "application/x-www-form-urlencoded"})
    try:
        with urllib.request.urlopen(request, timeout=15) as response:
            return response.status
    except urllib.error.HTTPError as error:
        return error.code


def identity_providers(world: World, check: Checks) -> None:
    say("identity providers: signing in through one, its logouts, and its links")
    stack = world.stack
    with oidc_provider_stand_in.Provider(OIDC_PORT) as idp:
        secret = stack.work / f"idp-secret-{world.run}"
        secret.write_text(idp.client_secret)
        name = f"Stand-in {world.run}"
        stack.command("identity-providers", "add", name, "--issuer", idp.issuer, "--client-id", idp.client_id,
                      "--client-secret-file", str(secret))
        offered = [p for p in stack.api("GET", "/auth/methods")["identityProviders"] if p["name"] == name]
        check("the sign-in screen offers the provider an operator added", len(offered) == 1, offered)
        provider = offered[0]["id"]
        sub, username = f"sub-{world.run}", f"idp{world.run}"

        idp.sign_in_next(sub=sub, amr=["pwd"], sid="first", preferred_username=username, name="Provider Person")
        status, claimed, flow, verifier = provider_flow(stack, provider, "signIn")
        check("a first sign-in offers an account", claimed.get("outcome") == "accountRequired", claimed)
        check("named as the provider names them", claimed.get("suggestedName") == username, claimed)
        made = stack.api("POST", f"/auth/identity-provider-flows/{flow}/account",
                         {"codeVerifier": verifier, "name": username})
        first = {"token": made["sessionToken"], "refresh": made["refreshToken"]}
        account = made["userId"]
        check("and makes it", stack.status("POST", f"/auth/identity-provider-flows/{flow}/account",
                                           {"codeVerifier": verifier, "name": username + "x"}) == 404)
        idp.sign_in_next(sub=sub, amr=["pwd"], sid="second")
        status, claimed, _, _ = provider_flow(stack, provider, "signIn")
        check("the same identity signs into the same account",
              claimed.get("outcome") == "signedIn" and claimed.get("userId") == account, claimed)
        second = {"token": claimed["sessionToken"], "refresh": claimed["refreshToken"]}
        first_stream, second_stream = stack.events(first["token"]), stack.events(second["token"])
        first_stream.gather(0.3)
        second_stream.gather(0.3)

        logout = idp.logout_token(sid="first")
        check("a back-channel logout naming a session is taken", back_channel_logout(stack, logout) == 200)
        first_stream.gather(1.0)
        second_stream.gather(0.2)
        check("and closes that sign-in's stream", first_stream.closed == 4401, first_stream.closed)
        check("and its refresh token gives no session",
              stack.status("POST", "/auth/token-refresh", {"refreshToken": first["refresh"]}) == 401)
        check("but leaves the provider's other session", second_stream.closed is None, second_stream.closed)
        check("a logout token used again is refused", back_channel_logout(stack, logout) == 400)
        forged = idp.logout_token(sid="second", iss="https://elsewhere.localhost")
        check("as is one from an issuer the server does not know", back_channel_logout(stack, forged) == 400)
        nonce = idp.logout_token(sid="second", nonce="n")
        check("and an ID token passed off as one", back_channel_logout(stack, nonce) == 400)
        typed = idp.logout_token(sid="second", typ="JWT")
        check("and a token typed as something other than a logout", back_channel_logout(stack, typed) == 400)
        header, _, signature = idp.logout_token(sid="first").split(".")
        payload = base64.urlsafe_b64encode(json.dumps(
            {"iss": idp.issuer, "aud": idp.client_id, "iat": int(time.time()), "jti": "tampered",
             "events": {oidc_provider_stand_in.LOGOUT_EVENT: {}}, "sid": "second"}).encode()).rstrip(b"=").decode()
        check("and one whose claims were changed after signing",
              back_channel_logout(stack, f"{header}.{payload}.{signature}") == 400)
        second_stream.gather(0.3)
        check("which leaves the session it named", second_stream.closed is None, second_stream.closed)

        security = stack.api("GET", "/users/@me/security", token=second["token"])
        check("the account has no password", security.get("hasPassword") is False, security)
        identity = security["identities"][0]["id"]
        status, text = stack.request("DELETE", f"/users/@me/identities/{identity}", token=second["token"])
        check("its only way in cannot be unlinked", status == 409 and code_of(text) == "lastSignInMethod",
              (status, text))
        stack.api("PUT", "/users/@me/password", {"newPassword": PASSWORD}, second["token"])
        idp.sign_in_next(sub=sub, amr=["pwd"], sid="silent", auth_age=86400)
        status, claimed, _, _ = provider_flow(stack, provider, "signIn")
        refused = stack.status("DELETE", f"/users/@me/identities/{identity}", token=claimed.get("sessionToken"))
        check("a provider's silent sign-in from an old session there is no recent verification",
              status == 200 and refused == 403, (status, claimed, refused))
        password = world.sign_in(username)
        password_stream = stack.events(password["token"])
        idp.sign_in_next(sub=sub, amr=["pwd", "otp"], sid="third")
        status, claimed, _, _ = provider_flow(stack, provider, "signIn")
        third_stream = stack.events(claimed["sessionToken"])
        password_stream.gather(0.3)
        third_stream.gather(0.3)
        check("a sign-in that reports a second factor is signed in at once",
              claimed.get("status") == "signedIn", claimed)
        check("a logout naming only the person is taken",
              back_channel_logout(stack, idp.logout_token(sub=sub)) == 200)
        third_stream.gather(1.0)
        password_stream.gather(0.2)
        check("and ends every sign-in the provider made of them", third_stream.closed == 4401, third_stream.closed)
        check("but not the one made with their password", password_stream.closed is None, password_stream.closed)

        stale = world.sign_in(username)
        stack.sql(f"UPDATE refresh_token SET verified_at = now() - interval '1 day' WHERE \"user\" = '{account}'")
        refused = stack.status("DELETE", f"/users/@me/identities/{identity}", token=stale["token"])
        check("unlinking needs a recent verification", refused == 403, refused)
        idp.sign_in_next(sub=sub, amr=["pwd"], sid="again")
        status, claimed, _, _ = provider_flow(stack, provider, "reauthenticate", stale["token"])
        check("verifying again at the provider counts", claimed.get("outcome") == "reauthenticated", claimed)
        idp.sign_in_next(sub="someone-else", amr=["pwd"])
        status, claimed, _, _ = provider_flow(stack, provider, "reauthenticate", stale["token"])
        check("but not as someone else there", status == 401, (status, claimed))
        password_stream.gather(0.3)
        check("after which it unlinks",
              stack.status("DELETE", f"/users/@me/identities/{identity}", token=stale["token"]) == 204)
        check("and the account's other devices hear of it",
              bool(of(password_stream.gather(1.0), "securityChanged", user=account)))
        idp.sign_in_next(sub=sub, amr=["pwd"])
        status, claimed, _, _ = provider_flow(stack, provider, "signIn")
        check("and the identity signs that account in no more", claimed.get("outcome") == "accountRequired", claimed)

        linker = world.sign_in(world.member["name"])
        verifier = "w" * 43
        challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
        idp.sign_in_next(sub=f"member-{world.run}", amr=["pwd"])
        started = stack.api("POST", "/auth/identity-provider-flows",
                            {"provider": provider, "purpose": "link", "codeChallenge": challenge}, linker["token"])
        back = redirected_to(redirected_to(started["authorizeUrl"]))
        returned = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(back).fragment))
        stack.api("POST", "/auth/logout", {"refreshToken": linker["refresh"]}, linker["token"])
        status, _ = stack.request("POST", f"/auth/identity-provider-flows/{returned['flow']}/claim",
                                  {"codeVerifier": verifier, "code": returned["code"]}, world.member["token"])
        check("a link whose starting sign-in ended links nothing", status == 403, status)
        world.stream.gather(0.3)
        status, claimed, _, _ = provider_flow(stack, provider, "link", world.member["token"])
        check("one from a standing sign-in links", claimed.get("outcome") == "linked", claimed)
        check("and the member's devices hear of it",
              bool(of(world.stream.gather(1.0), "securityChanged", user=world.member["id"])))
        status, claimed, _, _ = provider_flow(stack, provider, "signIn")
        check("and that identity then signs the member in",
              claimed.get("userId") == world.member["id"], claimed)
        stack.command("admin", "grant", world.owner["name"])
        kept = stack.api("PATCH", f"/admin/identity-providers/{provider}",
                         {"issuer": "https://elsewhere.localhost"}, world.owner["token"])
        check("a patch naming a provider's issuer leaves it", kept.get("issuer") == idp.issuer, kept)
        kept = stack.api("PATCH", f"/admin/identity-providers/{provider}", {"clientId": "other"},
                         world.owner["token"])
        check("as does one naming its client id", kept.get("clientId") == idp.client_id, kept)
        stack.command("admin", "revoke", world.owner["name"])
        stack.sql(f"UPDATE user_identity SET issuer = 'https://elsewhere.localhost' "
                  f"WHERE provider = '{provider}' AND \"user\" = '{world.member['id']}'")
        idp.sign_in_next(sub=f"member-{world.run}", amr=["pwd"])
        status, claimed, _, _ = provider_flow(stack, provider, "signIn")
        check("a link made at another issuer than the provider's signs no one in",
              claimed.get("outcome") == "accountRequired", claimed)
        stack.sql(f"UPDATE user_identity SET issuer = '{idp.issuer}' "
                  f"WHERE provider = '{provider}' AND \"user\" = '{world.member['id']}'")

        stack.command("identity-providers", "set", name, "--enabled", "false")
        check("a disabled provider is offered no more",
              all(p["id"] != provider for p in stack.api("GET", "/auth/methods")["identityProviders"]))
        refused = stack.request("POST", "/auth/identity-provider-flows",
                                {"provider": provider, "purpose": "signIn", "codeChallenge": challenge})
        check("and starts no flow", refused[0] == 404 and code_of(refused[1]) == "identityProviderUnavailable", refused)
        stack.command("identity-providers", "remove", name)
        check("removing it lets its links go",
              eventually(lambda: stack.sql(
                  f"SELECT count(*) FROM user_identity WHERE provider = '{provider}'") == "0"))


def name_colours(world: World, check: Checks) -> None:
    say("name colours, from a community role and a deployment role")
    stack = world.stack
    outsider = world.account("outsider")
    tinted = world.as_owner("POST", f"/communities/{world.community}/roles",
                            {"name": "Tinted", "permissions": [], "hue": 200, "hoist": True})
    world.give(tinted["id"])
    got = world.stream.gather(1.0)
    check("a community role's hue reaches its members", bool(of(got, "role", id=tinted["id"], hue=200)), got)
    check("but no one outside the community reads it",
          stack.status("GET", f"/communities/{world.community}/roles", token=outsider["token"]) == 404)
    check("nor does it colour the member's name anywhere else",
          stack.api("GET", f"/users/{world.member['id']}", token=outsider["token"]).get("nameHue") is None)
    stack.command("admin", "grant", world.member["name"])
    world.stream.gather(0.5)
    staff = stack.api("POST", "/admin/roles", {"name": f"Staff{world.run}", "permissions": [], "hue": 120},
                      world.member["token"])["id"]
    stack.api("PUT", f"/admin/users/{world.owner['id']}/roles/{staff}", token=world.member["token"])
    got = world.stream.gather(1.0)
    check("giving a deployment role with a hue announces the holder's new name colour",
          bool(of(got, "user", id=world.owner["id"], nameHue=120)), got)
    check("which shows to someone who shares nothing with them",
          stack.api("GET", f"/users/{world.owner['id']}", token=outsider["token"]).get("nameHue") == 120)
    stack.api("DELETE", f"/admin/roles/{staff}", token=world.member["token"])
    got = world.stream.gather(1.0)
    check("deleting the role takes the colour away, announced",
          any("nameHue" in e and e["nameHue"] is None for e in of(got, "user", id=world.owner["id"]))
          and stack.api("GET", f"/users/{world.owner['id']}", token=outsider["token"]).get("nameHue") is None, got)
    stack.command("admin", "revoke", world.member["name"])
    world.stream.gather(0.5)

def nicknames(world: World, check: Checks) -> None:
    say("nicknames: choosing, losing Change nickname, clearing, and reporting")
    stack = world.stack
    community, member = world.community, world.member
    mine = f"/communities/{community}/members/@me"
    owner_stream = stack.events(world.owner["token"])
    owner_stream.gather(0.5)
    stack.api("PATCH", mine, {"nickname": "Aster"}, member["token"])
    got = owner_stream.gather(1.0)
    heard = of(got, "userCommunity", type="update", user=member["id"])
    check("a nickname chosen reaches the rest of the community",
          any(e.get("nickname") == "Aster" for e in heard), got)
    check("without the member's own list position", all("sortIndex" not in e for e in heard), heard)
    check("and reads back from the member's record",
          world.as_owner("GET", f"/communities/{community}/members/{member['id']}").get("nickname") == "Aster")
    stack.api("PATCH", mine, {"sortIndex": 7}, member["token"])
    check("a reorder alone tells the community nothing",
          not of(owner_stream.gather(1.0), "userCommunity", user=member["id"]))
    everyone = next(r for r in world.as_owner("GET", f"/communities/{community}/roles")["data"] if r["everyone"])
    kept = [p for p in everyone["permissions"] if p != "changeNickname"]
    world.as_owner("PATCH", f"/roles/{world.everyone}", {"permissions": kept})
    check("without Change nickname, a member cannot choose another",
          stack.status("PATCH", mine, {"nickname": "Bramble"}, member["token"]) == 403)
    check("but keeps the one they had",
          world.as_owner("GET", f"/communities/{community}/members/{member['id']}").get("nickname") == "Aster")
    check("and may clear their own",
          stack.status("DELETE", f"{mine}/nickname", token=member["token"]) == 204)
    check("which the community hears", any(
        "nickname" in e and e["nickname"] is None
        for e in of(owner_stream.gather(1.0), "userCommunity", type="update", user=member["id"])))
    world.as_owner("PATCH", f"/roles/{world.everyone}", {"permissions": kept + ["changeNickname"]})
    stack.api("PATCH", mine, {"nickname": "Aster"}, member["token"])
    world.as_owner("PATCH", mine, {"nickname": "Captain"})

    moderator = world.account("nickmod")
    invite = world.as_owner("POST", f"/communities/{community}/invites", {})
    stack.api("PUT", mine, {"inviteCode": invite.get("code") or invite.get("id")}, moderator["token"])
    clearers = world.role("Clearers", ["manageNicknames"])
    world.as_owner("PUT", f"/communities/{community}/members/{moderator['id']}/roles/{clearers}")
    check("without Manage nicknames, nobody clears another's",
          stack.status("DELETE", f"/communities/{community}/members/{moderator['id']}/nickname",
                       token=member["token"]) == 403)
    check("with it, a moderator clears a member's below them",
          stack.status("DELETE", f"/communities/{community}/members/{member['id']}/nickname",
                       token=moderator["token"]) == 204)
    check("and the member hears it", any(
        "nickname" in e and e["nickname"] is None
        for e in of(world.stream.gather(1.0), "userCommunity", type="update", user=member["id"])))
    check("but never the owner's",
          stack.status("DELETE", f"/communities/{community}/members/{world.owner['id']}/nickname",
                       token=moderator["token"]) == 403)
    check("nor may they choose one for someone else",
          stack.status("PATCH", f"/communities/{community}/members/{member['id']}", {"nickname": "X"},
                       token=moderator["token"]) in (404, 405))

    say("nicknames: reports and their review")
    stack.api("PATCH", mine, {"nickname": "Aster"}, member["token"])
    category = stack.api("GET", "/report-categories", token=world.owner["token"])["data"][0]["id"]
    reports = f"/communities/{community}/members/{member['id']}/nickname/reports"
    outsider = world.account("nickout")
    check("someone outside the community cannot report a nickname in it",
          stack.status("POST", reports, {"category": category}, outsider["token"]) == 404)
    check("nor can anyone report a member with none",
          stack.status("POST", f"/communities/{community}/members/{moderator['id']}/nickname/reports",
                       {"category": category}, world.owner["token"]) == 400)
    check("nor their own", stack.status("POST", reports, {"category": category}, member["token"]) == 400)
    check("a member reports another's", stack.status("POST", reports, {"category": category},
                                                     world.owner["token"]) == 201)
    check("once", stack.status("POST", reports, {"category": category}, world.owner["token"]) == 409)
    stack.command("admin", "grant", world.owner["name"])
    for permission in REVIEWING:
        stack.command("admin", "allow", permission)
    cases = world.as_owner("GET", "/admin/reports")
    case = next((c for c in cases["cases"] if c["kind"] == "nickname" and c["subject"] == member["id"]), None)
    check("the reviewer finds a nickname case", case is not None, cases["cases"])
    if case is None:
        return stop_reviewing(world)
    check("naming the community, which the page includes",
          case["community"] == community and any(c["id"] == community for c in cases["communities"]), case)
    check("and the nickname as reported", case["reports"][0].get("nickname") == "Aster", case["reports"])
    stack.api("PATCH", mine, {"nickname": "Aster Again"}, member["token"])
    world.stream.gather(0.5)
    check("clearing is for nickname cases alone",
          stack.status("POST", f"/admin/reports/{case['id']}/resolution", {"deleteMessage": True},
                       world.owner["token"]) == 400)
    resolved = world.as_owner("POST", f"/admin/reports/{case['id']}/resolution",
                              {"clearNickname": True, "warn": "Please choose a kinder nickname."})
    outcome = resolved["cases"][0]
    check("resolving it clears the nickname standing now",
          outcome["resolution"]["clearedNickname"] and stack.api(
              "GET", f"/communities/{community}/members/{member['id']}", token=member["token"]
          ).get("nickname") is None, outcome)
    check("which the member hears", any(
        "nickname" in e and e["nickname"] is None
        for e in of(world.stream.gather(1.0), "userCommunity", type="update", user=member["id"])))
    dms = stack.api("GET", "/users/@me/dms", token=member["token"])
    warned = []
    for dm in (dms["data"] if isinstance(dms, dict) else dms):
        read = stack.api("GET", f"/channels/{dm['id']}/messages", token=member["token"])
        warned += [m for m in (read["data"] if isinstance(read, dict) else read) if m.get("kind") == "warning"]
    check("and the warning names the nickname and its community",
          any((m.get("warning") or {}).get("nickname", {}).get("nickname") == "Aster" and
              m["warning"]["nickname"]["community"] == community for m in warned), warned)
    check("coming from the system account, not the reviewer",
          bool(warned) and all(m["author"] != world.owner["id"] for m in warned), warned)
    stop_reviewing(world)


# What reviewing a nickname case and acting on it take, beyond the top deployment role.
REVIEWING = ["reviewReports", "removeContent"]

# The deployment permissions given deliberately, which `admin grant` alone never gives. Moderate
# any community comes first, since denying Remove content while it is allowed is refused.
MODERATION = ["moderateCommunities", "reviewReports", "removeContent", "banUsers", "messageAnyUser"]


def read_url(url: str) -> tuple[int, bytes]:
    """Reads `url` without credentials, as anyone holding it could."""
    try:
        with urllib.request.urlopen(url, timeout=15) as response:
            return response.status, response.read()
    except urllib.error.HTTPError as error:
        return error.code, b""


def evidence(world: World, check: Checks) -> None:
    say("the files of deleted messages and removed attachments are kept for reviewers alone")
    stack, member = world.stack, world.member
    channel = world.channel("evidence")
    category = stack.api("GET", "/report-categories", token=world.owner["token"])["data"][0]["id"]

    def upload(body: bytes) -> dict:
        handle = stack.api("POST", "/attachments", {"fileName": "kept.txt", "mimeType": "text/plain",
                                                    "byteSize": len(body)}, member["token"])
        put = urllib.request.Request(handle["uploadUrl"], data=body, method="PUT",
                                     headers={"content-type": "text/plain"})
        urllib.request.urlopen(put, timeout=15).close()
        return stack.api("POST", f"/attachments/{handle['id']}/confirm", token=member["token"])

    def post(attachments: list[str]) -> str:
        posted = stack.api("POST", f"/channels/{channel}/messages",
                           {"content": "kept", "attachments": attachments}, member["token"])["id"]
        stack.api("POST", f"/messages/{posted}/reports", {"category": category}, world.owner["token"])
        return posted

    deleted_file = upload(b"deleted message's file")
    deleted = post([deleted_file["id"]])
    removed_file, kept_file = upload(b"removed file"), upload(b"file that stays")
    edited = post([removed_file["id"], kept_file["id"]])
    stack.api("DELETE", f"/messages/{deleted}", token=member["token"])
    stack.api("DELETE", f"/messages/{edited}/attachments/{removed_file['id']}", token=member["token"])
    check("its uploader no longer reads a deleted message's file",
          stack.status("GET", f"/attachments/{deleted_file['id']}", token=member["token"]) == 404)
    check("nor one they took off its message",
          stack.status("GET", f"/attachments/{removed_file['id']}", token=member["token"]) == 404)
    check("the public read path soon stops serving either",
          soon(lambda: read_url(deleted_file["downloadUrl"])[0] in (403, 404)
               and read_url(removed_file["downloadUrl"])[0] in (403, 404), 20))
    check("while the file that stays is still served", read_url(kept_file["downloadUrl"]) == (200, b"file that stays"))
    check("nor may a new message take kept evidence up",
          stack.status("POST", f"/channels/{channel}/messages",
                       {"content": "again", "attachments": [deleted_file["id"]]}, member["token"]) == 400)

    reviewer = world.account("evidencereviewer")
    for permission in MODERATION:
        stack.command("admin", "deny", permission)
    stack.command("admin", "grant", reviewer["name"])
    stack.command("admin", "allow", "reviewReports")
    try:
        page = stack.api("GET", "/admin/reports?limit=50", token=reviewer["token"])
        files = {a["id"]: a for a in page["attachments"]}
        messages = {m["message"]["id"]: m for m in page["messages"]}
        check("a reviewer reads the deleted message's file at a signed URL",
              deleted_file["id"] in files
              and read_url(files[deleted_file["id"]]["downloadUrl"]) == (200, b"deleted message's file"), files)
        check("and the file taken off the reported message, which the case names",
              removed_file["id"] in messages.get(edited, {}).get("removedAttachments", [])
              and removed_file["id"] in files
              and read_url(files[removed_file["id"]]["downloadUrl"]) == (200, b"removed file"), messages.get(edited))
        signed = files.get(deleted_file["id"], {}).get("downloadUrl", "")
        stack.command("attachments", "purge", "--message", deleted)
        page = stack.api("GET", "/admin/reports?limit=50", token=reviewer["token"])
        check("purging from the terminal deletes it outright",
              deleted_file["id"] not in {a["id"] for a in page["attachments"]}
              and (not signed or read_url(signed)[0] in (403, 404)))
        log = stack.api("GET", "/admin/moderation-log", token=reviewer["token"])["data"]
        check("and the moderation log records it, with no account as its actor",
              any(e["action"] == "purgeAttachment" and e.get("actor") is None for e in log), log[:3])
        try:
            stack.command("attachments", "purge", "--attachment", kept_file["id"])
            refused = False
        except Failed:
            refused = True
        check("the terminal refuses to purge a file a message still holds", refused)
    finally:
        stop_review_powers(world, reviewer)


def review_powers(world: World, check: Checks) -> None:
    say("reviewing reports: what each deployment permission allows on its own")
    stack = world.stack
    reported = world.channel("reported")
    category = stack.api("GET", "/report-categories", token=world.owner["token"])["data"][0]["id"]

    def report(content: str) -> str:
        posted = stack.api("POST", f"/channels/{reported}/messages", {"content": content, "attachments": []},
                           world.member["token"])["id"]
        stack.api("POST", f"/messages/{posted}/reports", {"category": category}, world.owner["token"])
        return posted

    first, second = report("first reportable thing"), report("second reportable thing")
    reviewer = world.account("reviewer")
    for permission in MODERATION:
        stack.command("admin", "deny", permission)
    stack.command("admin", "grant", reviewer["name"])
    stack.command("admin", "allow", "reviewReports")

    def status(method: str, path: str, body: dict | None = None) -> int:
        return stack.status(method, path, body, reviewer["token"])

    def case_of(message: str) -> str | None:
        cases = stack.api("GET", "/admin/reports", token=reviewer["token"])["cases"]
        return next((c["id"] for c in cases if c.get("message") == message), None)

    case = case_of(first)
    check("Review reports alone reads the cases", case is not None)
    if case is None:
        return stop_review_powers(world, reviewer)
    resolution = f"/admin/reports/{case}/resolution"
    check("but deletes nothing without Remove content",
          status("POST", resolution, {"deleteMessage": True}) == 403)
    check("nor bans without Ban users", status("POST", resolution, {"ban": {}}) == 403)
    check("yet resolves a case with a warning",
          status("POST", resolution, {"warn": "Please keep it civil."}) == 200)
    dms = stack.api("GET", "/users/@me/dms", token=world.member["token"])
    warned = [m for dm in (dms["data"] if isinstance(dms, dict) else dms)
              for m in stack.api("GET", f"/channels/{dm['id']}/messages", token=world.member["token"])["data"]
              if m.get("kind") == "warning"]
    check("which reaches the person reported from the system account",
          bool(warned) and all(m["author"] != reviewer["id"] for m in warned), warned)
    check("and opens no DM of the reviewer's",
          not stack.api("GET", "/users/@me/dms", token=reviewer["token"])["data"])

    stack.command("admin", "allow", "removeContent")
    case = case_of(second)
    check("the reviewer cannot read the reported channel",
          status("GET", f"/channels/{reported}/messages") in (403, 404))
    world.stream.gather(0.5)
    check("yet Remove content deletes the reported message there",
          case is not None and status("POST", f"/admin/reports/{case}/resolution", {"deleteMessage": True}) == 200)
    check("which the channel hears", bool(of(world.stream.gather(1.0), "message", type="delete", id=second)))

    stack.command("admin", "deny", "removeContent")
    stack.command("admin", "allow", "banUsers")
    check("a ban that deletes messages takes Remove content besides Ban users",
          status("PUT", f"/admin/users/{world.member['id']}/ban", {"deleteMessagesSeconds": 3600}) == 403)

    check("View dashboard alone does not read the record of files sent in calls",
          status("GET", "/admin/file-transfers") == 403)
    stack.command("admin", "allow", "moderateCommunities")
    check("Moderate any community does", status("GET", "/admin/file-transfers") == 200)
    latency = "/admin/database-latency?range=oneHour"
    check("View dashboard reads the database's latency", status("GET", latency) == 200)
    check("which no one without a deployment role does",
          stack.status("GET", latency, token=world.member["token"]) == 403)
    access = stack.api("GET", "/users/@me/admin", token=reviewer["token"])
    check("and includes Remove content, which the caller is told",
          "removeContent" in access["permissions"] and any(
              i["permission"] == "moderateCommunities" and "removeContent" in i["includes"]
              for i in access["inclusions"]), access)
    try:
        stack.command("admin", "deny", "removeContent")
        refused = False
    except Failed:
        refused = True
    check("the terminal refuses to deny what an allowed permission includes", refused)
    stack.api("POST", f"/users/{reviewer['id']}/reports", {"category": category, "aspects": ["username"]},
              world.member["token"])
    cases = stack.api("GET", "/admin/reports", token=reviewer["token"])["cases"]
    check("a case about the reviewer is not among those they read",
          not any(c["subject"] == reviewer["id"] for c in cases), cases)
    bot = stack.api("POST", "/users/@me/bots", {"name": f"rbot{world.run}"}, reviewer["token"])["bot"]
    stack.api("POST", f"/users/{bot['id']}/reports", {"category": category, "aspects": ["username"]},
              world.member["token"])
    cases = stack.api("GET", "/admin/reports", token=reviewer["token"])["cases"]
    check("nor a case about the reviewer's own bot",
          not any(c["subject"] == bot["id"] for c in cases), cases)
    stop_review_powers(world, reviewer)


def ban_ranks(world: World, check: Checks) -> None:
    say("lifting and replacing a deployment ban ranks as banning does")
    stack, member = world.stack, world.member
    stack.command("admin", "grant", world.owner["name"])
    stack.command("admin", "allow", "banUsers")
    # Each role is made below the others, so Senior outranks Banners.
    senior_role = world.as_owner("POST", "/admin/roles", {"name": f"Senior{world.run}", "permissions": []})["id"]
    banners = world.as_owner("POST", "/admin/roles", {"name": f"Banners{world.run}", "permissions": ["banUsers"]})["id"]
    world.as_owner("PUT", f"/admin/users/{member['id']}/roles/{banners}")
    senior, plain = world.account("senior"), world.account("plain")
    world.as_owner("PUT", f"/admin/users/{senior['id']}/roles/{senior_role}")
    world.as_owner("PUT", f"/admin/users/{senior['id']}/ban", {"reason": "checking ranks"})
    world.as_owner("PUT", f"/admin/users/{plain['id']}/ban", {"reason": "checking ranks"})
    check("Ban users does not lift the ban of someone who outranks its holder",
          stack.status("DELETE", f"/admin/users/{senior['id']}/ban", token=member["token"]) == 403)
    check("nor replace it", stack.status("PUT", f"/admin/users/{senior['id']}/ban", {}, member["token"]) == 403)
    check("whose ban stands", stack.status("POST", "/auth/login",
                                           {"username": senior["name"], "password": PASSWORD}) == 403)
    check("but lifts one of someone ranked below",
          stack.status("DELETE", f"/admin/users/{plain['id']}/ban", token=member["token"]) == 204)
    world.as_owner("DELETE", f"/admin/users/{senior['id']}/ban")
    world.as_owner("DELETE", f"/admin/roles/{banners}")
    world.as_owner("DELETE", f"/admin/roles/{senior_role}")
    stack.command("admin", "deny", "banUsers")
    stack.command("admin", "revoke", world.owner["name"])


def banned_owners_bots(world: World, check: Checks) -> None:
    say("a ban from the deployment shuts out the banned person's bots until it is lifted")
    stack, member = world.stack, world.member
    stack.command("admin", "grant", world.owner["name"])
    stack.command("admin", "allow", "banUsers")
    bot_token = stack.api("POST", "/users/@me/bots", {"name": f"bot{world.run}"}, member["token"])["token"]
    check("the member's bot works", stack.status("GET", "/users/@me", token=bot_token) == 200)
    bot_stream = stack.events(bot_token)
    bot_stream.gather(0.5)
    world.as_owner("PUT", f"/admin/users/{member['id']}/ban", {"reason": "checking bots"})
    bot_stream.gather(1.0)
    check("banning its owner closes the bot's stream as banned", bot_stream.closed == 4410, bot_stream.closed)
    check("and refuses its token", stack.status("GET", "/users/@me", token=bot_token) == 401)
    world.as_owner("DELETE", f"/admin/users/{member['id']}/ban")
    check("lifting the ban restores it", stack.status("GET", "/users/@me", token=bot_token) == 200)
    bot_id = stack.api("GET", "/users/@me", token=bot_token)["id"]
    plain = world.as_owner("POST", "/admin/roles", {"name": f"Plain{world.run}", "permissions": []})["id"]
    check("a bot is given no deployment role",
          stack.status("PUT", f"/admin/users/{bot_id}/roles/{plain}", token=world.owner["token"]) == 400)
    check("and its token never opens the dashboard",
          stack.status("GET", "/admin/overview", token=bot_token) == 403)
    world.as_owner("DELETE", f"/admin/roles/{plain}")
    stack.command("admin", "deny", "banUsers")
    stack.command("admin", "revoke", world.owner["name"])


def deployment_ban_sign_ins(world: World, check: Checks) -> None:
    say("no sign-in, refresh, or bot token is made while a ban from the deployment stands, nor outlives it")
    stack = world.stack
    stack.command("admin", "grant", world.owner["name"])
    stack.command("admin", "allow", "banUsers")
    person = world.account("signbanned")
    second = world.sign_in(person["name"])
    made = stack.api("POST", "/users/@me/bots", {"name": f"sbbot{world.run}"}, person["token"])
    bot = made["bot"]["id"]
    whole = f"/admin/users/{person['id']}/ban"
    world.as_owner("PUT", whole, {"reason": "checking sign-ins"})
    refused = stack.request("POST", "/auth/login", {"username": person["name"], "password": PASSWORD})
    check("signing in is refused with deploymentBanned",
          refused[0] == 403 and code_of(refused[1]) == "deploymentBanned", refused)
    check("a refresh is refused as an unknown token",
          stack.status("POST", "/auth/token-refresh", {"refreshToken": second["refresh"]}) == 401)
    world.as_owner("DELETE", whole)
    check("lifting the ban revives no sign-in it ended",
          stack.status("POST", "/auth/token-refresh", {"refreshToken": second["refresh"]}) == 401
          and stack.status("GET", "/users/@me", token=person["token"]) == 401)
    again = world.sign_in(person["name"])
    check("and a new sign-in is made", stack.status("GET", "/users/@me", token=again["token"]) == 200)
    bot_ban = f"/admin/users/{bot}/ban"
    world.as_owner("PUT", bot_ban, {"reason": "checking tokens"})
    stack.api("POST", "/auth/reauthenticate", {"method": "password", "secret": PASSWORD}, again["token"])
    rotated = stack.request("POST", f"/bots/{bot}/token", token=again["token"])
    check("a banned bot is given no new token",
          rotated[0] == 403 and code_of(rotated[1]) == "deploymentBanned", rotated)
    check("and keeps the one it had, refused while the ban stands",
          stack.status("GET", "/users/@me", token=made["token"]) == 401)
    world.as_owner("DELETE", bot_ban)
    check("which works again once it is lifted", stack.status("GET", "/users/@me", token=made["token"]) == 200)
    renewed = stack.request("POST", f"/bots/{bot}/token", token=again["token"])
    check("and the bot may be given a new one", renewed[0] == 200, renewed)
    stack.command("admin", "deny", "banUsers")
    stack.command("admin", "revoke", world.owner["name"])


def bot_transfers(world: World, check: Checks) -> None:
    say("a bot changes hands only when its recipient accepts, and its old token ends then")
    stack = world.stack
    giver, heir = world.account("giver"), world.account("heir")
    made = stack.api("POST", "/users/@me/bots", {"name": f"tbot{world.run}"}, giver["token"])
    bot, old_token = made["bot"]["id"], made["token"]

    def stale() -> None:
        stack.sql(f"UPDATE refresh_token SET verified_at = now() - interval '1 day' WHERE \"user\" = '{giver['id']}'")

    stale()
    rotated = stack.request("POST", f"/bots/{bot}/token", token=giver["token"])
    check("issuing a bot a new token asks for a fresh verification",
          rotated[0] == 403 and code_of(rotated[1]) == "reauthenticationRequired", rotated)
    offered = stack.request("PUT", f"/bots/{bot}/transfer", {"owner": heir["id"]}, giver["token"])
    check("and so does offering it", offered[0] == 403 and code_of(offered[1]) == "reauthenticationRequired", offered)
    stack.api("POST", "/auth/reauthenticate", {"method": "password", "secret": PASSWORD}, giver["token"])
    stack.api("PUT", f"/bots/{bot}/transfer", {"owner": heir["id"]}, giver["token"])
    check("an offer leaves the bot with its owner",
          stack.api("GET", f"/users/{bot}", token=giver["token"])["botOwner"] == giver["id"])
    offers = stack.api("GET", "/users/@me/bot-transfers", token=heir["token"])["data"]
    check("the recipient finds the offer", any(o["bot"]["id"] == bot for o in offers), offers)
    stack.api("DELETE", f"/bots/{bot}/transfer", token=giver["token"])
    check("a withdrawn offer cannot be accepted",
          stack.status("POST", f"/bots/{bot}/transfer/acceptance", token=heir["token"]) == 404)
    stack.api("PUT", f"/bots/{bot}/transfer", {"owner": heir["id"]}, giver["token"])
    bot_stream = stack.events(old_token)
    bot_stream.gather(0.5)
    accepted = stack.api("POST", f"/bots/{bot}/transfer/acceptance", token=heir["token"])
    bot_stream.gather(1.0)
    check("accepting makes the recipient its owner", accepted["bot"]["botOwner"] == heir["id"], accepted["bot"])
    check("closes the stream its old token opened", bot_stream.closed == 4401, bot_stream.closed)
    check("refuses the old token", stack.status("GET", "/users/@me", token=old_token) == 401)
    check("and takes the new one", stack.status("GET", "/users/@me", token=accepted["token"]) == 200)
    check("and its old owner can no longer issue it a token",
          stack.status("POST", f"/bots/{bot}/token", token=giver["token"]) == 403)


def moderator_ranks(world: World, check: Checks) -> None:
    say("moderating the deployment reaches no one ranked at or above the moderator there")
    stack, member = world.stack, world.member
    stack.command("admin", "grant", world.owner["name"])
    stack.command("admin", "allow", "moderateCommunities")
    # Each role is made below the others, so Senior outranks Mods.
    senior_role = world.as_owner("POST", "/admin/roles", {"name": f"Senior{world.run}", "permissions": []})["id"]
    mods = world.as_owner("POST", "/admin/roles", {"name": f"Mods{world.run}",
                                                   "permissions": ["moderateCommunities"]})["id"]
    world.as_owner("PUT", f"/admin/users/{member['id']}/roles/{mods}")
    senior, plain = world.account("senior"), world.account("plain")
    for person in (senior, plain):
        invite = world.as_owner("POST", f"/communities/{world.community}/invites", {})
        stack.api("PUT", f"/communities/{world.community}/members/@me",
                  {"inviteCode": invite.get("code") or invite.get("id")}, person["token"])
    world.as_owner("PUT", f"/admin/users/{senior['id']}/roles/{senior_role}")
    channel = world.channel("ranked")

    def said(person: dict) -> str:
        return stack.api("POST", f"/channels/{channel}/messages", {"content": "hello", "attachments": []},
                         person["token"])["id"]

    check("a moderator does not delete the message of someone who outranks them on the deployment",
          stack.status("DELETE", f"/messages/{said(senior)}", token=member["token"]) == 403)
    check("nor remove them from a community",
          stack.status("DELETE", f"/communities/{world.community}/members/{senior['id']}",
                       token=member["token"]) == 403)
    check("but deletes the message of someone with no deployment role",
          stack.status("DELETE", f"/messages/{said(plain)}", token=member["token"]) == 204)
    world.as_owner("DELETE", f"/admin/users/{member['id']}/roles/{mods}")
    world.as_owner("DELETE", f"/admin/roles/{mods}")
    world.as_owner("DELETE", f"/admin/roles/{senior_role}")
    stack.command("admin", "deny", "moderateCommunities")
    stack.command("admin", "revoke", world.owner["name"])


def ban_deletions(world: World, check: Checks) -> None:
    say("a ban's deletion window reaches only channels the banner may view")
    stack, member = world.stack, world.member
    banners = world.role("Banners", ["banMembers", "manageMessages"])
    world.give(banners)
    target = world.account("target")
    invite = world.as_owner("POST", f"/communities/{world.community}/invites", {})
    stack.api("PUT", f"/communities/{world.community}/members/@me",
              {"inviteCode": invite.get("code") or invite.get("id")}, target["token"])
    hidden = world.channel("hidden-from-banners",
                           overrides=[{"role": banners, "allow": [], "deny": ["viewChannel"]}])
    shown = world.channel("seen-by-banners")

    def said(channel: str) -> str:
        return stack.api("POST", f"/channels/{channel}/messages",
                         {"content": "soon banned", "attachments": []}, target["token"])["id"]

    in_hidden, in_shown = said(hidden), said(shown)
    banned = stack.api("PUT", f"/communities/{world.community}/bans/{target['id']}",
                       {"deleteMessagesSeconds": 3600}, member["token"])
    # Their message where the banner may view it, and the message announcing they joined.
    check("the ban says how many of their messages go", banned.get("deletedMessages") == 2, banned)
    # The deletion is a job (`app::jobs`), done once the ban commits.
    check("the message where the banner may view is deleted, shortly after", eventually(
        lambda: stack.status("GET", f"/messages/{in_shown}", token=world.owner["token"]) == 404))
    check("the one in a channel hidden from the banner stays",
          stack.status("GET", f"/messages/{in_hidden}", token=world.owner["token"]) == 200)


def standing_bans(world: World, check: Checks) -> None:
    say("a ban dialog reads the ban standing on one person only while its reader may ban")
    stack, member = world.stack, world.member
    target = world.account("standing")
    one = f"/communities/{world.community}/bans/{target['id']}"
    check("without Ban members no one's ban is read", stack.status("GET", one, token=member["token"]) == 403)
    banners = world.role("StandingBanners", ["banMembers"])
    world.give(banners)
    check("with it, none standing reads as not found", stack.status("GET", one, token=member["token"]) == 404)
    world.as_owner("PUT", one, {"reason": "first"})
    check("a standing ban reads with its reason and banner",
          (lambda b: b.get("reason") == "first" and b.get("bannedBy") == world.owner["id"])(
              stack.api("GET", one, token=member["token"])))
    replaced = stack.request("PUT", one, {"reason": "second"}, member["token"])
    check("banning again replaces it", replaced[0] == 200, replaced)
    check("and the read shows the new one", stack.api("GET", one, token=member["token"]).get("reason") == "second")
    world.as_owner("DELETE", f"/communities/{world.community}/members/{member['id']}/roles/{banners}")
    check("losing Ban members ends the reading", stack.status("GET", one, token=member["token"]) == 403)
    world.as_owner("DELETE", one)

    stack.command("admin", "grant", world.owner["name"])
    stack.command("admin", "allow", "banUsers")
    whole = f"/admin/users/{target['id']}/ban"
    check("without Ban users no one's deployment ban is read",
          stack.status("GET", whole, token=member["token"]) == 403)
    deployment_banners = world.as_owner("POST", "/admin/roles",
                                        {"name": f"StandingBanners{world.run}", "permissions": ["banUsers"]})["id"]
    world.as_owner("PUT", f"/admin/users/{member['id']}/roles/{deployment_banners}")
    check("with it, none standing reads as not found", stack.status("GET", whole, token=member["token"]) == 404)
    world.as_owner("PUT", whole, {"reason": "everywhere"})
    check("a standing deployment ban reads with its reason",
          stack.api("GET", whole, token=member["token"]).get("reason") == "everywhere")
    world.as_owner("DELETE", f"/admin/users/{member['id']}/roles/{deployment_banners}")
    check("losing Ban users ends the reading", stack.status("GET", whole, token=member["token"]) == 403)
    world.as_owner("DELETE", whole)
    world.as_owner("DELETE", f"/admin/roles/{deployment_banners}")
    stack.command("admin", "deny", "banUsers")
    stack.command("admin", "revoke", world.owner["name"])


def system_account_bans(world: World, check: Checks) -> None:
    say("the deployment's system account is banned neither from a community nor from the deployment")
    stack, member = world.stack, world.member
    # Offering a bot to someone tells them by the system account, which makes it.
    giver, heir = world.account("sysgiver"), world.account("sysheir")
    bot = stack.api("POST", "/users/@me/bots", {"name": f"sysbot{world.run}"}, giver["token"])["bot"]["id"]
    stack.api("POST", "/auth/reauthenticate", {"method": "password", "secret": PASSWORD}, giver["token"])
    stack.api("PUT", f"/bots/{bot}/transfer", {"owner": heir["id"]}, giver["token"])
    stack.api("DELETE", f"/bots/{bot}/transfer", token=giver["token"])
    system = stack.sql('SELECT id FROM "user" WHERE system').strip()
    check("the deployment has its system account", bool(system), system)
    banners = world.role("SystemBanners", ["banMembers"])
    world.give(banners)
    refused = stack.request("PUT", f"/communities/{world.community}/bans/{system}", {}, member["token"])
    check("Ban members does not ban it from a community",
          refused[0] == 400 and code_of(refused[1]) == "validation", refused)
    check("and no ban of it is kept", stack.sql(
        f"SELECT count(*) FROM community_ban WHERE \"user\" = '{system}'").strip() == "0")
    stack.command("admin", "grant", world.owner["name"])
    stack.command("admin", "allow", "banUsers")
    refused = stack.request("PUT", f"/admin/users/{system}/ban", {}, world.owner["token"])
    check("nor does the deployment's administrator ban it from the deployment",
          refused[0] == 400 and code_of(refused[1]) == "validation", refused)
    stack.command("admin", "deny", "banUsers")
    stack.command("admin", "revoke", world.owner["name"])


def server_now(stack: Deployment) -> str:
    """The database's clock, which stamps join times, as an RFC 3339 instant."""
    return stack.sql("SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')").strip()


def bulk_ban_settled(stack: Deployment, ban: str, token: str) -> dict:
    """The bulk ban `ban` once its job has ended, or as it stands when it never does."""
    read: dict = {}

    def ended() -> bool:
        nonlocal read
        read = stack.api("GET", f"/bulk-bans/{ban}", token=token)
        return read.get("status") != "running"

    eventually(ended)
    return read


def community_bulk_bans(world: World, check: Checks) -> None:
    say("a bulk ban picks members by when they joined, bans as single bans would, and keeps both devices told")
    stack, member = world.stack, world.member
    start = server_now(stack)
    raiders = [world.recruit(f"raider{n}") for n in range(3)]
    window = f"/communities/{world.community}/bulk-ban-candidates?from={start}&include=users"
    check("a member without Ban members reads no preview",
          stack.status("GET", window, token=member["token"]) == 403)
    check("and bans no one", stack.status("POST", f"/communities/{world.community}/bulk-bans",
                                          {"users": [raiders[0]["id"]]}, member["token"]) == 403)
    banners = world.role("BulkBanners", ["banMembers"])
    world.give(banners)
    picked = stack.api("GET", window, token=member["token"])
    check("the preview names those who joined in the window, none passed over",
          sorted(c["user"] for c in picked["data"]) == sorted(r["id"] for r in raiders)
          and all(c.get("skip") is None for c in picked["data"]) and picked["nextCursor"] is None, picked)
    check("with their accounts sideloaded and the cap named",
          {u["id"] for u in picked["included"].get("users", [])} >= {r["id"] for r in raiders}
          and picked["maxAccounts"] == 1000, picked)
    everyone = stack.api("GET", f"/communities/{world.community}/bulk-ban-candidates?from=2000-01-01T00:00:00Z",
                         token=member["token"])["data"]
    skips = {c["user"]: c.get("skip") for c in everyone}
    check("a window from before the community says why the owner and the caller are passed over",
          skips.get(world.owner["id"]) == "owner" and skips.get(member["id"]) == "caller", skips)
    check("a deletion window takes Manage messages besides",
          stack.status("POST", f"/communities/{world.community}/bulk-bans",
                       {"users": [raiders[0]["id"]], "deleteMessagesSeconds": 3600}, member["token"]) == 403)
    check("and more than a thousand accounts are refused",
          stack.status("POST", f"/communities/{world.community}/bulk-bans",
                       {"users": [str(uuid.uuid4()) for _ in range(1001)]}, member["token"]) == 400)
    other_device = stack.events(member["token"])
    other_device.gather(0.5)
    raider_stream = stack.events(raiders[0]["token"])
    raider_stream.gather(0.5)
    world.stream.gather(0.2)
    status, text = stack.request("POST", f"/communities/{world.community}/bulk-bans",
                                 {"users": [r["id"] for r in raiders] + [world.owner["id"]],
                                  "reason": "raid"}, member["token"])
    begun = json.loads(text) if text else {}
    check("asking for it answers 202 with the bulk ban as it begins",
          status == 202 and begun.get("status") == "running" and begun.get("total") == 4, (status, text[:300]))
    ended = bulk_ban_settled(stack, begun["id"], member["token"])
    check("its job bans the raiders and passes over the owner",
          (ended["status"], ended["banned"], ended["skipped"]) == ("done", 3, 1), ended)
    check("only the one who asked can read it",
          stack.status("GET", f"/bulk-bans/{begun['id']}", token=world.owner["token"]) == 404)
    for name, stream in (("the device that asked", world.stream), ("another device open throughout", other_device)):
        stream.gather(1.0)
        heard = stream.events
        told = of(heard, "bulkBanChanged")
        check(f"{name} hears how it went, ending where a fresh read does",
              bool(told) and told[-1]["bulkBan"] == ended, told[-2:])
        banned_heard = {e["user"] for e in of(heard, "communityBan", type="create")}
        check(f"{name} hears each ban", banned_heard >= {r["id"] for r in raiders}, banned_heard)
    raider_stream.gather(1.0)
    check("a banned raider hears they left", bool(of(raider_stream.events, "userCommunity", type="delete",
                                                     community=world.community))
          or bool(of(raider_stream.events, "community", type="delete", id=world.community)),
          [e.get("serverEvent") for e in raider_stream.events][-5:])
    check("and can no longer read the community",
          stack.status("GET", f"/communities/{world.community}", token=raiders[0]["token"]) in (403, 404))
    bans = stack.api("GET", f"/communities/{world.community}/bans", token=member["token"])["data"]
    check("a fresh read of the bans names them, with the reason",
          {b["user"] for b in bans if b.get("reason") == "raid"} == {r["id"] for r in raiders}, bans)
    world.as_owner("DELETE", f"/communities/{world.community}/members/{member['id']}/roles/{banners}")
    check("losing Ban members takes the preview away",
          stack.status("GET", window, token=member["token"]) == 403)
    check("and the bulk ban", stack.status("POST", f"/communities/{world.community}/bulk-bans",
                                           {"users": [world.owner["id"]]}, member["token"]) == 403)


def deployment_bulk_bans(world: World, check: Checks) -> None:
    say("a bulk ban from the dashboard picks accounts by when they were made and bans them from the deployment")
    stack, member = world.stack, world.member
    start = server_now(stack)
    raiders = [world.account(f"made{n}") for n in range(2)]
    window = f"/admin/bulk-ban-candidates?from={start}&include=users"
    check("someone with no deployment permission reads no preview",
          stack.status("GET", window, token=member["token"]) == 403)
    stack.command("admin", "grant", world.owner["name"])
    stack.command("admin", "allow", "banUsers")
    picked = {c["user"]: c.get("skip") for c in world.as_owner("GET", window)["data"]}
    check("the preview names the accounts made in the window",
          all(picked.get(r["id"], "absent") is None for r in raiders), picked)
    owner_stream = stack.events(world.owner["token"])
    owner_stream.gather(0.5)
    status, text = stack.request("POST", "/admin/bulk-bans",
                                 {"users": [r["id"] for r in raiders] + [world.owner["id"]]},
                                 world.owner["token"])
    begun = json.loads(text) if text else {}
    check("asking for it answers 202", status == 202 and begun.get("community") is None, (status, text[:300]))
    ended = bulk_ban_settled(stack, begun["id"], world.owner["token"])
    check("its job bans them and passes over the caller",
          (ended["status"], ended["banned"], ended["skipped"]) == ("done", 2, 1), ended)
    told = of(owner_stream.gather(1.0), "bulkBanChanged")
    check("the caller's open device hears it end as a fresh read has it",
          bool(told) and told[-1]["bulkBan"] == ended, told[-2:])
    check("a banned account cannot sign in", all(
        stack.status("POST", "/auth/login", {"username": r["name"], "password": PASSWORD}) == 403 for r in raiders))
    for raider in raiders:
        world.as_owner("DELETE", f"/admin/users/{raider['id']}/ban")
    stack.command("admin", "deny", "banUsers")
    check("without Ban users the dashboard bans no one in bulk",
          stack.status("POST", "/admin/bulk-bans", {"users": [member["id"]]}, world.owner["token"]) == 403)
    stack.command("admin", "revoke", world.owner["name"])


def community_takedowns(world: World, check: Checks) -> None:
    say("taking a community down from the dashboard: deleted at once, its members banned, its contents erased")
    stack, member = world.stack, world.member
    stack.command("admin", "grant", world.owner["name"])
    stack.command("admin", "allow", "moderateCommunities")
    peer, mod = world.account("peer"), world.account("mod")
    # A second Administrator ranks with the owner, so the owner's ban passes over them.
    stack.command("admin", "grant", peer["name"])
    mods = world.as_owner("POST", "/admin/roles", {"name": f"Mods{world.run}",
                                                   "permissions": ["moderateCommunities"]})["id"]
    world.as_owner("PUT", f"/admin/users/{mod['id']}/roles/{mods}")
    invite = world.as_owner("POST", f"/communities/{world.community}/invites", {})
    stack.api("PUT", f"/communities/{world.community}/members/@me",
              {"inviteCode": invite.get("code") or invite.get("id")}, peer["token"])
    category = world.as_owner("POST", f"/communities/{world.community}/categories",
                              {"name": "doomed", "sortIndex": 1})["id"]
    general = world.channel("doomed-general", category=category)
    world.role("Doomed role")
    kept = stack.api("POST", f"/channels/{general}/messages", {"content": "reported", "attachments": []},
                     member["token"])["id"]
    report_category = stack.api("GET", "/report-categories", token=world.owner["token"])["data"][0]["id"]
    stack.api("POST", f"/messages/{kept}/reports", {"category": report_category}, world.owner["token"])
    erased = world.post(general, "erased with the community")
    stack.api("PUT", f"/messages/{erased}/reactions/%F0%9F%91%8D/@me", token=member["token"])
    reply = stack.api("POST", f"/messages/{erased}/thread/messages",
                      {"content": "a reply erased with its thread", "attachments": [], "echoToParent": True},
                      member["token"])
    thread = reply["channelId"]
    body = b"a file erased with its message"
    handle = stack.api("POST", "/attachments", {"fileName": "erased.txt", "mimeType": "text/plain",
                                                "byteSize": len(body)}, member["token"])
    urllib.request.urlopen(urllib.request.Request(handle["uploadUrl"], data=body, method="PUT",
                                                  headers={"content-type": "text/plain"}), timeout=15).close()
    erased_file = stack.api("POST", f"/attachments/{handle['id']}/confirm", token=member["token"])
    stack.api("POST", f"/channels/{world.channel('doomed-other')}/messages",
              {"content": "a file", "attachments": [erased_file["id"]]}, member["token"])
    check("its file is served while it stands", read_url(erased_file["downloadUrl"]) == (200, body))
    check("Moderate any community alone counts whom a takedown reaches",
          stack.status("GET", f"/communities/{world.community}", token=mod["token"]) == 200
          and stack.status("GET", f"/admin/communities/{world.community}/reach", token=mod["token"]) == 200)
    check("but does not ban its members",
          stack.status("POST", f"/admin/communities/{world.community}/takedown",
                       {"erase": False, "banMembers": {}}, mod["token"]) == 403)
    check("and a member with no deployment permission counts nothing",
          stack.status("GET", f"/admin/communities/{world.community}/reach", token=member["token"]) == 403)
    stack.command("admin", "allow", "banUsers")
    reach = world.as_owner("GET", f"/admin/communities/{world.community}/reach")
    check("the count names its members, and those a ban by the caller reaches",
          reach == {"members": 3, "bannable": 1}, reach)
    taken = world.as_owner("POST", f"/admin/communities/{world.community}/takedown",
                           {"erase": True, "banMembers": {"reason": "checking takedowns"}})
    check("taking it down answers the same count", taken == {"members": 3, "bannedMembers": 1}, taken)
    gathered = world.stream.gather(2.0)
    check("its members hear it is deleted",
          bool(of(gathered, "community", type="delete", id=world.community)), gathered[-3:])
    check("it is gone at once", stack.status("GET", f"/communities/{world.community}",
                                             token=peer["token"]) == 404)
    check("its member is banned from the deployment shortly after", eventually(
        lambda: stack.status("POST", "/auth/login", {"username": member["name"], "password": PASSWORD}) == 403))
    world.stream.gather(1.0)
    # Banning ends their sign-ins before it announces the ban, so the stream closes as signed out.
    check("which closes their stream", world.stream.closed in (4401, 4410), world.stream.closed)
    check("the moderator and whoever ranks with them are passed over",
          stack.status("GET", "/users/@me", token=peer["token"]) == 200
          and stack.status("GET", "/users/@me", token=world.owner["token"]) == 200)

    def left(sql: str) -> int:
        return int(stack.sql(sql) or 0)

    community = f"'{world.community}'"
    check("its contents are erased but the message a report case is about", eventually(lambda: (
        left(f"SELECT count(*) FROM job WHERE kind = 'takeDownCommunity' AND key = '{world.community}'") == 0)))
    check("which stays, deleted", left(
        f"SELECT count(*) FROM message WHERE channel IN (SELECT id FROM channel WHERE community = {community})"
    ) == 1 and left(f"SELECT count(*) FROM message WHERE id = '{kept}' AND deleted_at IS NOT NULL") == 1)
    check("in the one channel that holds it",
          left(f"SELECT count(*) FROM channel WHERE community = {community}") == 1
          and left(f"SELECT count(*) FROM channel WHERE id = '{general}'") == 1)
    check("its thread and the file are gone, the file from storage too",
          left(f"SELECT count(*) FROM channel WHERE id = '{thread}'") == 0
          and left(f"SELECT count(*) FROM attachment WHERE id = '{erased_file['id']}'") == 0
          and read_url(erased_file["downloadUrl"])[0] in (403, 404))
    check("with no category, role, membership, invite, or reaction left", all(left(sql) == 0 for sql in (
        f"SELECT count(*) FROM category WHERE community = {community}",
        f"SELECT count(*) FROM community_role WHERE community = {community}",
        f"SELECT count(*) FROM community_user WHERE community = {community}",
        f"SELECT count(*) FROM invite WHERE community = {community}",
        f"SELECT count(*) FROM react WHERE message = '{erased}'",
    )))
    logged = {e["action"] for e in world.as_owner("GET", "/admin/moderation-log")["data"]
              if e.get("community") == world.community}
    check("the deletion and the erasure are in the moderation log",
          {"deleteCommunity", "eraseCommunity"} <= logged, logged)

    hidden = world.as_owner("POST", "/communities", {"name": f"Hidden {world.run}"})["id"]
    kept_channel = world.as_owner("POST", "/channels", {"name": "hidden", "ty": "text", "community": hidden,
                                                       "sortIndex": 1})["id"]
    world.post(kept_channel, "only hidden")
    taken = world.as_owner("POST", f"/admin/communities/{hidden}/takedown", {"erase": False})
    check("a takedown that only hides bans nobody", taken == {"members": 1, "bannedMembers": 0}, taken)
    still = left(f"SELECT count(*) FROM message WHERE channel = '{kept_channel}'")
    check("and keeps what it held, deleted",
          still == 1 and stack.status("GET", f"/communities/{hidden}", token=world.owner["token"]) == 404, still)
    check("a community already taken down is not found",
          stack.status("POST", f"/admin/communities/{hidden}/takedown", {"erase": True},
                       world.owner["token"]) == 404)
    world.as_owner("DELETE", f"/admin/users/{mod['id']}/roles/{mods}")
    world.as_owner("DELETE", f"/admin/roles/{mods}")
    world.as_owner("DELETE", f"/admin/users/{member['id']}/ban")
    stack.command("admin", "revoke", peer["name"])
    stack.command("admin", "deny", "banUsers")
    stack.command("admin", "deny", "moderateCommunities")
    stack.command("admin", "revoke", world.owner["name"])


def job_preview(world: World, check: Checks) -> None:
    say("the jobs preview takes View jobs")
    stack, member = world.stack, world.member
    check("a member without it is refused",
          stack.status("GET", "/admin/jobs", token=member["token"]) == 403)
    viewers = world.account("job-viewer")
    stack.command("admin", "grant", viewers["name"])
    shown = stack.api("GET", "/admin/jobs", token=viewers["token"])
    check("an administrator, who holds it, reads it", isinstance(shown.get("waitingCounts"), list), shown)
    check("and it names no job's payload",
          all("payload" not in job for job in shown.get("waiting", []) + shown.get("running", [])))
    stack.command("admin", "revoke", viewers["name"])
    check("once their role goes, they are refused again",
          stack.status("GET", "/admin/jobs", token=viewers["token"]) == 403)


def dm_reads(world: World, check: Checks) -> None:
    say("a deployment moderator's every read of a DM they are not in is logged")
    stack, member = world.stack, world.member
    made = stack.api("POST", "/users/@me/dms", {"recipients": [world.owner["id"]]}, member["token"])
    dm = made.get("id") or made["data"]["id"]
    secret = stack.api("POST", f"/channels/{dm}/messages", {"content": "between us", "attachments": []},
                       member["token"])["id"]
    thumbs = "%F0%9F%91%8D"
    stack.api("PUT", f"/messages/{secret}/reactions/{thumbs}/@me", token=member["token"])
    links = world.channel("links")
    world.post(links, f"see https://localhost/dms/{dm}/messages/{secret}")
    watcher = world.account("watcher")
    stack.command("admin", "grant", watcher["name"])
    stack.command("admin", "allow", "moderateCommunities")

    def logged() -> int:
        entries = stack.api("GET", "/admin/moderation-log?limit=100", token=watcher["token"])["data"]
        return sum(1 for e in entries if e.get("action") == "readDm" and e.get("channel") == dm)

    before = logged()
    read = stack.api("GET", f"/channels/{links}/messages?include=linked", token=watcher["token"])
    check("a DM message sideloaded by a link reaches the moderator",
          any(m["id"] == secret for m in read.get("included", {}).get("messages", [])), read.get("included"))
    check("and the reading is logged, once", logged() == before + 1)
    status = stack.status("GET", f"/messages/{secret}/reactions/{thumbs}", token=watcher["token"])
    check("reading who reacted in it is logged too", status == 200 and logged() == before + 2, status)
    listed = stack.status("GET", f"/admin/users/{member['id']}/dms", token=watcher["token"])
    entries = stack.api("GET", "/admin/moderation-log?limit=100", token=watcher["token"])["data"]
    check("listing someone's DMs is logged, naming them", listed == 200 and any(
        e.get("action") == "listDms" and e.get("subject") == member["id"] for e in entries), listed)
    check("while what reads no content finds no DM",
          stack.status("GET", f"/channels/{dm}/read-states/@me", token=watcher["token"]) == 404
          and stack.status("GET", f"/channels/{dm}/presence", token=watcher["token"]) == 404)
    stack.command("admin", "deny", "moderateCommunities")
    stack.command("admin", "revoke", watcher["name"])


def group_dm_moderators(world: World, check: Checks) -> None:
    say("a deployment moderator reads a group DM and does not join or reshape it")
    stack, member = world.stack, world.member
    third = world.account("third")
    invite = world.as_owner("POST", f"/communities/{world.community}/invites", {})
    stack.api("PUT", f"/communities/{world.community}/members/@me",
              {"inviteCode": invite.get("code") or invite.get("id")}, third["token"])
    made = stack.api("POST", "/users/@me/dms", {"recipients": [world.owner["id"], third["id"]]}, member["token"])
    group = made.get("id") or made["data"]["id"]
    watcher = world.account("watcher")
    stack.command("admin", "grant", watcher["name"])
    stack.command("admin", "allow", "moderateCommunities")
    check("the moderator reads the group's messages",
          stack.status("GET", f"/channels/{group}/messages", token=watcher["token"]) == 200)
    check("but does not add themselves to it",
          stack.status("PUT", f"/channels/{group}/recipients/{watcher['id']}", token=watcher["token"]) == 404)
    check("nor anyone else",
          stack.status("PUT", f"/channels/{group}/recipients/{world.owner['id']}", token=watcher["token"]) == 404)
    check("nor post in it",
          stack.status("POST", f"/channels/{group}/messages", {"content": "hello", "attachments": []},
                       watcher["token"]) == 404)
    check("whose people stay as they were",
          len(stack.api("GET", f"/channels/{group}", token=member["token"])["recipients"]) == 3)
    stack.command("admin", "deny", "moderateCommunities")
    stack.command("admin", "revoke", watcher["name"])


def stop_review_powers(world: World, reviewer: dict) -> None:
    for permission in MODERATION:
        world.stack.command("admin", "deny", permission)
    world.stack.command("admin", "revoke", reviewer["name"])


def stop_reviewing(world: World) -> None:
    for permission in MODERATION:
        world.stack.command("admin", "deny", permission)
    world.stack.command("admin", "revoke", world.owner["name"])


WORD_FILTER_ID = "com.aspen-chat.wordfilter"
CALENDAR_ID = "com.aspen-chat.calendar"
BLACKJACK_ID = "com.aspen-chat.blackjack"


def example(name: str) -> Path:
    """An example plugin's manifest, its component built for `wasm32-wasip2` first."""
    directory = REPO / "plugins" / name
    built = subprocess.run(
        ["cargo", "build", "--release", "--target", "wasm32-wasip2"],
        cwd=directory, capture_output=True, text=True,
    )
    if built.returncode != 0:
        raise Failed(f"the example plugin {name} did not build (rustup target add wasm32-wasip2?): {built.stderr[-800:]}")
    return directory / "aspen-plugin.json"


def word_filter() -> Path:
    return example("word_filter")


def start_plugin(world: World, manifest: Path, plugin: str) -> None:
    """Installs and turns on `plugin`, and waits for it to run. Each scenario that uses a plugin
    starts it itself, since `--shard` and `--only` may run it without the scenarios before it;
    installing one already installed upgrades it to the same version, keeping its settings."""
    world.stack.command("plugins", "install", str(manifest), "--yes")
    world.stack.command("plugins", "enable", plugin)
    running(world, plugin)


def running(world: World, plugin: str) -> None:
    """Waits for the chat server to run `plugin`, which it does once it has compiled its
    component: a while on a debug build, and longer for a larger plugin."""
    wait_for(f"{plugin} running", lambda: any(
        p["id"] == plugin for p in world.stack.api("GET", "/plugins", token=world.owner["token"])["data"]), 60)


def plugins(world: World, check: Checks) -> None:
    say("a plugin's notes, events, routes, settings, and account")
    stack = world.stack
    start_plugin(world, word_filter(), WORD_FILTER_ID)
    watched = world.channel("plugin-watched")
    world.stream.gather(0.5)
    turned_on = world.as_owner("PUT", f"/communities/{world.community}/plugins/{WORD_FILTER_ID}",
                               {"settings": {"watchWords": ["pineapple"], "words": ["durian"]},
                                "grant": ["viewChannel", "sendMessages"]})
    check("the owner turns it on", turned_on.get("enabled") is True, turned_on)
    got = world.stream.gather(1.0)
    check("its settings there do not reach a member without Manage plugins", not of(got, "communityPlugin"),
          [e["serverEvent"] for e in got])
    check("nor may the member read them",
          stack.status("GET", f"/communities/{world.community}/plugins", token=world.member["token"]) == 403)
    principal = next(p["principal"] for p in stack.api("GET", "/plugins", token=world.member["token"])["data"]
                     if p["id"] == WORD_FILTER_ID)
    check("its account joined the community",
          stack.status("GET", f"/communities/{world.community}/members/{principal}", token=world.owner["token"]) == 200)

    posted = world.post(watched, "pineapple on pizza")
    got = world.stream.gather(3.0)
    check("its note on a message reaches the member who reads it", bool(of(got, "messageAnnotation", message=posted)),
          [e["serverEvent"] for e in got])
    check("as does its event in the channel", bool(of(got, "pluginEvent", channel=watched)))
    count = f"/plugins/{WORD_FILTER_ID}/routes/channels/{watched}/count"
    check("its route answers the member about the channel", stack.status("GET", count, token=world.member["token"]) == 200)
    ballot = {"question": "Fruit?", "options": [{"label": "apple"}, {"label": "durian"}], "multipleChoice": False,
              "allowWriteIns": True, "anonymous": False, "durationSeconds": 3600}
    check("it decides a poll's answers as it decides a message, refusing what it would mask",
          stack.status("POST", f"/channels/{watched}/polls", ballot, world.owner["token"]) == 422)
    ballot["options"][1]["label"] = "pear"
    poll = world.as_owner("POST", f"/channels/{watched}/polls", ballot)["id"]
    check("and an answer written in",
          stack.status("POST", f"/polls/{poll}/write-ins", {"label": "durian"}, world.member["token"]) == 422)
    first = stack.api("POST", f"/messages/{world.post(watched, 'a thread to start')}/thread/messages",
                      {"content": "durian in the thread", "attachments": []}, world.member["token"])
    check("it decides the reply that makes a thread, where the thread will be",
          "durian" not in first["content"] and first["alteredBy"] == [WORD_FILTER_ID]
          and stack.status("GET", f"/channels/{first['channelId']}", token=world.member["token"]) == 200, first)

    world.as_owner("PUT", f"/channels/{watched}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(1.0)
    hidden = world.post(watched, "pineapple again")
    got = world.stream.gather(3.0)
    check("once the member loses the channel, its notes there stop reaching them",
          not of(got, "messageAnnotation", message=hidden), [e["serverEvent"] for e in got])
    check("and its events there", not of(got, "pluginEvent", channel=watched))
    check("its route no longer answers them about the channel",
          stack.status("GET", count, token=world.member["token"]) == 404)
    check("but still answers the owner", stack.status("GET", count, token=world.owner["token"]) == 200)
    check("nor can they read the note through the message",
          stack.status("GET", f"/messages/{hidden}?include=annotations", token=world.member["token"]) in (403, 404))

    def notes(message: str) -> list[dict]:
        read = stack.api("GET", f"/messages/{message}?include=annotations", token=world.owner["token"])
        return [n for n in read.get("included", {}).get("messageAnnotations", []) if n["kind"] == "watched"]

    note = notes(hidden)
    check("the owner reads its note on the message the member cannot see", len(note) == 1, note)
    dismiss = f"/plugins/{WORD_FILTER_ID}/routes/messages/{hidden}/annotations/watched"
    moderators = world.role("Message moderators", ["manageMessages"])
    world.give(moderators)
    world.stream.gather(1.0)
    check("a moderator who cannot see the channel cannot dismiss its note there",
          stack.status("DELETE", dismiss, token=world.member["token"]) == 404)
    check("which survives", notes(hidden) == note, notes(hidden))
    owner_stream = stack.events(world.owner["token"])
    owner_stream.gather(0.5)
    check("one who can see the channel dismisses it", stack.status("DELETE", dismiss, token=world.owner["token"]) == 204)
    got = owner_stream.gather(1.0)
    owner_stream.close()
    check("which is gone from the message", notes(hidden) == [])
    check("and its removal reaches who could read it",
          bool(of(got, "messageAnnotation", type="delete", id=note[0]["id"])), [e["serverEvent"] for e in got])
    check("but not the member, who cannot", not of(world.stream.gather(0.5), "messageAnnotation"))

    managers = world.role("Plugin managers", ["managePlugins"])
    world.give(managers)
    world.stream.gather(1.0)
    world.as_owner("PATCH", f"/communities/{world.community}/plugins/{WORD_FILTER_ID}", {"watchWords": ["kiwi"]})
    got = world.stream.gather(1.0)
    check("given Manage plugins, the member hears its settings change",
          bool(of(got, "communityPlugin", plugin=WORD_FILTER_ID)), [e["serverEvent"] for e in got])
    check("and may read them",
          stack.status("GET", f"/communities/{world.community}/plugins", token=world.member["token"]) == 200)

    world.as_owner("DELETE", f"/communities/{world.community}/plugins/{WORD_FILTER_ID}")
    got = world.stream.gather(1.0)
    check("turning it off takes its account out",
          stack.status("GET", f"/communities/{world.community}/members/{principal}", token=world.owner["token"]) == 404)
    check("which the member hears", bool(of(got, "userCommunity", user=principal)), [e["serverEvent"] for e in got])
    stack.command("plugins", "disable", WORD_FILTER_ID)


def profile_annotations(world: World, check: Checks) -> None:
    say("a plugin's annotation of a person is shown only where the plugin runs, to those who share it")
    stack, member = world.stack, world.member
    start_plugin(world, word_filter(), WORD_FILTER_ID)
    listed = [p for p in stack.api("GET", "/plugins", token=member["token"])["data"] if p["id"] == WORD_FILTER_ID]
    check("the catalogue says a plugin not granted users.annotate notes nobody",
          len(listed) == 1 and listed[0].get("annotatesUsers") is False, listed)
    # No example plugin annotates people, so the grant and the row are written as a plugin's would
    # be.
    grant = f"UPDATE plugin SET granted = array_append(granted, 'users.annotate') WHERE id = '{WORD_FILTER_ID}'"
    ungrant = f"UPDATE plugin SET granted = array_remove(granted, 'users.annotate') WHERE id = '{WORD_FILTER_ID}'"
    stack.sql(grant)
    stack.sql("INSERT INTO user_annotation (id, plugin, \"user\", kind, severity, label) "
              f"VALUES (gen_random_uuid(), '{WORD_FILTER_ID}', '{member['id']}', 'checked', 'info', "
              "'{\"key\": \"checked\"}')")
    outsider = world.account("outsider")
    path = f"/users/{member['id']}/annotations"
    plugin_here = f"/communities/{world.community}/plugins/{WORD_FILTER_ID}"
    check("while no community they share runs the plugin, nobody reads it",
          stack.api("GET", path, token=world.owner["token"])["data"] == []
          and stack.api("GET", path, token=member["token"])["data"] == [])
    world.as_owner("PUT", plugin_here, {"settings": {"watchWords": [], "words": []}, "grant": []})
    check("once the community runs it, the person reads their own", len(stack.api("GET", path, token=member["token"])["data"]) == 1)
    check("and so does someone who shares that community with them",
          len(stack.api("GET", path, token=world.owner["token"])["data"]) == 1)
    check("but nobody else", stack.api("GET", path, token=outsider["token"])["data"] == [])
    world.as_owner("DELETE", plugin_here)
    check("once the community turns the plugin off, it is shown there no more",
          stack.api("GET", path, token=world.owner["token"])["data"] == []
          and stack.api("GET", path, token=member["token"])["data"] == [])
    world.as_owner("PUT", plugin_here, {"settings": {"watchWords": [], "words": []}, "grant": []})
    check("turned on again, it is read again", len(stack.api("GET", path, token=member["token"])["data"]) == 1)
    stack.sql(ungrant)
    check("nor where it runs once the plugin is no longer granted to note people",
          stack.api("GET", path, token=world.owner["token"])["data"] == []
          and stack.api("GET", path, token=member["token"])["data"] == [])
    stack.sql(grant)
    world.as_owner("DELETE", f"/communities/{world.community}/members/{member['id']}")
    check("nor to anyone they no longer share a community with",
          stack.api("GET", path, token=world.owner["token"])["data"] == [])
    world.as_owner("DELETE", plugin_here)
    stack.command("plugins", "disable", WORD_FILTER_ID)
    stack.sql(ungrant)
    stack.sql(f"DELETE FROM user_annotation WHERE \"user\" = '{member['id']}'")


def calendar_channels(world: World, check: Checks) -> None:
    say("a plugin's channel, its notices, its cards, and a private URL")
    stack = world.stack
    start_plugin(world, example("calendar"), CALENDAR_ID)
    announce = world.channel("announcements")
    world.as_owner("PUT", f"/communities/{world.community}/plugins/{CALENDAR_ID}",
                   {"settings": {"announceChannel": announce}, "grant": ["viewChannel", "sendMessages"]})
    calendar = world.as_owner("POST", "/channels", {
        "name": "events", "ty": "plugin", "pluginType": f"{CALENDAR_ID}:calendar",
        "community": world.community, "sortIndex": 3})["id"]
    events = f"/plugins/{CALENDAR_ID}/routes/calendars/{calendar}/events"
    check("a member reads the plugin's channel through its routes",
          stack.status("GET", events, token=world.member["token"]) == 200)
    check("but a channel of another kind holds no calendar",
          stack.status("GET", f"/plugins/{CALENDAR_ID}/routes/calendars/{announce}/events",
                       token=world.member["token"]) == 404)
    feed = stack.api("POST", f"/plugins/{CALENDAR_ID}/routes/calendars/{calendar}/feed", None,
                     world.member["token"])["path"]
    check("and follows their private URL without signing in",
          stack.status("GET", f"{stack.base}{feed}") == 200)
    soon = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 3600))
    world.as_owner("POST", events, {"title": "Planning", "start": soon})
    time.sleep(1.0)
    card = stack.api("GET", f"/channels/{announce}/messages?limit=1", token=world.owner["token"])["data"][0]
    press = f"/messages/{card['id']}/card/buttons/rsvp"
    check("the event's card is posted by the plugin's account", card.get("card") is not None, card)
    check("a member who reads it may press its button", stack.status("POST", press, token=world.member["token"]) == 200)

    # An event whose reminder falls due in a few seconds, which the member says they go to.
    later = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 600 + 8))
    world.as_owner("POST", events, {"title": "Soon", "start": later})
    time.sleep(0.5)
    soon_card = stack.api("GET", f"/channels/{announce}/messages?limit=1", token=world.owner["token"])["data"][0]
    stack.api("POST", f"/messages/{soon_card['id']}/card/buttons/rsvp", None, world.member["token"])
    owner_stream = stack.events(world.owner["token"])
    owner_stream.gather(0.2)

    world.as_owner("PUT", f"/channels/{calendar}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.as_owner("PUT", f"/channels/{announce}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.5)
    check("once they lose the plugin's channel, its routes answer them nothing of it",
          stack.status("GET", events, token=world.member["token"]) == 404)
    check("nor does their private URL", stack.status("GET", f"{stack.base}{feed}") == 404)
    check("nor may they press a card they can no longer read",
          stack.status("POST", press, token=world.member["token"]) in (403, 404))
    got = world.stream.gather(12.0)
    check("nor do its notices reach them, though they said they would go",
          not of(got, "pluginNotice"), [e["serverEvent"] for e in got])
    check("while someone who may still view it is told",
          bool(of(owner_stream.gather(1.0), "pluginNotice", channel=calendar)))
    world.as_owner("DELETE", f"/channels/{calendar}/overrides/{world.everyone}")
    world.as_owner("DELETE", f"/channels/{announce}/overrides/{world.everyone}")
    world.stream.gather(0.5)
    check("given the channel back, their private URL answers again",
          stack.status("GET", f"{stack.base}{feed}") == 200)
    # A route's actions reach only where its caller may look: hidden from the announcements, a
    # member's new event is kept, but the plugin's account posts no card there on their behalf.
    world.as_owner("PUT", f"/channels/{announce}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.5)
    latest = stack.api("GET", f"/channels/{announce}/messages?limit=1", token=world.owner["token"])["data"][0]["id"]
    added = stack.status("POST", events, {"title": "Unseen", "start": soon}, world.member["token"])
    time.sleep(0.5)
    still = stack.api("GET", f"/channels/{announce}/messages?limit=1", token=world.owner["token"])["data"][0]["id"]
    check("a member who cannot see where events are announced adds one, and no card is posted there for them",
          added == 201 and still == latest, added)
    world.as_owner("DELETE", f"/channels/{announce}/overrides/{world.everyone}")
    world.stream.gather(0.5)
    stack.command("admin", "grant", world.owner["name"])
    stack.command("admin", "allow", "banUsers")
    world.as_owner("PUT", f"/admin/users/{world.member['id']}/ban", {})
    check("banned from the deployment, their private URL answers nothing",
          stack.status("GET", f"{stack.base}{feed}") == 404)
    world.as_owner("DELETE", f"/admin/users/{world.member['id']}/ban")
    stack.command("admin", "deny", "banUsers")
    stack.command("admin", "revoke", world.owner["name"])

    # The ban ended the member's sign-ins; they sign in again to go on.
    member = world.sign_in(world.member["name"])["token"]
    # An event is deleted by whoever added it, or by someone who may manage messages.
    mine = stack.api("POST", events, {"title": "Mine", "start": soon}, member)["id"]
    owners = world.as_owner("POST", events, {"title": "Theirs", "start": soon})["id"]
    check("a member may not delete someone else's event",
          stack.status("DELETE", f"{events}/{owners}", token=member) == 403)

    def reminders() -> str:
        """How many jobs are the reminder of the member's event: the timer the plugin names
        `remind:<event>`, whose job the host keys by the plugin and that name."""
        return stack.sql("SELECT count(*) FROM job WHERE kind = 'firePluginTimer' "
                         f"AND key = '{CALENDAR_ID}/remind:{mine}'")

    check("an event to come has a reminder", reminders() == "1", reminders())
    check("but may delete their own",
          stack.status("DELETE", f"{events}/{mine}", token=member) == 204)
    check("and its reminder goes with it", reminders() == "0", reminders())
    # Deleting the calendar deletes the reminders set in it, with its events.
    check("an event's reminder is kept in the calendar's scope",
          stack.sql(f"SELECT count(*) FROM job WHERE kind = 'firePluginTimer' AND payload->>'scope' = '{calendar}'") != "0")
    world.as_owner("DELETE", f"/channels/{calendar}")
    # What a plugin kept in a deleted channel is forgotten by a job (`forgetPluginScope`).
    check("deleting the calendar deletes its reminders, shortly after", eventually(
        lambda: stack.sql(f"SELECT count(*) FROM job WHERE kind = 'firePluginTimer' AND payload->>'scope' = '{calendar}'") == "0"))
    stack.command("plugins", "disable", CALENDAR_ID)


def email(world: World, check: Checks) -> None:
    say("email: a shown address, the verification gate, and what a digest tells of")
    stack = world.stack
    member = world.member
    owner_stream = stack.events(world.owner["token"])
    owner_stream.gather(0.5)
    outsider = world.account("outsider")
    address = f"member.{world.run}@example.org"
    check("a fresh sign-in gives an address",
          stack.status("PUT", "/users/@me/email/address", {"address": address}, member["token"]) == 200)
    stack.api("PATCH", "/users/@me/email", {"shown": True}, member["token"])
    check("an unverified address is not shown, though the member chose to",
          stack.api("GET", f"/users/{member['id']}", token=outsider["token"]).get("publicEmail") is None)
    # The code goes to a mailbox no one reads here; the database stands in for typing it.
    stack.sql(f"UPDATE user_email SET verified_at = now() WHERE \"user\" = '{member['id']}'")
    stack.api("PATCH", "/users/@me/email", {"shown": False}, member["token"])
    owner_stream.gather(0.5)
    stack.api("PATCH", "/users/@me/email", {"shown": True}, member["token"])
    got = owner_stream.gather(1.0)
    check("showing a verified address announces it to those who share a community",
          bool(of(got, "user", id=member["id"], publicEmail=address)), got)
    check("and anyone reading the user sees it",
          stack.api("GET", f"/users/{member['id']}", token=outsider["token"]).get("publicEmail") == address)
    stack.api("PATCH", "/users/@me/email", {"shown": False}, member["token"])
    got = owner_stream.gather(1.0)
    check("hiding it announces that it is gone",
          any("publicEmail" in e and e["publicEmail"] is None for e in of(got, "user", id=member["id"])), got)
    check("and no read shows it",
          stack.api("GET", f"/users/{member['id']}", token=outsider["token"]).get("publicEmail") is None)
    check("someone else's address is not theirs to read",
          stack.status("GET", f"/users/{member['id']}/email", token=outsider["token"]) == 403)
    owner_stream.close()

    stack.api("PUT", "/users/@me/email/address", {"address": f"other.{world.run}@example.org"}, member["token"])
    world.stream.gather(0.5)
    stack.command("settings", "set", "--email-verification-required", "true")
    world.stream.gather(3.0)
    check("requiring verified addresses closes the stream of a member whose address is not",
          world.stream.closed == 4428, world.stream.closed)
    check("whose requests are refused but for verifying it",
          stack.status("GET", "/users/@me", token=member["token"]) == 403
          and stack.status("GET", "/users/@me/email", token=member["token"]) == 200)
    stack.sql(f"UPDATE user_email SET verified_at = now() WHERE \"user\" = '{member['id']}'")
    check("and once it is verified their session works again",
          stack.status("GET", "/users/@me", token=member["token"]) == 200)
    stream = stack.events(member["token"])
    stream.gather(0.5)
    stack.api("PUT", "/users/@me/email/address", {"address": f"third.{world.run}@example.org"}, member["token"])
    stream.gather(2.0)
    check("changing to an unverified address while verified ones are required closes their stream",
          stream.closed == 4428, stream.closed)
    stack.sql(f"UPDATE user_email SET verified_at = now() WHERE \"user\" = '{member['id']}'")
    stack.command("settings", "set", "--email-verification-required", "false")

    seen = world.channel("seen")
    hidden = world.channel("hidden")
    world.post(seen, "for the digest")
    world.post(hidden, "not for the member")
    world.as_owner("PUT", f"/channels/{hidden}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    stack.api("PATCH", "/users/@me/email", {"digest": True}, member["token"])
    stack.sql(f"UPDATE user_email SET digest_since = now() - interval '1 hour', digest_next_at = now() "
              f"WHERE \"user\" = '{member['id']}'")

    def digest() -> str:
        return stack.sql(f"SELECT payload->'mail' FROM job WHERE kind = 'sendEmail' "
                         f"AND payload->>'user' = '{member['id']}' "
                         f"AND payload->'mail'->>'kind' = 'digest'")

    check("a digest is made when it is due", soon(lambda: digest() != "", 75))
    made = digest()
    check("it tells of what the member may read", "for the digest" in made, made)
    check("and nothing of a channel they lost view of", "not for the member" not in made and hidden not in made, made)


def invite_previews(world: World, check: Checks) -> None:
    say("an invite's link preview, as the invite and its community change")
    stack = world.stack

    def preview(code: str) -> str:
        status, page = stack.request("GET", f"{stack.base}/invite/{code}")
        if status != 200:
            raise Failed(f"the page of invite {code}: {status} {page[:300]}")
        return page

    name = f"Previewed {world.run}"
    world.as_owner("PATCH", f"/communities/{world.community}", {"name": name})
    code = world.as_owner("POST", f"/communities/{world.community}/invites", {})["code"]
    check("an invite's page previews as its community", f'og:title" content="{name}"' in preview(code))
    renamed = f"Renamed {world.run}"
    world.as_owner("PATCH", f"/communities/{world.community}", {"name": renamed})
    page = preview(code)
    check("a renamed community previews by its new name at once", renamed in page and name not in page)
    world.as_owner("DELETE", f"/invites/{code}")
    check("a revoked invite's page shows nothing of its community", renamed not in preview(code))
    expiring = world.as_owner("POST", f"/communities/{world.community}/invites",
                              {"expiresAt": "2000-01-01T00:00:00Z"})
    expired = expiring["code"]
    check("nor does an expired one's", renamed not in preview(expired))
    later = world.as_owner("POST", f"/communities/{world.community}/invites", {})["code"]
    world.as_owner("DELETE", f"/communities/{world.community}")
    check("nor, once the community is deleted, a working one's", renamed not in preview(later))


def deleted_communities(world: World, check: Checks) -> None:
    say("a deleted community and a deleted message: nothing found, shared, joined, or reacted to")
    stack, member = world.stack, world.member
    thumbs = "%F0%9F%91%8D"
    general = world.channel("doomed")
    gone = world.post(general, "soon deleted")
    world.as_owner("DELETE", f"/messages/{gone}")
    check("a deleted message takes no reaction",
          stack.status("PUT", f"/messages/{gone}/reactions/{thumbs}/@me", token=member["token"]) == 404)
    check("and lists no reactors",
          stack.status("GET", f"/messages/{gone}/reactions/{thumbs}", token=member["token"]) == 404)
    word = f"doomedword{world.run}"
    posted = world.post(general, f"{word} in a community about to go")
    code = world.as_owner("POST", f"/communities/{world.community}/invites", {})["code"]

    def found(query: str) -> bool:
        read = stack.api("GET", f"/messages?filter[text]={word}{query}", token=member["token"])
        rows = read["data"] if isinstance(read, dict) else read
        return any(m["id"] == posted for m in rows)

    def status_of(user: str) -> str:
        return stack.api("GET", f"/users/statuses?ids={user}", token=member["token"])["data"][0]["onlineStatus"]

    check("a member finds its messages while it stands", soon(lambda: found("")))
    world.as_owner("GET", "/users/@me")
    check("and sees its owner connected", status_of(world.owner["id"]) != "offline")
    world.as_owner("DELETE", f"/communities/{world.community}")
    world.stream.gather(0.5)
    check("once deleted, its messages are found nowhere", not found(""))
    check("nor by naming it",
          stack.status("GET", f"/messages?filter[text]={word}&filter[community]={world.community}",
                       token=member["token"]) == 404)
    check("its members share nothing to start a DM over",
          stack.status("POST", "/users/@me/dms", {"recipients": [world.owner["id"]]}, member["token"]) == 400)
    world.as_owner("GET", "/users/@me")
    check("nor to see each other's presence", status_of(world.owner["id"]) == "offline")
    check("its invites read as not found", stack.status("GET", f"/invites/{code}", token=member["token"]) == 404)
    stranger = world.account("stranger")
    check("and join nobody to it",
          stack.status("PUT", f"/communities/{world.community}/members/@me", {"inviteCode": code},
                       stranger["token"]) in (400, 404))


def blackjack_tables(world: World, check: Checks) -> None:
    say("a game's table: who may watch and play, and chips kept straight under simultaneous requests")
    from concurrent.futures import ThreadPoolExecutor

    stack, member = world.stack, world.member
    start_plugin(world, example("blackjack"), BLACKJACK_ID)
    world.as_owner("PUT", f"/communities/{world.community}/plugins/{BLACKJACK_ID}", {"settings": {}})
    table = world.as_owner("POST", "/channels", {
        "name": "blackjack", "ty": "plugin", "pluginType": f"{BLACKJACK_ID}:table",
        "community": world.community, "sortIndex": 4})["id"]
    base = f"/plugins/{BLACKJACK_ID}/routes/tables/{table}"
    seen = stack.api("GET", base, token=member["token"])
    check("a member sits down to a table with 1,000 chips", seen.get("chips") == 1000, seen)
    elsewhere = world.channel("not-a-table")
    check("a channel of another kind has no table",
          stack.status("GET", f"/plugins/{BLACKJACK_ID}/routes/tables/{elsewhere}", token=member["token"]) == 404)

    # The member's bet sent eight times at once, and the owner's beside them: each write to the
    # table reads it first, so without storage-swap one would overwrite another.
    bets = [(member["token"], 100)] * 8 + [(world.owner["token"], 50)]
    with ThreadPoolExecutor(len(bets)) as pool:
        statuses = list(pool.map(
            lambda bet: stack.status("POST", f"{base}/bet", {"amount": bet[1]}, bet[0]), bets))
    check("of eight bets a member sends at once, one is taken", statuses[:8].count(200) == 1, statuses)
    after = stack.api("GET", base, token=member["token"])
    check("and its chips taken once", after.get("chips") == 900, after)
    check("while another player's bet made at the same moment keeps its seat",
          statuses[8] == 200 and {s["user"] for s in after["table"]["seats"]} == {member["id"], world.owner["id"]},
          after["table"]["seats"])
    got = world.stream.gather(1.0)
    check("everyone viewing the table hears of it", bool(of(got, "pluginEvent", channel=table)),
          [e["serverEvent"] for e in got])

    for who in (member, world.owner):
        stack.api("POST", f"{base}/ready", None, who["token"])
    tokens = {member["id"]: member["token"], world.owner["id"]: world.owner["token"]}
    decided_twice = None
    deadline = time.monotonic() + 30
    while True:
        now = stack.api("GET", base, token=world.owner["token"])["table"]
        phase = now["phase"]
        if phase["name"] == "settled" or time.monotonic() > deadline:
            break
        if phase["name"] == "playing":
            token = tokens[now["seats"][phase["seat"]]["user"]]
            decision = {"action": "stand", "version": now["version"]}
            stack.api("POST", f"{base}/actions", decision, token)
            if decided_twice is None:
                decided_twice = stack.request("POST", f"{base}/actions", decision, token)
        time.sleep(0.2)
    check("the timer deals, and the round is played to its end", phase["name"] == "settled", phase)
    if decided_twice is not None:
        # The second is refused as made at a version the table has left, or, when the first ended
        # the players' turns, as coming when no one is to decide: the phase is looked at first.
        # The plugin's refusals are its own, `{"error": <why>}`, not the server's Problems.
        check("a decision sent twice counts once",
              decided_twice[0] == 409 and field_of(decided_twice[1], "error") in ("stale", "notNow"),
              decided_twice)
    hand = next(s for s in now["seats"] if s["user"] == member["id"])["hands"][0]
    won = {"blackjack": 250, "win": 200, "push": 100}.get(hand.get("outcome"), 0)
    check(f"the member's payout ({hand.get('outcome')}) reaches their chips",
          soon(lambda: stack.api("GET", base, token=member["token"])["chips"] == 900 + won, 5),
          stack.api("GET", base, token=member["token"]))

    world.as_owner("PUT", f"/channels/{table}/overrides/{world.everyone}", {"allow": [], "deny": ["sendMessages"]})
    check("without Send messages, a member may watch",
          stack.status("GET", base, token=member["token"]) == 200)
    refused = stack.request("POST", f"{base}/bet", {"amount": 10}, member["token"])
    check("but not play", refused[0] == 403 and field_of(refused[1], "error") == "cannotPlay", refused)
    world.as_owner("PUT", f"/channels/{table}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.5)
    stack.api("POST", f"{base}/bet", {"amount": 10}, world.owner["token"])
    got = world.stream.gather(1.5)
    check("once they lose the channel, its table's events stop reaching them",
          not of(got, "pluginEvent", channel=table), [e["serverEvent"] for e in got])
    check("and its routes answer them nothing of it", stack.status("GET", base, token=member["token"]) == 404)
    stack.command("plugins", "disable", BLACKJACK_ID)


def frequent_emoji(world: World, check: Checks) -> None:
    say("the emoji someone reacts with most are theirs alone, and follow their reactions")
    stack, member = world.stack, world.member
    channel = world.channel("quick")
    post = world.post(channel, "react to me")
    party = "%F0%9F%8E%89"
    mine = f"/users/@me/frequent-emoji?community={world.community}"

    def used() -> list[str]:
        return [f["emoji"] for f in stack.api("GET", mine, token=member["token"])["data"]]

    stack.api("PUT", f"/messages/{post}/reactions/{party}/@me", token=member["token"])
    check("a reaction counts toward its author's most used", used()[:1] == ["\U0001F389"], used())
    check("no one else may read them",
          stack.status("GET", f"/users/{member['id']}/frequent-emoji", token=world.owner["token"]) == 403)
    stack.api("DELETE", f"/messages/{post}/reactions/{party}/@me", token=member["token"])
    check("a reaction taken back no longer counts", "\U0001F389" not in used(), used())


def saved_messages(world: World, check: Checks) -> None:
    say("saved messages follow access to what they save, and are their saver's alone")
    stack, member = world.stack, world.member["token"]
    staff = world.role("Staff")
    world.give(staff)
    secret = world.channel("saved-secret", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", {"allow": ["viewChannel"], "deny": []})
    said = world.post(secret, "come back to this")
    world.stream.gather(0.8)

    def saves(token: str = member) -> list[str]:
        return [s["message"] for s in stack.api("GET", "/users/@me/saved-messages", token=token)["data"]]

    def saved_messages() -> list[str]:
        return [m["id"] for m in stack.api("GET", "/users/@me/saved-messages/messages", token=member)["data"]]

    check("the member saves a message they may read", stack.status("PUT", f"/users/@me/saved-messages/{said}",
                                                                   token=member) == 201)
    got = world.stream.gather(1.0)
    check("and their devices hear of it", len(of(got, "savedMessageChanged", message=said)) == 1, got)
    check("saving it again answers the same save",
          stack.status("PUT", f"/users/@me/saved-messages/{said}", token=member) == 200)
    check("it is listed, with its message", saves() == [said] and saved_messages() == [said])
    check("no one else sees it", said not in saves(world.owner["token"]))
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.8)
    check("once the member loses the channel, the save is unlisted", saves() == [] and saved_messages() == [])
    check("and nothing more of it may be saved",
          stack.status("PUT", f"/users/@me/saved-messages/{said}", token=member) == 404)
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", {"allow": ["viewChannel"], "deny": []})
    world.stream.gather(0.8)
    check("given it back, the save is listed again", saves() == [said])
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.8)
    world.as_owner("DELETE", f"/messages/{said}")
    got = world.stream.gather(1.0)
    check("deleting the message, unseen, still tells its saver the save is gone",
          bool(of(got, "savedMessageChanged", message=said, saved=None)), got)
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", {"allow": ["viewChannel"], "deny": []})
    check("and it is gone for good", saves() == [])
    dm = world.as_owner("POST", "/users/@me/dms", {"recipients": [world.member["id"]]})
    dm_id = dm.get("id") or dm["data"]["id"]
    private = world.post(dm_id, "between us")
    outsider = world.account("outsider")
    check("someone outside a DM cannot save its messages",
          stack.status("PUT", f"/users/@me/saved-messages/{private}", token=outsider["token"]) == 404)
    stack.api("PUT", f"/users/@me/saved-messages/{private}", token=member)
    world.stream.gather(0.5)
    stack.api("DELETE", f"/users/@me/saved-messages/{private}", token=member)
    got = world.stream.gather(1.0)
    check("unsaving reaches the saver's devices",
          bool(of(got, "savedMessageChanged", message=private, saved=None)) and saves() == [], got)


def thread_follows(world: World, check: Checks) -> None:
    say("following threads: by taking part, by hand, and as access changes")
    stack, member = world.stack, world.member["token"]
    talk = world.channel("follow-talk")
    starter = world.post(talk, "replies welcome")
    thread = stack.api("PUT", f"/messages/{starter}/thread", token=member)["id"]

    def follows(token: str = member) -> list[str]:
        return [f["thread"] for f in stack.api("GET", "/users/@me/thread-follows", token=token)["data"]]

    def feed(query: str = "") -> list[str]:
        return [m["id"] for m in stack.api("GET", f"/users/@me/activity{query}", token=member)["data"]]

    # The community is small, so its channels would tell the member of every reply anyway; at
    # tags, a reply that tags no one reaches their feed only through the follow.
    stack.api("PUT", f"/communities/{world.community}/notification-settings/@me", {"level": "tags"}, member)
    check("the starter's author follows the thread once it is made", follows(world.owner["token"]) == [thread])
    check("opening it follows nothing", follows() == [])
    world.stream.gather(0.5)
    stack.api("POST", f"/channels/{thread}/messages", {"content": "me too", "attachments": []}, member)
    got = world.stream.gather(1.0)
    check("posting in it follows it, heard by the poster's devices",
          follows() == [thread] and bool(of(got, "threadFollowChanged", thread=thread, following=True)), got)
    reply = world.post(thread, "a reply no one is tagged in")
    check("a followed thread's untagged replies are in the follower's feed", reply in feed())
    stack.api("DELETE", f"/channels/{thread}/follows/@me", token=member)
    got = world.stream.gather(1.0)
    check("unfollowing is heard", bool(of(got, "threadFollowChanged", thread=thread, following=False)), got)
    check("and the replies leave the feed", reply not in feed())
    tagging = world.post(thread, f"<@{world.member['id']}> look")
    check("a reply tagging them follows it again", follows() == [thread] and tagging in feed())
    latest = stack.api("GET", f"/channels/{thread}/messages", token=member)
    newest = max(m["id"] for m in (latest.get("data") if isinstance(latest, dict) else latest))
    check("a thread keeps its reader's position",
          stack.status("PUT", f"/channels/{thread}/read-states/@me", {"lastRead": newest}, member) == 204)
    check("and what is read there leaves the unread feed", tagging not in feed("?filter[unread]=true")
          and tagging in feed())
    world.as_owner("PUT", f"/channels/{talk}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.8)
    check("once the channel is lost, its thread's follow is unlisted", follows() == [])
    check("and its replies leave the feed", tagging not in feed() and reply not in feed())
    check("and it cannot be followed",
          stack.status("PUT", f"/channels/{thread}/follows/@me", token=member) == 404)
    world.as_owner("DELETE", f"/channels/{talk}/overrides/{world.everyone}")
    world.stream.gather(0.8)
    check("given it back, the follow returns", follows() == [thread])
    check("only threads are followed", stack.status("PUT", f"/channels/{talk}/follows/@me", token=member) == 400)


def activity_feed(world: World, check: Checks) -> None:
    say("the activity feed holds what notifies its reader, as they may read it now")
    stack, member = world.stack, world.member["token"]
    room = world.channel("activity-room")

    def feed(query: str = "") -> list[str]:
        return [m["id"] for m in stack.api("GET", f"/users/@me/activity{query}", token=member)["data"]]

    plain = world.post(room, "nothing for you")
    tagged = world.post(room, f"<@{world.member['id']}> this is for you")
    own = stack.api("POST", f"/channels/{room}/messages", {"content": "my own", "attachments": []}, member)["id"]
    check("at a small community's default every message is in it, never the reader's own",
          tagged in feed() and plain in feed() and own not in feed(), feed())
    stack.api("PUT", f"/communities/{world.community}/notification-settings/@me", {"level": "tags"}, member)
    check("at tags, only those that tag the reader are", tagged in feed() and plain not in feed(), feed())
    stack.api("PUT", f"/communities/{world.community}/notification-settings/@me", {"level": "all"}, member)
    check("at every message, every message is", plain in feed() and tagged in feed())
    stack.api("PUT", f"/channels/{room}/mutes/@me", {}, member)
    check("a muted channel gives nothing", plain not in feed() and tagged not in feed())
    stack.api("DELETE", f"/channels/{room}/mutes/@me", token=member)
    check("filtered to another community, it holds none of this one",
          feed(f"?filter[community]={world.everyone}") == [])
    dm = world.as_owner("POST", "/users/@me/dms", {"recipients": [world.member["id"]]})
    dm_id = dm.get("id") or dm["data"]["id"]
    whisper = world.post(dm_id, "psst")
    check("a DM's messages are in it", whisper in feed())
    check("unless DMs are filtered out", whisper not in feed("?filter[dms]=false") and plain in feed("?filter[dms]=false"))
    world.as_owner("PUT", f"/channels/{room}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.8)
    check("once the channel is lost, nothing of it is in the feed", plain not in feed() and tagged not in feed())
    world.as_owner("DELETE", f"/channels/{room}/overrides/{world.everyone}")
    stack.api("PUT", f"/channels/{room}/read-states/@me", {"lastRead": tagged}, member)
    check("what is read leaves the unread feed", tagged not in feed("?filter[unread]=true") and tagged in feed())
    outsider = world.account("feedless")
    check("nothing of a community reaches the feed of someone outside it",
          not ({plain, tagged, whisper} & set(m["id"] for m in stack.api(
              "GET", "/users/@me/activity", token=outsider["token"])["data"])))


def activity_views(world: World, check: Checks) -> None:
    say("the feed's views read past notification levels, never past a mute or lost access; many channels are marked read at once")
    stack, member = world.stack, world.member["token"]
    room = world.channel("views-room")
    other = world.channel("views-other")

    def feed(view: str, query: str = "") -> list[str]:
        return [m["id"] for m in stack.api(
            "GET", f"/users/@me/activity?filter[view]={view}{query}", token=member)["data"]]

    def page(view: str, query: str = "") -> tuple[list[str], str | None]:
        got = stack.api("GET", f"/users/@me/activity?filter[view]={view}{query}", token=member)
        return [m["id"] for m in got["data"]], got["nextCursor"]

    def read_state(channel: str) -> dict:
        return stack.api("GET", f"/channels/{channel}/read-states/@me", token=member)

    plain = world.post(room, "just talk")
    tagged = world.post(room, f"<@{world.member['id']}> look")
    own = stack.api("POST", f"/channels/{room}/messages", {"content": "my own", "attachments": []}, member)["id"]
    elsewhere = world.post(other, "more talk")
    dm = world.as_owner("POST", "/users/@me/dms", {"recipients": [world.member["id"]]})
    dm_id = dm.get("id") or dm["data"]["id"]
    whisper = world.post(dm_id, "psst")
    starter = world.post(room, "replies welcome")
    thread = stack.api("PUT", f"/messages/{starter}/thread", token=member)["id"]
    unfollowed = world.post(thread, "a reply before following")
    check("everything holds every message where they read, at the default level, never their own",
          {plain, tagged, elsewhere, whisper, unfollowed} <= set(feed("all")) and own not in feed("all"), feed("all"))
    check("mentions holds only what tags them", feed("mentions") == [tagged], feed("mentions"))
    check("DMs holds only DMs' messages", feed("dms") == [whisper], feed("dms"))
    check("threads holds nothing of a thread not followed", feed("threads") == [])
    stack.api("PUT", f"/channels/{thread}/follows/@me", token=member)
    reply = world.post(thread, "a reply after")
    check("and a followed thread's replies", set(feed("threads")) == {unfollowed, reply}, feed("threads"))
    check("a view filtered to another community holds none of this one",
          feed("all", f"&filter[community]={world.everyone}") == [whisper])
    check("a view this server does not have is refused",
          stack.status("GET", "/users/@me/activity?filter[view]=nonsense", token=member) == 400)
    held = world.role("views-held", [])
    world.give(held)
    by_role = world.post(room, f"<@&{held}> to the role")
    by_everyone = world.post(thread, "@everyone in the thread")
    twice = world.post(room, f"<@{world.member['id']}> <@&{held}> @everyone all three")
    check("mentions holds tags by name, by a role held, and of everyone, a thread's among them, each once",
          feed("mentions") == [twice, by_everyone, by_role, tagged], feed("mentions"))
    first, after_first = page("mentions", "&limit=2")
    second, after_second = page("mentions", f"&limit=2&cursor={after_first}")
    check("a page is as long as asked, the next is asked for by its cursor, and a full last page gives none",
          first == [twice, by_everyone] and after_first is not None
          and second == [by_role, tagged] and after_second is None, (first, after_first, second, after_second))
    newest, after_newest = page("all", "&limit=3")
    check("a view's next page begins where the one before ended",
          newest == [twice, by_everyone, by_role]
          and page("all", f"&limit=3&cursor={after_newest}")[0] == [reply, unfollowed, starter],
          (newest, after_newest))
    check("a message's id is no cursor of the feed",
          stack.status("GET", f"/users/@me/activity?filter[view]=mentions&cursor={by_everyone}", token=member) == 400)
    stack.api("PUT", f"/communities/{world.community}/notification-settings/@me", {"level": "nothing"}, member)
    check("a level of nothing takes nothing out of a view", plain in feed("all") and tagged in feed("mentions"))
    stack.api("PUT", f"/channels/{room}/mutes/@me", {}, member)
    check("a mute takes the channel and its threads out of every view",
          not ({plain, tagged, reply, by_everyone} & set(feed("all"))) and feed("mentions") == [] and feed("threads") == []
          and elsewhere in feed("all"), feed("all"))
    stack.api("DELETE", f"/channels/{room}/mutes/@me", token=member)

    world.stream.gather(0.5)
    hidden = world.channel("views-hidden", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    secret = world.post(hidden, "not for members")
    status = stack.status("PUT", "/users/@me/read-states", {"positions": [
        {"channel": room, "lastRead": twice},
        {"channel": other, "lastRead": elsewhere},
        {"channel": thread, "lastRead": by_everyone},
        {"channel": dm_id, "lastRead": whisper},
        # Passed over: a channel they may not view, and a message of another channel.
        {"channel": hidden, "lastRead": secret},
        {"channel": other, "lastRead": plain},
    ]}, member)
    got = world.stream.gather(1.0)
    check("many positions move in one request", status == 204
          and read_state(room)["lastRead"] == twice and read_state(other)["lastRead"] == elsewhere
          and read_state(thread)["lastRead"] == by_everyone and read_state(dm_id)["lastRead"] == whisper)
    check("each move is heard by the reader's devices, and nothing of the channel they may not view",
          {e["channel"] for e in of(got, "channelRead")} == {room, other, thread, dm_id}, got)
    check("and what is read leaves each view's unread",
          feed("all", "&filter[unread]=true") == [] and feed("threads", "&filter[unread]=true") == [],
          feed("all", "&filter[unread]=true"))
    check("more positions than one request may move are refused",
          stack.status("PUT", "/users/@me/read-states", {"positions": [
              {"channel": room, "lastRead": starter}] * 101}, member) == 400)

    world.as_owner("PUT", f"/channels/{room}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.8)
    check("once the channel is lost, nothing of it or its thread is in any view",
          not ({plain, tagged, reply, unfollowed, twice, by_everyone} & set(feed("all"))) and feed("mentions") == []
          and feed("threads") == [],
          feed("all"))
    later = world.post(room, "said while it was hidden")
    stack.api("PUT", "/users/@me/read-states", {"positions": [{"channel": room, "lastRead": later}]}, member)
    world.as_owner("DELETE", f"/channels/{room}/overrides/{world.everyone}")
    world.stream.gather(0.8)
    check("and its position cannot be moved meanwhile", read_state(room)["lastRead"] == twice, read_state(room))


def marking_unread(world: World, check: Checks) -> None:
    say("a channel is marked unread only where its reader may read it, and the reader's devices hear of it")
    stack, member = world.stack, world.member["token"]
    room = world.channel("unread-room")
    other = world.channel("unread-other")

    def read_state(channel: str) -> dict:
        return stack.api("GET", f"/channels/{channel}/read-states/@me", token=member)

    def mark(channel: str, body: dict) -> int:
        return stack.status("PUT", f"/channels/{channel}/read-states/@me", body, member)

    first = world.post(room, "first")
    tagged = world.post(room, f"<@{world.member['id']}> second")
    last = world.post(room, "third")
    elsewhere = world.post(other, "not here")
    stack.api("PUT", f"/channels/{room}/read-states/@me", {"lastRead": last}, member)
    world.stream.gather(0.5)
    status = mark(room, {"unreadFrom": tagged})
    got = world.stream.gather(1.0)
    state = read_state(room)
    check("marking unread from a message moves the position back to just before it",
          status == 204 and first < state["lastRead"] < tagged and state["lastMessage"] == last
          and state["mentions"] == 1, state)
    check("and the reader's devices hear the state it left",
          [(e["lastRead"], e["lastMessage"], e["mentions"]) for e in of(got, "channelMarkedUnread", channel=room)]
          == [(state["lastRead"], last, 1)], got)
    stack.api("PUT", f"/channels/{room}/read-states/@me", {"lastRead": first}, member)
    check("reading still never moves it back", read_state(room)["lastRead"] == state["lastRead"])
    stack.api("PUT", f"/channels/{room}/read-states/@me", {"lastRead": last}, member)
    own = stack.api("POST", f"/channels/{room}/messages", {"content": "my own", "attachments": []}, member)["id"]
    check("marking unread from the newest passes over the reader's own messages",
          mark(room, {"unreadNewest": True}) == 204
          and tagged < read_state(room)["lastRead"] < last and read_state(room)["lastMessage"] == last,
          read_state(room))
    alone = world.channel("unread-alone")
    stack.api("POST", f"/channels/{alone}/messages", {"content": "talking to myself", "attachments": []}, member)
    check("a channel holding only the reader's own messages has nothing to mark unread",
          mark(alone, {"unreadNewest": True}) == 400)
    check("a request naming two ways, or none, is refused",
          mark(room, {"lastRead": own, "unreadFrom": tagged}) == 400 and mark(room, {}) == 400)
    check("a message of another channel is not found", mark(room, {"unreadFrom": elsewhere}) == 404)
    world.as_owner("DELETE", f"/messages/{first}")
    check("nor is a deleted one", mark(room, {"unreadFrom": first}) == 404)

    world.as_owner("PUT", f"/channels/{room}/overrides/{world.everyone}", {"allow": [], "deny": ["viewChannel"]})
    world.stream.gather(0.8)
    status = mark(room, {"unreadFrom": tagged})
    got = world.stream.gather(0.8)
    check("once the channel is lost it cannot be marked unread, and nothing of it is heard",
          status == 404 and not of(got, "channelMarkedUnread"), got)
    world.as_owner("DELETE", f"/channels/{room}/overrides/{world.everyone}")
    world.stream.gather(0.8)


def events_carry_what_they_show(world: World, check: Checks) -> None:
    say("a message's create carries its files and its author, and a read's channelRead the tags it leaves, as fresh reads give them; "
        "faces need no read, and joining and making a community none after")
    stack, owner, member = world.stack, world.owner["token"], world.member
    place = world.channel("carried")
    bystander = world.recruit("bystander")
    watching = stack.events(bystander["token"])
    world.stream.gather(0.5)

    def reserve(data: bytes, name: str, mime: str) -> dict:
        return stack.api("POST", "/attachments", {"fileName": name, "mimeType": mime, "byteSize": len(data)}, owner)

    def upload(handle: dict, data: bytes) -> None:
        put = urllib.request.Request(handle["uploadUrl"], data=data, method="PUT",
                                     headers={"content-type": handle["contentType"]})
        urllib.request.urlopen(put, timeout=15).close()

    def named(events: list[dict], file: str) -> list[dict]:
        return [e for e in events if file in json.dumps(e)]

    # Taken back before it is sent: nobody else ever hears of it.
    withdrawn = reserve(b"never mind", "draft.txt", "text/plain")
    upload(withdrawn, b"never mind")
    stack.api("POST", f"/attachments/{withdrawn['id']}/confirm", token=owner)
    stack.api("DELETE", f"/attachments/{withdrawn['id']}", token=owner)
    # Offered in a message held while it uploads, which is then cancelled.
    offered = reserve(b"second thoughts", "offered.txt", "text/plain")
    status, text = stack.request("POST", f"/channels/{place}/messages",
                                 {"content": "on second thought", "attachments": [offered["id"]], "mayHold": True,
                                  "awaitUploads": True},
                                 owner)
    held = json.loads(text) if status == 202 else {}
    check("a message naming a file still uploading is held", status == 202, (status, text[:300]))
    stack.api("DELETE", f"/users/@me/held-messages/{held.get('id')}", token=owner)
    heard = world.stream.gather(1.0) + watching.gather(0.2)
    check("a file taken back, or offered in a message taken back, reaches no one else",
          not named(heard, withdrawn["id"]) and not named(heard, offered["id"]),
          [e["serverEvent"] for e in heard])

    # A file uploading as the message is sent, and a picture whose preview it waits for: posted
    # later, as a held message is.
    notes = reserve(b"meeting notes", "notes.txt", "text/plain")
    photo = upload_picture(world, owner, picture())
    status, text = stack.request("POST", f"/channels/{place}/messages",
                                 {"content": "carried files", "attachments": [notes["id"], photo], "mayHold": True,
                                  "awaitUploads": True},
                                 owner)
    check("a message whose files are not ready is held", status == 202, (status, text[:300]))
    early = world.stream.gather(0.5)
    check("and nobody else hears of its files while it is",
          not named(early, notes["id"]) and not named(early, photo), [e["serverEvent"] for e in early])
    upload(notes, b"meeting notes")
    stack.api("POST", f"/attachments/{notes['id']}/confirm", token=owner)
    got: list[dict] = []
    soon(lambda: bool(got.extend(world.stream.gather(0.2)) or of(got, "message", type="create",
                                                                  content="carried files")), 30)
    created = of(got, "message", type="create", content="carried files")
    check("once posted, its create reaches the member", len(created) == 1, [e["serverEvent"] for e in got])
    if created:
        event = created[0]
        fresh = stack.api("GET", f"/messages/{event['id']}?include=attachments", token=member["token"])
        files = {f["id"]: f for f in fresh["included"]["attachments"]}
        carried = event.get("included", {}).get("attachments", [])
        check("carrying its files' records, in its order, as a fresh read gives them, field by field",
              [f["id"] for f in carried] == fresh["data"]["attachments"] == [notes["id"], photo]
              and carried == [files[f] for f in fresh["data"]["attachments"]],
              {"carried": carried, "fresh": fresh})
        check("the picture's preview among them", "preview" in (carried[1:] or [{}])[0], carried)
        plain = world.post(place, "no files")
        bare = of(world.stream.gather(1.0), "message", type="create", id=plain)
        check("and a message with none carries none",
              len(bare) == 1 and bare[0].get("included", {}).get("attachments") == [], bare)

    hidden = world.channel("carried-hidden", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    secret = upload_picture(world, owner, picture(64, 48))
    stack.request("POST", f"/channels/{hidden}/messages", {"content": "not for you", "attachments": [secret],
                                                          "mayHold": True}, owner)
    check("the owner's message there is posted once its preview is made",
          soon(lambda: bool(stack.api("GET", f"/channels/{hidden}/messages?limit=5", token=owner)["data"]), 30))
    heard = world.stream.gather(1.0) + watching.gather(0.2)
    check("a file sent where a member may not view reaches them in no event",
          not named(heard, secret), [e["serverEvent"] for e in heard])

    say("  the tags a read leaves")
    tagging = [world.post(place, f"<@{member['id']}> look {n}") for n in range(3)]
    world.stream.gather(0.5)

    def fresh_state() -> dict:
        return stack.api("GET", f"/channels/{place}/read-states/@me", token=member["token"])

    def announced(got: list[dict]) -> list[dict]:
        return of(got, "channelRead", channel=place)

    stack.api("PUT", f"/channels/{place}/read-states/@me", {"lastRead": tagging[0]}, member["token"])
    read = announced(world.stream.gather(1.0))
    state = fresh_state()
    check("reading partway announces the tags left past the position, as a fresh read counts them",
          [(e["lastRead"], e.get("mentions")) for e in read] == [(tagging[0], 2)] and state["mentions"] == 2,
          (read, state))
    stack.api("PUT", "/users/@me/read-states", {"positions": [{"channel": place, "lastRead": tagging[1]}]},
              member["token"])
    read = announced(world.stream.gather(1.0))
    state = fresh_state()
    check("as does reading several at once",
          [(e["lastRead"], e.get("mentions")) for e in read] == [(tagging[1], 1)] and state["mentions"] == 1,
          (read, state))
    own = stack.api("POST", f"/channels/{place}/messages", {"content": "caught up", "attachments": []},
                    member["token"])["id"]
    read = announced(world.stream.gather(1.0))
    state = fresh_state()
    check("and posting, which reads to the poster's own message",
          [(e["lastRead"], e.get("mentions")) for e in read] == [(own, 0)] and state["mentions"] == 0,
          (read, state))
    check("which the poster alone hears", not announced(watching.gather(0.3)))

    say("  the author a message names")
    newcomer = world.recruit("newcomer")
    staff = world.role(f"Staff{world.run}")
    world.as_owner("PUT", f"/communities/{world.community}/members/{newcomer['id']}/roles/{staff}")
    stack.api("PATCH", f"/communities/{world.community}/members/@me", {"nickname": "Newcomer here"},
              newcomer["token"])
    stack.api("PATCH", f"/users/{newcomer['id']}", {"displayName": "First name", "bio": "about me"},
              newcomer["token"])
    world.stream.gather(1.0)

    def authored(content: str) -> dict:
        posted = stack.api("POST", f"/channels/{place}/messages", {"content": content, "attachments": []},
                           newcomer["token"])["id"]
        events = of(world.stream.gather(1.0), "message", type="create", id=posted)
        check(f"{content!r} reaches the member's open stream", len(events) == 1, events)
        return (events or [{}])[0].get("included", {})

    def fresh_author() -> tuple[dict, dict]:
        user = stack.api("GET", f"/users/{newcomer['id']}", token=member["token"])
        membership = stack.api("GET", f"/communities/{world.community}/members/{newcomer['id']}",
                               token=member["token"])
        return user, membership

    def matches(carried: dict, content: str) -> None:
        user, membership = fresh_author()
        users, memberships = carried.get("users", []), carried.get("userCommunities", [])
        check(f"{content!r} carries its author's record as a fresh read gives it, field by field, but presence",
              len(users) == 1 and {**users[0], "onlineStatus": None} == {**user, "onlineStatus": None},
              {"carried": users, "fresh": user})
        check("with their presence offline, which the reader asks for themself",
              [u.get("onlineStatus") for u in users] == ["offline"], users)
        fresh_membership = {k: membership.get(k) for k in ("community", "user", "roles", "nickname")}
        check("and their membership, its roles and nickname as a fresh read gives them, its list position its own",
              [{k: m.get(k) for k in ("community", "user", "roles", "nickname")} for m in memberships]
              == [fresh_membership] and [m.get("sortIndex") for m in memberships] == [None]
              and staff in fresh_membership["roles"],
              {"carried": memberships, "fresh": membership})

    matches(authored("hello, I'm new"), "hello, I'm new")
    stack.api("PATCH", f"/users/{newcomer['id']}", {"displayName": "Second name"}, newcomer["token"])
    stack.api("PATCH", f"/communities/{world.community}/members/@me", {"nickname": None}, newcomer["token"])
    world.stream.gather(0.5)
    matches(authored("renamed"), "renamed")

    say("  people read a hundred at once")
    gone = world.account("gone")
    stack.api("DELETE", f"/users/{gone['id']}", token=gone["token"])
    asked = [newcomer["id"], world.owner["id"], gone["id"], newcomer["id"], member["id"]]
    listed = stack.api("GET", f"/users?filter[id]={','.join(asked)}", token=member["token"])
    one_by_one = [stack.api("GET", f"/users/{u}", token=member["token"])
                  for u in (newcomer["id"], world.owner["id"], member["id"])]
    check("each asked once, in the order asked, as a read of each gives them, a deleted account left out",
          listed.get("data") == one_by_one, {"listed": listed, "one by one": one_by_one})
    many = ",".join(str(uuid.uuid4()) for _ in range(101))
    status, text = stack.request("GET", f"/users?filter[id]={many}", token=member["token"])
    check("more than a hundred are refused", status == 400 and '"validation"' in text, (status, text[:300]))

    say("  a face is where the deployment's icon template puts it")
    face = upload_icon(world, newcomer["token"], picture(64, 64))
    stack.api("PATCH", f"/users/{newcomer['id']}", {"icon": face}, newcomer["token"])
    template = stack.api("GET", "/deployment")["iconUrlTemplate"]
    record = stack.api("GET", f"/icons/{face}", token=member["token"])
    check("the template, expanded with the icon a record names, is the icon's own address",
          template.count("{id}") == 1 and template.replace("{id}", face) == record["downloadUrl"],
          (template, record))
    with urllib.request.urlopen(template.replace("{id}", face), timeout=15) as fetched:
        with urllib.request.urlopen(record["downloadUrl"], timeout=15) as listed:
            check("which serves its picture without a session", fetched.read() == listed.read() != b"")

    say("  joining and making a community sideload what a read of it does")
    write_reader = world.account("writeReader")
    invite = world.as_owner("POST", f"/communities/{world.community}/invites", {})
    status, text = stack.request(
        "PUT", f"/communities/{world.community}/members/@me?include=community,channels,roles,unheardOf",
        {"inviteCode": invite.get("code") or invite.get("id")}, write_reader["token"])
    joined = json.loads(text) if status == 201 else {}
    check("joining answers the membership", status == 201 and joined.get("user") == write_reader["id"],
          (status, text[:300]))
    fresh_membership = stack.api("GET", f"/communities/{world.community}/members/{write_reader['id']}",
                                 token=write_reader["token"])
    check("as a fresh read gives it, its own list position among it",
          {k: v for k, v in joined.items() if k != "included"} == fresh_membership,
          {"joined": joined, "fresh": fresh_membership})
    fresh_read = stack.api("GET", f"/communities/{world.community}?include=channels,roles", token=write_reader["token"])
    included = joined.get("included", {})
    check("with the community and what was asked for beside it, as a read of it gives them, and nothing more",
          sorted(included) == ["categoryOverrides", "channelOverrides", "channels", "communities", "roles"]
          and included["communities"] == [fresh_read["data"]]
          and all(included[key] == fresh_read["included"][key]
                  for key in ("channels", "roles", "channelOverrides", "categoryOverrides")),
          {"included": included, "fresh": fresh_read})
    status, text = stack.request("PUT", f"/communities/{world.community}/members/@me",
                                 {"inviteCode": invite.get("code") or invite.get("id")}, write_reader["token"])
    again = json.loads(text) if status == 200 else {}
    check("and joining again, asking for nothing, answers the membership with nothing beside it",
          status == 200 and again.get("included") == {}
          and {k: v for k, v in again.items() if k != "included"} == fresh_membership, (status, text[:300]))
    status, text = stack.request("POST", "/communities?include=channels,members",
                                 {"name": f"Made {world.run}"}, write_reader["token"])
    made = json.loads(text) if status == 201 else {}
    check("making a community answers it", status == 201 and made.get("name") == f"Made {world.run}",
          (status, text[:300]))
    if made:
        fresh_made = stack.api("GET", f"/communities/{made['id']}?include=channels,members",
                               token=write_reader["token"])
        check("as a fresh read gives it, with its channels and its maker's membership beside it",
              {k: v for k, v in made.items() if k != "included"} == fresh_made["data"]
              and made["included"] == fresh_made["included"]
              and [m["user"] for m in made["included"]["userCommunities"]] == [write_reader["id"]],
              {"made": made, "fresh": fresh_made})
    watching.close()


def emoji_deletions(world: World, check: Checks) -> None:
    say("a deleted custom emoji is gone at once, and its reactions by a job soon after")
    stack, member = world.stack, world.member
    icon = upload_icon(world, world.owner["token"], picture(32, 32))
    emoji = world.as_owner("POST", f"/communities/{world.community}/emoji", {"name": "soon_gone", "icon": icon})["id"]
    channel = world.channel("emoji")
    post = world.post(channel, "react with it")
    key = urllib.parse.quote(f"<:{emoji}>", safe="")
    stack.api("PUT", f"/messages/{post}/reactions/{key}/@me", token=member["token"])
    world.stream.gather(0.5)
    world.as_owner("DELETE", f"/emoji/{emoji}")
    got = world.stream.gather(1.0)
    check("deleting it reaches the member at once", bool(of(got, "customEmoji", type="delete", id=emoji)),
          [e["serverEvent"] for e in got])
    check("and it is listed no more",
          all(e["id"] != emoji for e in stack.api("GET", f"/communities/{world.community}/emoji",
                                                    token=member["token"])["data"]))
    check("nobody may react with it after",
          stack.status("PUT", f"/messages/{post}/reactions/{key}/@me", token=world.owner["token"]) in (400, 404))
    # The reactions go by a job (`purgeCustomEmoji`), and then the emoji and its picture.
    check("its reactions are taken off, shortly after", eventually(
        lambda: stack.sql(f"SELECT count(*) FROM react WHERE custom_emoji = '{emoji}'") == "0"))
    check("and then it goes, with its picture", eventually(
        lambda: stack.sql(f"SELECT count(*) FROM custom_emoji WHERE id = '{emoji}'") == "0"
        and stack.sql(f"SELECT count(*) FROM icon WHERE id = '{icon}'") == "0"))


def plugin_removal(world: World, check: Checks) -> None:
    say("a removed plugin stops at once, and its account, timers, and storage go by jobs")
    stack, member = world.stack, world.member
    start_plugin(world, example("calendar"), CALENDAR_ID)
    world.as_owner("PUT", f"/communities/{world.community}/plugins/{CALENDAR_ID}",
                   {"settings": {}, "grant": ["viewChannel", "sendMessages"]})
    principal = next(p["principal"] for p in stack.api("GET", "/plugins", token=member["token"])["data"]
                     if p["id"] == CALENDAR_ID)
    calendar = world.as_owner("POST", "/channels", {
        "name": "removed", "ty": "plugin", "pluginType": f"{CALENDAR_ID}:calendar",
        "community": world.community, "sortIndex": 3})["id"]
    events = f"/plugins/{CALENDAR_ID}/routes/calendars/{calendar}/events"
    later = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(time.time() + 7200))
    world.as_owner("POST", events, {"title": "Never", "start": later})
    timers = f"SELECT count(*) FROM job WHERE kind = 'firePluginTimer' AND payload->>'plugin' = '{CALENDAR_ID}'"
    check("its event set a timer", stack.sql(timers) != "0")
    world.stream.gather(0.5)
    stack.command("plugins", "remove", CALENDAR_ID, "--yes")
    check("removed, it is listed nowhere", eventually(
        lambda: all(p["id"] != CALENDAR_ID for p in stack.api("GET", "/plugins", token=member["token"])["data"])))
    check("and its routes answer nobody", eventually(
        lambda: stack.status("GET", events, token=world.owner["token"]) == 404))
    # Its account leaves each community by a job (`retirePlugin`), announced as any leaving is.
    heard: list[dict] = []
    check("its account leaves the community, which the member hears", eventually(
        lambda: heard.extend(world.stream.gather(0.5)) or bool(of(heard, "userCommunity", user=principal))))
    check("and the owner finds it gone",
          stack.status("GET", f"/communities/{world.community}/members/{principal}", token=world.owner["token"]) == 404)
    stack.command("plugins", "purge", CALENDAR_ID, "--yes")
    check("purging it deletes its timers and what it kept, shortly after", eventually(
        lambda: stack.sql(timers) == "0"
        and stack.sql(f"SELECT count(*) FROM plugin_storage WHERE plugin = '{CALENDAR_ID}'") == "0"))


def join_messages(world: World, check: Checks) -> None:
    say("join messages in a community's default channel, which may be hidden, changed, or deleted")
    stack, member = world.stack, world.member

    def joins(channel: str) -> list[str]:
        """Who the join messages in `channel` name, as its owner reads them."""
        read = stack.api("GET", f"/channels/{channel}/messages", token=world.owner["token"])
        return [m["author"] for m in read["data"] if m["kind"] == "memberJoined"]

    def default() -> str | None:
        return world.as_owner("GET", f"/communities/{world.community}")["data"].get("defaultChannel")

    def newcomer(name: str) -> dict:
        joining = world.account(name)
        code = world.as_owner("POST", f"/communities/{world.community}/invites", {})["code"]
        stack.api("PUT", f"/communities/{world.community}/members/@me", {"inviteCode": code}, joining["token"])
        return joining

    general = default()
    check("a new community's first text channel is its default", general is not None)
    check("where the member's joining was told, and its creator's was not",
          joins(general) == [member["id"]], joins(general))
    hidden = world.channel("door", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
    check("a member without Manage community cannot choose another",
          stack.status("PATCH", f"/communities/{world.community}", {"defaultChannel": general}, member["token"]) == 403)
    managers = world.role("Managers", ["manageCommunity"])
    world.give(managers)
    world.stream.gather(0.5)
    check("one with it cannot choose a channel they cannot see",
          stack.status("PATCH", f"/communities/{world.community}", {"defaultChannel": hidden}, member["token"]) == 404)
    voice = world.channel("hall", ty="voice")
    check("nor a voice channel",
          stack.status("PATCH", f"/communities/{world.community}", {"defaultChannel": voice}, member["token"]) == 400)
    check("nor none",
          stack.status("PATCH", f"/communities/{world.community}", {"defaultChannel": None}, member["token"]) == 400)
    world.as_owner("PATCH", f"/communities/{world.community}", {"defaultChannel": hidden})
    check("the owner's choice of a hidden channel reaches the member as its id alone",
          bool(of(world.stream.gather(1.0), "community", id=world.community, defaultChannel=hidden)))
    first = newcomer("first")
    got = world.stream.gather(1.0)
    check("a join posted in a channel the member cannot see does not reach them",
          not [e for e in of(got, "message") if e.get("kind") == "memberJoined"])
    check("but is there for those who can", joins(hidden) == [first["id"]], joins(hidden))
    world.as_owner("DELETE", f"/channels/{hidden}")
    got = world.stream.gather(1.0)
    check("deleting the default channel names the next one everyone can see, oldest first",
          bool(of(got, "community", id=world.community, defaultChannel=general)) and default() == general)
    stack.api("PATCH", f"/communities/{world.community}", {"suppressJoinMessages": True}, member["token"])
    newcomer("second")
    check("with join messages turned off, a join posts none", joins(general) == [member["id"]], joins(general))


def large_communities(world: World, check: Checks) -> None:
    say("a community growing large, announced in a default channel only some can see")
    stack, member = world.stack, world.member

    def small() -> bool | None:
        return world.as_owner("GET", f"/communities/{world.community}")["data"].get("small")

    def threshold(members: int) -> None:
        stack.command("settings", "set", "--large-community-members", str(members))

    def grew(channel: str) -> list[dict]:
        read = stack.api("GET", f"/channels/{channel}/messages", token=world.owner["token"])
        return [m for m in read["data"] if m["kind"] == "communityGrew"]

    def newcomer(name: str) -> dict:
        joining = world.account(name)
        code = world.as_owner("POST", f"/communities/{world.community}/invites", {})["code"]
        stack.api("PUT", f"/communities/{world.community}/members/@me", {"inviteCode": code}, joining["token"])
        return joining

    try:
        check("a community under the threshold is small", small() is True)
        threshold(0)
        check("with the threshold at 0 no community is small", eventually(lambda: small() is False))
        threshold(3)
        check("and under a threshold again it is small", eventually(lambda: small() is True))
        hidden = world.channel("lobby", overrides=[{"role": world.everyone, "allow": [], "deny": ["viewChannel"]}])
        world.as_owner("PATCH", f"/communities/{world.community}", {"defaultChannel": hidden})
        world.stream.gather(1.0)
        newcomer("third")
        got = world.stream.gather(2.0)
        check("reaching the threshold tells every member the community is no longer small",
              bool(of(got, "community", id=world.community, small=False)) and small() is False)
        check("but the announcement does not reach a member who cannot see the default channel",
              not [e for e in of(got, "message") if e.get("kind") == "communityGrew"])
        announced = grew(hidden)
        check("it is there for those who can, tagging everyone, saying what changed",
              len(announced) == 1 and announced[0]["mentions"]["everyone"]
              and announced[0]["growth"] == {"members": 3, "mentionEveryoneTaken": False}, announced)
        newcomer("fourth")
        world.stream.gather(1.0)
        check("a community grows large once", len(grew(hidden)) == 1, grew(hidden))
        threshold(2)
        newcomer("fifth")
        world.stream.gather(1.0)
        check("whatever the threshold does after", len(grew(hidden)) == 1 and small() is False)
    finally:
        threshold(200)

def sent_files(world: World, check: Checks) -> None:
    say("a sent message's files: fixed, though their author may describe them or mark them spoilers")
    stack, member = world.stack, world.member
    channel = world.channel("sent-files")
    handle = stack.api("POST", "/attachments", {"fileName": "cat.txt", "mimeType": "text/plain",
                                                "byteSize": 3}, member["token"])
    put = urllib.request.Request(handle["uploadUrl"], data=b"cat", method="PUT",
                                 headers={"content-type": "text/plain"})
    urllib.request.urlopen(put, timeout=15).close()
    file = stack.api("POST", f"/attachments/{handle['id']}/confirm", token=member["token"])["id"]
    message = stack.api("POST", f"/channels/{channel}/messages",
                        {"content": "look", "attachments": [file]}, member["token"])["id"]
    retouch = f"/messages/{message}/attachments/{file}"
    world.stream.gather(0.5)
    # `attachments` is no field of an edit, so it is ignored as any field the request lacks.
    status, text = stack.request("PATCH", f"/messages/{message}", {"content": "look", "attachments": []},
                                 member["token"])
    check("an edit that gives files is taken", status == 200, (status, text[:300]))
    files = stack.api("GET", f"/messages/{message}", token=member["token"])["data"]["attachments"]
    check("and leaves the files as they were", files == [file], files)
    check("as does one giving no files",
          stack.status("PATCH", f"/messages/{message}", {"content": "look here"}, member["token"]) == 200)
    check("someone else may not describe the author's file",
          stack.status("PATCH", retouch, {"description": "theirs"}, world.owner["token"]) == 403)
    check("its author may", stack.status("PATCH", retouch, {"description": "a cat"}, member["token"]) == 200)
    heard = of(world.stream.gather(1.0), "attachmentChanged", attachment=file)
    check("and the channel hears it", bool(heard) and heard[-1].get("description") == "a cat", heard)
    world.as_owner("PUT", f"/channels/{channel}/overrides/{world.everyone}",
                   {"allow": [], "deny": ["sendMessages"]})
    world.stream.gather(0.5)
    check("without Send messages a new description is refused",
          stack.status("PATCH", retouch, {"description": "a dog"}, member["token"]) == 403)
    check("but taking one away is not",
          stack.status("PATCH", retouch, {"description": None, "spoiler": True}, member["token"]) == 200)
    check("nor is a file outside the message found through it",
          stack.status("PATCH", f"/messages/{message}/attachments/{message}", {"spoiler": True},
                       member["token"]) == 404)


def invite_codes(world: World, check: Checks) -> None:
    say("an invite's chosen code, which only those who manage invites choose")
    stack, member = world.stack, world.member
    invites = f"/communities/{world.community}/invites"
    code = f"club{world.run}"[:16]
    check("Create invites alone makes an invite with a code the server chooses",
          stack.status("POST", invites, {"expiresAt": None}, member["token"]) == 201)
    check("but not one with a code of the member's choosing",
          stack.status("POST", invites, {"expiresAt": None, "customCode": code}, member["token"]) == 403)
    world.give(world.role("Invite managers", ["manageInvites"]))
    world.stream.gather(0.5)
    check("Manage invites chooses one",
          stack.status("POST", invites, {"expiresAt": None, "customCode": code}, member["token"]) == 201)
    check("which no one may take again",
          stack.status("POST", invites, {"expiresAt": None, "customCode": code},
                       world.owner["token"]) == 409)
    check("and whose expiry its maker changes",
          stack.status("PATCH", f"/invites/{code}", {"expiresAt": None}, member["token"]) == 200)


def usernames(world: World, check: Checks) -> None:
    say("a username, which nobody changes once the account is made")
    stack, member = world.stack, world.member
    # `name` is no field of a profile change, so it is ignored as any field the request lacks.
    check("a profile change giving a username is taken",
          stack.status("PATCH", "/users/@me", {"name": f"renamed{world.run}"}, member["token"]) == 200)
    check("and the name stands",
          stack.api("GET", "/users/@me", token=member["token"])["name"] == member["name"])
    check("while the rest of the profile changes",
          stack.status("PATCH", "/users/@me", {"displayName": "Still me"}, member["token"]) == 200)


def pins_of_deleted_messages(world: World, check: Checks) -> None:
    say("a pinned message deleted, whose pin goes with it")
    stack, member = world.stack, world.member["token"]
    board = world.channel("board")
    pinned = world.post(board, "pinned, then deleted")
    world.as_owner("PUT", f"/messages/{pinned}/pin")
    world.stream.gather(0.8)
    check("the member reads the pin",
          any(p["messageId"] == pinned for p in stack.api("GET", f"/channels/{board}/pins", token=member)["data"]))
    world.as_owner("DELETE", f"/messages/{pinned}")
    got = world.stream.gather(1.0)
    kinds = [(e["serverEvent"], e.get("type")) for e in got]
    pin_gone = [i for i, e in enumerate(got)
                if e["serverEvent"] == "pin" and e.get("type") == "delete" and e.get("messageId") == pinned]
    message_gone = [i for i, e in enumerate(got)
                    if e["serverEvent"] == "message" and e.get("type") == "delete" and e.get("id") == pinned]
    check("deleting the message tells the open stream its pin is gone, once, before the message",
          len(pin_gone) == 1 and len(message_gone) == 1 and pin_gone[0] < message_gone[0], kinds)
    check("a fresh read of the channel's pins lacks it",
          all(p["messageId"] != pinned for p in stack.api("GET", f"/channels/{board}/pins", token=member)["data"]))
    check("and its row is gone, so the place it held among the channel's pins is free",
          stack.sql(f"SELECT count(*) FROM pin WHERE message_id = '{pinned}'") == "0")
    check("another message is pinned after it",
          stack.status("PUT", f"/messages/{world.post(board, 'pinned next')}/pin", token=world.owner["token"]) == 201)


def own_votes_elsewhere(world: World, check: Checks) -> None:
    say("a vote cast from one device, told to the voter's other devices and to nobody else")
    stack, member = world.stack, world.member
    ballot = world.channel("ballot-devices")
    poll = world.as_owner("POST", f"/channels/{ballot}/polls", {
        "question": "Which?", "options": [{"label": "this"}, {"label": "that"}], "multipleChoice": False,
        "allowWriteIns": True, "anonymous": False, "durationSeconds": 3600})["id"]
    other = stack.events(member["token"])
    bystander = stack.events(world.owner["token"])
    for stream in (world.stream, other, bystander):
        stream.gather(0.5)

    def told(stream: EventStream) -> list[tuple[list[int], list[int]]]:
        return [(sorted(e["options"]), sorted(e["writeIns"]))
                for e in of(stream.gather(1.0), "pollVotesChanged", poll=poll)]

    def fresh() -> tuple[list[int], list[int]]:
        included = stack.api("GET", f"/polls/{poll}?include=votes", token=member["token"]).get("included", {})
        return (sorted(v["option"] for v in included.get("pollVotes", [])),
                sorted(w["option"] for w in included.get("ownWriteIns", [])))

    stack.api("PUT", f"/polls/{poll}/votes/0/@me", token=member["token"])
    check("a vote is told to the voter's other device, with the option that is theirs",
          told(other) == [([0], [])] and told(world.stream) == [([0], [])])
    check("as a fresh read says", fresh() == ([0], []))
    stack.api("PUT", f"/polls/{poll}/votes/1/@me", token=member["token"])
    now = fresh()
    check("a second vote on a single-choice poll moves it, and both devices hear where to",
          told(other) == [now] and told(world.stream) == [now] and now == ([1], []), now)
    written = stack.api("POST", f"/polls/{poll}/write-ins", {"label": "another"}, member["token"])["option"]
    now = fresh()
    check("an answer written in is told the same way, the vote moved to it",
          told(other) == [now] and told(world.stream) == [now] and now == ([written], [written]), now)
    stack.api("DELETE", f"/polls/{poll}/write-ins/{written}", token=member["token"])
    now = fresh()
    check("and so is its removal", told(other) == [now] and told(world.stream) == [now] and now[1] == [], now)
    heard = bystander.gather(1.0)
    check("someone who did not vote hears only the poll's tally",
          not of(heard, "pollVotesChanged") and len(of(heard, "poll", type="update", id=poll)) >= 4,
          [e["serverEvent"] for e in heard])
    other.close()
    bystander.close()


def new_channel_overrides(world: World, check: Checks) -> None:
    say("a channel made with overrides, which reach those they let in along with it")
    stack = world.stack
    allowed, denied = world.role("Allowed"), world.role("Denied")
    world.give(allowed)
    outsider = world.recruit("outsider")
    world.as_owner("PUT", f"/communities/{world.community}/members/{outsider['id']}/roles/{denied}")
    outsider_stream = stack.events(outsider["token"])
    outsider_stream.gather(0.5)
    world.stream.gather(0.5)
    overrides = [{"role": world.everyone, "allow": [], "deny": ["viewChannel"]},
                 {"role": denied, "allow": [], "deny": ["viewChannel"]},
                 {"role": allowed, "allow": ["viewChannel"], "deny": []}]
    gated = world.channel("gated", overrides=overrides)

    def shape(override: dict) -> tuple:
        return override["role"], sorted(override["allow"]), sorted(override["deny"])

    got = world.stream.gather(1.0)
    created = [i for i, e in enumerate(got)
               if e["serverEvent"] == "channel" and e.get("type") == "create" and e.get("id") == gated]
    told = [(i, e) for i, e in enumerate(got) if e["serverEvent"] == "channelOverride" and e.get("channel") == gated]
    check("a member the overrides let in receives the channel, once", len(created) == 1,
          [(e["serverEvent"], e.get("type")) for e in got])
    check("and then each of its overrides, once",
          bool(created) and all(i > created[0] and e.get("type") == "create" for i, e in told)
          and sorted(shape(e) for _, e in told) == sorted(shape(o) for o in overrides),
          [(i, shape(e)) for i, e in told])
    read = stack.api("GET", f"/communities/{world.community}?include=channels,roles", token=world.member["token"])
    fresh = [o for o in read.get("included", {}).get("channelOverrides", []) if o["channel"] == gated]
    check("which are what a fresh read of the community gives, field by field",
          sorted(shape(o) for o in fresh) == sorted(shape(e) for _, e in told), fresh)
    heard = outsider_stream.gather(1.0)
    check("a member the overrides shut out receives neither the channel nor its overrides",
          not of(heard, "channel", id=gated) and not of(heard, "channelOverride", channel=gated),
          [e["serverEvent"] for e in heard])
    check("and cannot read it", stack.status("GET", f"/channels/{gated}", token=outsider["token"]) == 404)
    outsider_stream.close()


def bot_deletion_reaches_everyone(world: World, check: Checks) -> None:
    say("a bot made and deleted, told to its owner's other devices and to each community it was in, by a job")
    stack, owner = world.stack, world.owner
    # Made before the owner's stream opens: a connection that joins a community no connection on
    # its server reads is dropped to resume (docs/architecture/event-routing/subjects-and-feed.md).
    elsewhere = world.as_owner("POST", "/communities", {"name": f"Bot's other {world.run}"})["id"]
    neighbour = world.account("dneighbour")
    invite = world.as_owner("POST", f"/communities/{elsewhere}/invites", {})
    stack.api("PUT", f"/communities/{elsewhere}/members/@me",
              {"inviteCode": invite.get("code") or invite.get("id")}, neighbour["token"])
    other = stack.events(owner["token"])
    other.gather(0.5)
    world.stream.gather(0.5)
    made = stack.api("POST", "/users/@me/bots", {"name": f"dbot{world.run}"}, owner["token"])
    bot, bot_token = made["bot"]["id"], made["token"]
    got = other.gather(1.0)
    check("the owner's other device is told of the new bot", len(of(got, "user", type="create", id=bot)) == 1,
          [(e["serverEvent"], e.get("type")) for e in got])
    check("while a member who shares no community with it yet is not",
          not of(world.stream.gather(0.8), "user", id=bot))
    world.as_owner("PUT", f"/communities/{world.community}/members/{bot}", {})
    world.as_owner("PUT", f"/communities/{elsewhere}/members/{bot}", {})
    neighbour_stream = stack.events(neighbour["token"])
    neighbour_stream.gather(0.5)
    world.stream.gather(0.8)
    check("added to the community, the member reads it", stack.status("GET", f"/users/{bot}", token=world.member["token"]) == 200)

    def in_sample() -> bool:
        read = stack.api("GET", "/users/@me/communities?include=members", token=neighbour["token"])
        return any(m["user"] == bot and m["community"] == elsewhere
                   for m in read["included"].get("userCommunities", []))

    check("and a member of its other community finds it among the members", in_sample())
    other.gather(0.3)
    bot_stream = stack.events(bot_token)
    bot_stream.gather(0.5)
    stack.api("DELETE", f"/bots/{bot}", token=owner["token"])
    check("deleting it refuses its token at once", stack.status("GET", "/users/@me", token=bot_token) == 401)
    bot_stream.gather(1.0)
    check("and closes its open stream", bot_stream.closed is not None, bot_stream.closed)
    heard = other.gather(3.0)
    check("the owner's other device is told it is gone", bool(of(heard, "user", type="delete", id=bot)),
          ([(e["serverEvent"], e.get("type")) for e in heard], other.closed))
    for who, stream in (("the member's open stream", world.stream),
                        ("and the open stream of a member of its other community", neighbour_stream)):
        heard = stream.gather(3.0)
        check(f"{who} is told the bot left and is gone, once",
              bool(of(heard, "userCommunity", type="delete", user=bot))
              and len(of(heard, "user", type="delete", id=bot)) == 1,
              [(e["serverEvent"], e.get("type")) for e in heard])
    check("whose fresh read of the members lacks it, as the open stream now does", not in_sample())
    check("and the owner's fresh read of their bots lacks it",
          all(b["id"] != bot for b in stack.api("GET", "/users/@me/bots", token=owner["token"])["data"]))
    other.close()
    neighbour_stream.close()


def bot_profiles_reach_communities(world: World, check: Checks) -> None:
    say("a bot's profile change reaches every community it is in, in the order it was made, by a job")
    stack, owner = world.stack, world.owner
    bot = stack.api("POST", "/users/@me/bots", {"name": f"pbot{world.run}"}, owner["token"])["bot"]["id"]
    world.as_owner("PUT", f"/communities/{world.community}/members/{bot}", {})
    elsewhere = world.as_owner("POST", "/communities", {"name": f"Elsewhere {world.run}"})["id"]
    world.as_owner("PUT", f"/communities/{elsewhere}/members/{bot}", {})
    neighbour = world.account("neighbour")
    invite = world.as_owner("POST", f"/communities/{elsewhere}/invites", {})
    stack.api("PUT", f"/communities/{elsewhere}/members/@me",
              {"inviteCode": invite.get("code") or invite.get("id")}, neighbour["token"])
    neighbour_stream = stack.events(neighbour["token"])
    neighbour_stream.gather(0.5)
    world.stream.gather(0.5)
    first, second = f"Bot the first {world.run}", f"Bot the second {world.run}"
    world.as_owner("PATCH", f"/users/{bot}", {"displayName": first})
    world.as_owner("PATCH", f"/users/{bot}", {"displayName": second})
    for who, stream in (("a member", world.stream), ("and a member of its other community", neighbour_stream)):
        heard = of(stream.gather(3.0), "user", type="update", id=bot)
        check(f"{who} hears both changes, in the order they were made",
              [e.get("displayName") for e in heard] == [first, second], heard)
    check("as a fresh read says",
          stack.api("GET", f"/users/{bot}", token=neighbour["token"])["displayName"] == second)
    neighbour_stream.close()


def profiles_reach_dm_partners(world: World, check: Checks) -> None:
    say("a profile change, told to DM partners who share no community with its user")
    stack = world.stack
    alice, bob, carol, dave = (world.account(name) for name in ("alice", "bob", "carol", "dave"))
    stack.command("admin", "grant", alice["name"])
    stack.command("admin", "allow", "messageAnyUser")
    bob_stream, dave_stream = stack.events(bob["token"]), stack.events(dave["token"])
    bob_stream.gather(0.5)
    dave_stream.gather(0.5)
    made = stack.api("POST", "/users/@me/dms", {"recipients": [bob["id"], carol["id"]]}, alice["token"])
    group = made.get("id") or made["data"]["id"]
    check("a group DM with strangers reaches a partner's open stream", bool(of(bob_stream.gather(1.0), "channel", id=group)))
    carol_stream = stack.events(carol["token"])
    carol_stream.gather(0.5)

    def renamed(stream: EventStream, to: str) -> bool:
        got = of(stream.gather(1.0), "user", type="update", id=alice["id"])
        return len(got) == 1 and got[0].get("displayName") == to

    first = f"Alice the first {world.run}"
    stack.api("PATCH", "/users/@me", {"displayName": first}, alice["token"])
    check("a partner whose stream was open when the DM began hears the name change", renamed(bob_stream, first))
    check("and one whose stream opened after it", renamed(carol_stream, first))
    check("as a fresh read of the partner says",
          stack.api("GET", f"/users/{alice['id']}", token=bob["token"])["displayName"] == first)
    check("while a stranger with no DM hears nothing of them",
          not of(dave_stream.gather(0.8), "user", id=alice["id"]), dave_stream.events)
    stack.api("DELETE", f"/channels/{group}/recipients/@me", token=bob["token"])
    bob_stream.gather(0.8)
    second = f"Alice the second {world.run}"
    stack.api("PATCH", "/users/@me", {"displayName": second}, alice["token"])
    check("once a partner leaves the DM, nothing more of the user reaches them",
          not of(bob_stream.gather(1.0), "user", id=alice["id"]))
    check("while the partner who stayed still hears", renamed(carol_stream, second))
    for stream in (bob_stream, carol_stream, dave_stream):
        stream.close()
    stack.command("admin", "deny", "messageAnyUser")
    stack.command("admin", "revoke", alice["name"])


def scheduled_messages(world: World, check: Checks) -> None:
    say("a message scheduled for later: its author's alone until it is posted, and checked again when it is")
    stack, member, owner = world.stack, world.member, world.owner
    later = world.channel("later")
    other = stack.events(member["token"])
    bystander = stack.events(owner["token"])
    for stream in (world.stream, other, bystander):
        stream.gather(0.5)

    def at(seconds: float) -> str:
        when = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=seconds)
        return when.strftime("%Y-%m-%dT%H:%M:%SZ")

    def schedule(content: str, seconds: float = 3600, token: str = member["token"]) -> tuple[int, dict]:
        status, text = stack.request("POST", f"/channels/{later}/scheduled-messages",
                                     {"content": content, "attachments": [], "sendAt": at(seconds)}, token)
        return status, json.loads(text)

    def told(stream: EventStream) -> list[dict]:
        return [e["scheduled"] for e in of(stream.gather(1.0), "scheduledMessageChanged")]

    def fresh(token: str = member["token"]) -> list[dict]:
        return stack.api("GET", "/users/@me/scheduled-messages", token=token)["data"]

    def said() -> list[str]:
        read = stack.api("GET", f"/channels/{later}/messages?limit=50", token=owner["token"])
        return [m["content"] for m in (read["data"] if isinstance(read, dict) else read)]

    def jobs() -> int:
        return int(stack.sql("SELECT count(*) FROM job WHERE kind = 'releaseHeldMessage'"))

    status, scheduled = schedule("see you tomorrow")
    check("a member schedules a message", status == 201 and scheduled.get("status") == "scheduled", (status, scheduled))
    mine = scheduled["id"]
    check("both of the author's devices are told of it, as a fresh read says",
          told(other) == [scheduled] and told(world.stream) == [scheduled] and fresh() == [scheduled])
    heard = bystander.gather(1.0)
    check("nobody else hears of it", not of(heard, "scheduledMessageChanged") and not of(heard, "message"),
          [e["serverEvent"] for e in heard])
    check("nor finds it among what they scheduled, or in the channel",
          fresh(owner["token"]) == [] and "see you tomorrow" not in said())
    check("and it is not among the messages its author's apps show waiting",
          stack.api("GET", "/users/@me/held-messages", token=member["token"])["data"] == [])
    path = f"/users/@me/scheduled-messages/{mine}"
    check("another cannot read it, give it another time, send it, or delete it",
          [stack.status("GET", path, token=owner["token"]),
           stack.status("PATCH", path, {"sendAt": at(7200)}, owner["token"]),
           stack.status("POST", path + "/send", token=owner["token"]),
           stack.status("DELETE", path, token=owner["token"])] == [404] * 4)
    check("a time under a minute or over two years from now is refused",
          schedule("too soon", 20)[0] == 400 and schedule("too far", 731 * 86400)[0] == 400)

    moved = stack.api("PATCH", path, {"sendAt": at(7200)}, member["token"])
    check("another time is told to both devices, as a fresh read says",
          moved["sendAt"] != scheduled["sendAt"] and told(other) == [moved] and told(world.stream) == [moved]
          and fresh() == [moved], moved)

    # The right to post is checked again when it is posted.
    world.as_owner("PUT", f"/channels/{later}/overrides/{world.everyone}", {"allow": [], "deny": ["sendMessages"]})
    for stream in (world.stream, other, bystander):
        stream.gather(0.5)
    stack.api("POST", path + "/send", token=member["token"])
    check("sent once its author may no longer post there, it fails and is kept",
          eventually(lambda: [m["status"] for m in fresh()] == ["failed"]), fresh())
    failed = fresh()[0]
    check("with why", bool(failed.get("failure")), failed)
    check("which both devices hear, as a fresh read says",
          told(other)[-1:] == [failed] and told(world.stream)[-1:] == [failed])
    heard = bystander.gather(1.0)
    check("and still nobody else hears of it, nor is it posted",
          not of(heard, "scheduledMessageChanged") and not of(heard, "message") and "see you tomorrow" not in said())
    check("a failed one keeps no job", jobs() == 0, jobs())

    world.as_owner("DELETE", f"/channels/{later}/overrides/{world.everyone}")
    for stream in (world.stream, other, bystander):
        stream.gather(0.5)
    stack.api("POST", path + "/send", token=member["token"])
    check("sent again once they may, it is posted", eventually(lambda: "see you tomorrow" in said()), said())
    check("and leaves both devices, as a fresh read says",
          bool(of(other.gather(1.0), "heldMessagePosted", held=mine))
          and bool(of(world.stream.gather(1.0), "heldMessagePosted", held=mine)) and fresh() == [])
    check("everyone in the channel hears the message", bool(of(bystander.gather(1.0), "message", type="create")))

    _, second = schedule("never mind")
    for stream in (world.stream, other):
        stream.gather(0.5)
    deleted = stack.status("DELETE", f"/users/@me/scheduled-messages/{second['id']}", token=member["token"])
    check("one deleted leaves both devices, and its job goes with it",
          deleted == 204 and bool(of(other.gather(1.0), "heldMessageCancelled", held=second["id"]))
          and bool(of(world.stream.gather(1.0), "heldMessageCancelled", held=second["id"]))
          and fresh() == [] and jobs() == 0, (deleted, fresh(), jobs()))

    bot_token = stack.api("POST", "/users/@me/bots", {"name": f"sbot{world.run}"}, member["token"])["token"]
    check("a bot schedules nothing", schedule("from a bot", token=bot_token)[0] == 403)

    # One person keeps at most a hundred.
    statuses = [schedule(f"number {n}")[0] for n in range(101)]
    check("past a hundred scheduled, another is refused",
          statuses[:100] == [201] * 100 and statuses[100] == 400 and len(fresh()) == 100, statuses[-3:])

    # Removed from the community, they can post none of it, and could not find it to delete.
    world.stream.gather(0.5)
    world.as_owner("DELETE", f"/communities/{world.community}/members/{member['id']}")
    check("what a removed member scheduled is dropped", eventually(lambda: fresh() == [], 30), len(fresh()))
    check("each told to their devices", len(of(world.stream.gather(2.0), "heldMessageFailed")) == 100)
    check("and no job is left to post any of it", jobs() == 0, jobs())
    check("nothing of it was posted", not any(text.startswith("number ") for text in said()))
    other.close()
    bystander.close()


def speculative_sends(world: World, check: Checks) -> None:
    say("a message sent while its files upload: its author's alone until each is confirmed, and checked again then")
    stack, member, owner = world.stack, world.member, world.owner
    place = world.channel("uploading")
    other = stack.events(member["token"])
    bystander = stack.events(owner["token"])
    streams = (world.stream, other, bystander)

    def settle() -> None:
        for stream in streams:
            stream.gather(0.5)

    def reserve(data: bytes, token: str = member["token"], name: str = "notes.txt",
                mime: str = "text/plain") -> dict:
        return stack.api("POST", "/attachments", {"fileName": name, "mimeType": mime, "byteSize": len(data)}, token)

    def put(handle: dict, data: bytes) -> None:
        request = urllib.request.Request(handle["uploadUrl"], data=data, method="PUT",
                                         headers={"content-type": handle["contentType"]})
        urllib.request.urlopen(request, timeout=15).close()

    def confirm(handle: dict, token: str = member["token"]) -> int:
        return stack.status("POST", f"/attachments/{handle['id']}/confirm", token=token)

    def send(content: str, handles: list[dict], token: str = member["token"], **more) -> tuple[int, dict]:
        body = {"content": content, "attachments": [h["id"] for h in handles], "mayHold": True, **more}
        status, text = stack.request("POST", f"/channels/{place}/messages", body, token)
        return status, json.loads(text)

    def waiting(token: str = member["token"]) -> list[dict]:
        return stack.api("GET", "/users/@me/held-messages", token=token)["data"]

    def said() -> list[str]:
        read = stack.api("GET", f"/channels/{place}/messages?limit=50", token=owner["token"])
        return [m["content"] for m in (read["data"] if isinstance(read, dict) else read)]

    def changed(stream: EventStream, held: str, seconds: float = 1.0) -> list[dict]:
        return [e["held"] for e in of(stream.gather(seconds), "heldMessageChanged") if e["held"]["id"] == held]

    def jobs() -> int:
        return int(stack.sql("SELECT count(*) FROM job WHERE kind = 'releaseHeldMessage'"))

    settle()
    notes = reserve(b"first notes")
    check("a file still uploading is refused in a message that does not wait for it",
          send("too early", [notes])[0] == 400)
    theirs = reserve(b"the owner's", owner["token"])
    check("as is another's upload in one that does",
          send("not mine", [theirs], awaitUploads=True)[0] == 400)
    status, held = send("sent early", [notes], awaitUploads=True)
    check("a message sent while its file uploads is held for it",
          status == 202 and held.get("waiting") == "uploads" and held.get("awaitedUploads") is True, (status, held))
    check("both of the author's devices are told of it, as a fresh read says",
          changed(other, held["id"]) == [held] and changed(world.stream, held["id"]) == [held]
          and waiting() == [held], waiting())
    heard = bystander.gather(1.0)
    check("nobody else hears of it, or finds it",
          not of(heard, "heldMessageChanged") and not of(heard, "message") and waiting(owner["token"]) == []
          and "sent early" not in said(), [e["serverEvent"] for e in heard])
    check("another cannot cancel it, or confirm its file",
          stack.status("DELETE", f"/users/@me/held-messages/{held['id']}", token=owner["token"]) == 404
          and confirm(notes, owner["token"]) == 404)
    check("its file confirmed before it arrived leaves it waiting", confirm(notes) == 400 and waiting() == [held])
    put(notes, b"first notes")
    check("its file confirmed, it is posted", confirm(notes) == 200 and eventually(lambda: "sent early" in said()),
          said())
    posted = [of(stream.gather(1.5), "heldMessagePosted", held=held["id"]) for stream in (other, world.stream)]
    check("and leaves both devices, as a fresh read says", all(posted) and waiting() == [], posted)
    check("everyone in the channel hears the message", bool(of(bystander.gather(1.0), "message", type="create")))

    # Every file is waited for, and each of two confirmed at once sees the other's.
    first, second = reserve(b"one"), reserve(b"two!")
    _, pair = send("two files", [first, second], awaitUploads=True)
    settle()
    put(first, b"one")
    check("one of two files confirmed leaves it waiting",
          confirm(first) == 200 and waiting() == [pair] and "two files" not in said(), waiting())
    put(second, b"two!")
    check("the other confirmed, it is posted", confirm(second) == 200 and eventually(lambda: "two files" in said()))
    many = [reserve(bytes([65 + n]) * 3) for n in range(6)]
    _, crowd = send("six at once", many, awaitUploads=True)
    for n, handle in enumerate(many):
        put(handle, bytes([65 + n]) * 3)
    done: list[int] = []
    threads = [threading.Thread(target=lambda h=handle: done.append(confirm(h))) for handle in many]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    check("six files confirmed at once post it", done == [200] * 6 and eventually(lambda: "six at once" in said(), 5),
          (done, waiting()))
    settle()

    # A picture's preview holds it once its upload no longer does.
    png = picture()
    photo = reserve(png, name="photo.png", mime="image/png")
    _, framed = send("with a picture", [photo], awaitUploads=True)
    settle()
    put(photo, png)
    confirm(photo)
    told = changed(other, framed["id"], 1.5)
    check("a picture confirmed, its message waits for the preview, as its author's devices are told",
          [h["waiting"] for h in told] == ["preview"] and told[0]["awaitedUploads"] is True, told)
    check("and is posted once that is made", eventually(lambda: "with a picture" in said(), 30))
    settle()

    # Cancelled, or its file deleted, it is never posted.
    gone = reserve(b"never")
    _, cancelled = send("never mind", [gone], awaitUploads=True)
    settle()
    deleted = stack.status("DELETE", f"/users/@me/held-messages/{cancelled['id']}", token=member["token"])
    check("one cancelled leaves both devices, and its job goes with it",
          deleted == 204 and bool(of(other.gather(1.0), "heldMessageCancelled", held=cancelled["id"]))
          and bool(of(world.stream.gather(1.0), "heldMessageCancelled", held=cancelled["id"]))
          and waiting() == [] and jobs() == 0, (deleted, waiting(), jobs()))
    put(gone, b"never")
    check("and its file confirmed afterwards posts nothing",
          confirm(gone) == 200 and not eventually(lambda: "never mind" in said(), 2))
    lost = reserve(b"lost")
    _, orphan = send("its file goes", [lost], awaitUploads=True)
    settle()
    stack.api("DELETE", f"/attachments/{lost['id']}", token=member["token"])
    failed = [of(stream.gather(3.0), "heldMessageFailed", held=orphan["id"]) for stream in (other, world.stream)]
    check("one whose file is deleted is dropped, both devices told why",
          all(failed) and bool(failed[0][0]["detail"]) and waiting() == [] and jobs() == 0, (failed, waiting()))

    # An upload that failed is sent again to another link, for the same attachment.
    retried = reserve(b"second try")
    send("after a retry", [retried], awaitUploads=True)
    again = stack.api("POST", f"/attachments/{retried['id']}/renew", {"byteSize": len(b"second try")},
                      member["token"])
    check("an upload is given another link for the same attachment",
          again["id"] == retried["id"] and again["contentType"] == retried["contentType"], again)
    check("which nobody else is given",
          stack.status("POST", f"/attachments/{retried['id']}/renew", {"byteSize": 10}, owner["token"]) == 404)
    put(again, b"second try")
    check("and its message is posted once it is confirmed",
          confirm(retried) == 200 and eventually(lambda: "after a retry" in said()) and waiting() == [])
    check("a confirmed upload is given no other link",
          stack.status("POST", f"/attachments/{retried['id']}/renew", {"byteSize": 10}, member["token"]) == 404)
    settle()

    # A message scheduled while its file uploads waits for the file first, then for its time.
    def at(seconds: float) -> str:
        when = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(seconds=seconds)
        return when.strftime("%Y-%m-%dT%H:%M:%SZ")

    def scheduled(token: str = member["token"]) -> list[dict]:
        return stack.api("GET", "/users/@me/scheduled-messages", token=token)["data"]

    def told_scheduled(stream: EventStream) -> list[dict]:
        return [e["scheduled"] for e in of(stream.gather(1.0), "scheduledMessageChanged")]

    slow = reserve(b"for later")
    body = {"content": "later, with a file", "attachments": [slow["id"]], "sendAt": at(3600)}
    check("a file still uploading is refused in a scheduled message that does not wait for it",
          stack.status("POST", f"/channels/{place}/scheduled-messages", body, member["token"]) == 400)
    planned = stack.api("POST", f"/channels/{place}/scheduled-messages", {**body, "awaitUploads": True},
                        member["token"])
    check("one that does is uploading, as both devices are told and a fresh read says",
          planned["status"] == "uploading" and told_scheduled(other) == [planned]
          and told_scheduled(world.stream) == [planned] and scheduled() == [planned], planned)
    check("and is not among what waits above the message box", waiting() == [])
    put(slow, b"for later")
    confirm(slow)
    ready = scheduled()
    check("its file confirmed, it is scheduled, as both devices are told",
          [m["status"] for m in ready] == ["scheduled"] and told_scheduled(other) == ready
          and told_scheduled(world.stream) == ready and "later, with a file" not in said(), ready)
    stack.api("POST", f"/users/@me/scheduled-messages/{planned['id']}/send", token=member["token"])
    check("and sent now, it is posted", eventually(lambda: "later, with a file" in said()))
    settle()

    # A slash command waits for the file it takes the same way.
    made = stack.api("POST", "/users/@me/bots", {"name": f"ubot{world.run}"}, owner["token"])
    bot = {"id": made["bot"]["id"], "token": made["token"]}
    world.as_owner("PUT", f"/communities/{world.community}/members/{bot['id']}", {})
    stack.api("PUT", f"/bots/{bot['id']}/commands",
              {"commands": [{"name": "file", "description": "Takes a file",
                             "parameters": [{"name": "what", "description": "The file", "type": "attachmentId"}]}]},
              bot["token"])
    taken = reserve(b"for the bot")
    invocation = {"bot": bot["id"], "name": "file", "arguments": [taken["id"]], "attachments": [taken["id"]]}
    check("a command whose file is still uploading is refused unless it waits for it",
          stack.status("POST", f"/channels/{place}/commands", invocation, member["token"]) == 400)
    status, text = stack.request("POST", f"/channels/{place}/commands", {**invocation, "awaitUploads": True},
                                 member["token"])
    command = json.loads(text)
    check("one that waits is held as a command, shown as it will be",
          status == 202 and command.get("kind") == "command" and command.get("waiting") == "uploads"
          and command.get("content", "").startswith("/file"), (status, command))
    check("as both devices are told", bool(changed(other, command["id"])) and bool(changed(world.stream, command["id"])))
    put(taken, b"for the bot")
    confirm(taken)
    check("and is invoked once its file is confirmed",
          eventually(lambda: any(text.startswith("/file") for text in said())) and waiting() == [], said())
    settle()

    # Waiting for a file gives out, a day after it was sent: brought forward here.
    def give_out(held_id: str) -> None:
        stack.sql(f"UPDATE held_message SET uploads_due = now() WHERE id = '{held_id}'")
        stack.sql(f"UPDATE job SET not_before = now() WHERE kind = 'releaseHeldMessage' AND key = '{held_id}'")

    never = reserve(b"never arrives")
    _, stranded = send("its file never arrives", [never], awaitUploads=True)
    forgotten = stack.api("POST", f"/channels/{place}/scheduled-messages",
                          {"content": "scheduled, its file never arrives", "attachments": [never["id"]],
                           "sendAt": at(3600), "awaitUploads": True}, member["token"])
    settle()
    give_out(stranded["id"])
    give_out(forgotten["id"])
    gave_out = [of(stream.gather(8.0), "heldMessageFailed", held=stranded["id"]) for stream in (other, world.stream)]
    check("one whose file never arrives is dropped when waiting for it gives out, both devices told why",
          all(gave_out) and "24" in gave_out[0][0]["detail"] and waiting() == [], gave_out)
    check("and a scheduled one is kept, failed, with why",
          [(m["status"], bool(m["failure"])) for m in scheduled()] == [("failed", True)], scheduled())
    stack.api("DELETE", f"/users/@me/scheduled-messages/{forgotten['id']}", token=member["token"])
    check("neither leaves a job", jobs() == 0, jobs())
    settle()

    # The right to post is checked again when the files are there.
    late = reserve(b"too late")
    _, refused = send("after the lock", [late], awaitUploads=True)
    settle()
    world.as_owner("PUT", f"/channels/{place}/overrides/{world.everyone}", {"allow": [], "deny": ["sendMessages"]})
    settle()
    put(late, b"too late")
    confirm(late)
    dropped = [of(stream.gather(3.0), "heldMessageFailed", held=refused["id"]) for stream in (other, world.stream)]
    check("confirmed once its author may no longer post there, it is dropped, both devices told",
          all(dropped) and waiting() == [] and "after the lock" not in said(), dropped)
    world.as_owner("DELETE", f"/channels/{place}/overrides/{world.everyone}")

    # One person keeps a bounded number waiting, and none of it outlives their membership.
    pending = reserve(b"shared")
    statuses = [send(f"waiting {n}", [pending], awaitUploads=True)[0] for n in range(51)]
    check("past fifty waiting for their files, another is refused",
          statuses[:50] == [202] * 50 and statuses[50] == 400 and len(waiting()) == 50, statuses[-3:])
    world.stream.gather(0.5)
    world.as_owner("DELETE", f"/communities/{world.community}/members/{member['id']}")
    check("what a removed member had waiting is dropped", eventually(lambda: waiting() == [], 30), len(waiting()))
    check("each told to their devices", len(of(world.stream.gather(2.0), "heldMessageFailed")) == 50)
    check("and no job is left to post any of it", jobs() == 0, jobs())
    put(pending, b"shared")
    check("nor is any of it posted when the file arrives",
          confirm(pending) == 200 and not any(text.startswith("waiting ") for text in said()))
    other.close()
    bystander.close()


def view_all_channels(world: World, check: Checks) -> None:
    say("View all channels given by a role, then taken away by editing it and by taking it")
    stack, member = world.stack, world.member
    hide = {"allow": [], "deny": ["viewChannel"]}
    vault = world.as_owner("POST", f"/communities/{world.community}/categories", {"name": "Vault", "sortIndex": 9})["id"]
    world.as_owner("PUT", f"/categories/{vault}/overrides/{world.everyone}", hide)
    secret = world.channel("secret", category=vault)
    seers = world.role("Seers")
    # Denied View channel and Send messages to the very role that gives View all channels.
    sealed = world.channel("sealed", overrides=[{"role": world.everyone, **hide},
                                                {"role": seers, "allow": [], "deny": ["viewChannel", "sendMessages"]}])
    room = world.channel("hidden-call", ty="voice", overrides=[{"role": world.everyone, **hide}])
    world.give(seers)
    world.stream.gather(0.8)
    check("before the role allows it, the member reads none of them",
          not any(world.member_sees(c) for c in (secret, sealed, room)))

    def categories() -> list[str]:
        read = stack.api("GET", f"/communities/{world.community}?include=categories", token=member["token"])
        return [c["id"] for c in read.get("included", {}).get("categories", [])]

    world.as_owner("PATCH", f"/roles/{seers}", {"permissions": ["viewAllChannels"]})
    got = world.stream.gather(1.0)
    check("allowing it reaches the member's open stream, which reads the community again on it",
          any("viewAllChannels" in e.get("permissions", []) for e in of(got, "role", id=seers)),
          [e["serverEvent"] for e in got])
    check("the member reads every channel hidden from them, and finds each in the community's read",
          all(world.member_sees(c) and world.listed(c) for c in (secret, sealed, room)))
    check("and the hidden category", vault in categories()
          and stack.status("GET", f"/categories/{vault}", token=member["token"]) == 200)
    check("and hears what is said in them", world.hears_message(secret) and world.hears_message(sealed))
    posts = f"/channels/{{}}/messages"
    check("the overrides still decide the rest: they post where everyone may",
          stack.status("POST", posts.format(secret), {"content": "hello", "attachments": []}, member["token"]) == 201)
    check("and not where their role is denied Send messages",
          stack.status("POST", posts.format(sealed), {"content": "hello", "attachments": []}, member["token"]) == 403)
    wait_for("a voice server offer",
             lambda: stack.status("POST", f"/channels/{room}/voice/join", {}, member["token"]) == 200, 90)
    call = join(stack, stack.api("POST", f"/channels/{room}/voice/join", {}, member["token"])["token"])
    check("they join the hidden channel's call", frame_of(call, "ready") is not None)
    world.as_owner("PATCH", f"/roles/{seers}", {"permissions": []})
    got = world.stream.gather(1.0)
    check("taking it from the role reaches the member", bool(of(got, "role", id=seers)))
    kicked = frame_of(call, "kicked", 10)
    check("and removes them from the call, saying why",
          kicked is not None and kicked.get("reason") == "accessLost", kicked)
    call.close()
    check("they read none of the channels again, nor find them",
          not any(world.member_sees(c) or world.listed(c) for c in (secret, sealed, room)))
    check("nor the category", vault not in categories())
    check("nor hear them", not world.hears_message(secret) and not world.hears_message(sealed))
    world.as_owner("PATCH", f"/roles/{seers}", {"permissions": ["viewAllChannels"]})
    world.stream.gather(0.8)
    check("allowed again, they read them", world.member_sees(secret))
    world.as_owner("DELETE", f"/communities/{world.community}/members/{member['id']}/roles/{seers}")
    got = world.stream.gather(1.0)
    check("taking the role from them reaches them", bool(of(got, "userCommunity")))
    check("and with it they read none of them", not any(world.member_sees(c) for c in (secret, sealed, room)))
    check("nor hear them", not world.hears_message(secret))


def widened_access(world: World, check: Checks) -> None:
    say("what widens a member's access says so on their open stream, and nothing else does")
    stack, member = world.stack, world.member
    # Open throughout, as a client is: a member who never gains anything here.
    bystander = world.recruit("bystander")
    watching = stack.events(bystander["token"])
    watching.gather(0.5)
    hide = {"allow": [], "deny": ["viewChannel"]}
    staff = world.role("Staff")
    secret = world.channel("widened", overrides=[{"role": world.everyone, **hide}])
    said = world.post(secret, "for staff")
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", {"allow": ["viewChannel"], "deny": []})
    world.stream.gather(0.8)
    check("the member is refused the channel and its message, as their client marks missing",
          not world.member_sees(secret)
          and stack.status("GET", f"/messages/{said}", token=member["token"]) in (403, 404))
    world.give(staff)
    got = world.stream.gather(1.0)
    check("given the role, their own membership event says it widens their access there",
          world.stream.widened(of(got, "userCommunity", user=member["id"])) == [world.community],
          [e["serverEvent"] for e in got])
    check("and asked again, the channel and the message are theirs, as a fresh read shows",
          world.member_sees(secret) and world.listed(secret)
          and stack.status("GET", f"/messages/{said}", token=member["token"]) == 200)
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", hide)
    got = world.stream.gather(1.0)
    check("an override shutting them out reaches them, widening nothing",
          len(of(got, "channelOverride", channel=secret)) == 1 and not world.stream.widened(got))
    world.as_owner("PUT", f"/channels/{secret}/overrides/{staff}", {"allow": ["viewChannel"], "deny": []})
    got = world.stream.gather(1.0)
    check("letting the role back in says it widens their access",
          world.stream.widened(of(got, "channelOverride", channel=secret)) == [world.community]
          and world.member_sees(secret))
    world.as_owner("PATCH", f"/roles/{staff}", {"permissions": ["manageInvites"]})
    got = world.stream.gather(1.0)
    check("a permission given to a role they hold says so too",
          world.stream.widened(of(got, "role", id=staff)) == [world.community], got)
    world.as_owner("PATCH", f"/roles/{staff}", {"permissions": []})
    got = world.stream.gather(1.0)
    check("and taking it away does not", bool(of(got, "role", id=staff)) and not world.stream.widened(got))
    watching.gather(0.5)
    # Its own join, replayed to the stream it opened just after, rightly widened its access.
    since_joining = [e for e in watching.events
                     if not (e["serverEvent"] == "userCommunity" and e.get("user") == bystander["id"])]
    check("while the bystander, open throughout, was told of nothing widening",
          not watching.widened(since_joining),
          [(event["serverEvent"], event.get("id")) for event, _ in watching.widenings])
    check("and reads the channel it did not gain as refused still", stack.status(
        "GET", f"/channels/{secret}", token=bystander["token"]) == 404)
    vault = world.as_owner("POST", f"/communities/{world.community}/categories", {"name": "Vault", "sortIndex": 9})["id"]
    world.as_owner("PUT", f"/categories/{vault}/overrides/{world.everyone}", hide)
    moved = world.channel("moved-out", category=vault)
    world.stream.gather(0.8)
    world.as_owner("PATCH", f"/channels/{moved}", {"parentCategory": None})
    got = world.stream.gather(1.0)
    check("a channel moved out of a category hidden from them says it widens their access",
          world.stream.widened(of(got, "channel", id=moved)) == [world.community] and world.member_sees(moved))
    got = watching.gather(0.5)
    check("as it does to the bystander, whom it shows the channel too",
          watching.widened(of(got, "channel", id=moved)) == [world.community])
    newcomer = world.account("newcomer")
    joining = stack.events(newcomer["token"])
    joining.gather(0.3)
    invite = world.as_owner("POST", f"/communities/{world.community}/invites", {})
    stack.api("PUT", f"/communities/{world.community}/members/@me",
              {"inviteCode": invite.get("code") or invite.get("id")}, newcomer["token"])
    got = joining.gather(1.0)
    check("joining says it widens the joiner's access, on their open stream",
          joining.widened(of(got, "userCommunity", user=newcomer["id"])) == [world.community],
          [e["serverEvent"] for e in got])
    watching.close()
    joining.close()


SCENARIOS = [private_channels, granting_and_revoking, edits_after_send, moves_and_categories, hidden_categories, hidden_managers,
             role_grants, view_all_channels, widened_access,
             poll_votes, poll_write_ins, deleted_parents, first_replies, thread_echoes, replies, calls, lost_voice_servers, attachments,
             operators, deployment_settings, deployment_profile, deployment_documents, sign_ins, removal, presence, chosen_presence, lost_presence_keys, lost_presence_hints, channel_online, plugin_catalogue, typing, channel_mana, name_colours, dual_invites, device_links, device_link_waits, typed_device_links,
             passkeys, security_changes, patches_that_change_nothing,
             nicknames, review_powers, evidence, ban_ranks, banned_owners_bots, deployment_ban_sign_ins, bot_transfers, moderator_ranks, ban_deletions, standing_bans, system_account_bans, community_takedowns, community_bulk_bans, deployment_bulk_bans, job_preview, dm_reads, frequent_emoji, emoji_deletions,
             group_dm_moderators, plugins, profile_annotations, calendar_channels, blackjack_tables, plugin_removal, email, invite_previews,
             deleted_communities, previews, icons, uploads, saved_messages, thread_follows, activity_feed, activity_views,
             marking_unread, events_carry_what_they_show, join_messages, identity_providers, sent_files, invite_codes, usernames, large_communities,
             pins_of_deleted_messages, own_votes_elsewhere, new_channel_overrides, bot_deletion_reaches_everyone,
             profiles_reach_dm_partners, bot_profiles_reach_communities, scheduled_messages, speculative_sends]


def shard(text: str) -> tuple[int, int]:
    """`K/N`, the K-th of N parts, counted from 1."""
    part, slash, parts = text.partition("/")
    if not (slash and part.isdecimal() and parts.isdecimal() and 1 <= int(part) <= int(parts)):
        raise argparse.ArgumentTypeError(f"{text!r} is not K/N with 1 <= K <= N")
    return int(part), int(parts)


def main() -> None:
    parser = argparse.ArgumentParser(description="Check that changes to access reach everything already open.")
    parser.add_argument("--bin", type=Path, required=True, help="the directory holding the binaries")
    parser.add_argument("--start-services", action="store_true", help="docker compose up the services first")
    deployments.add_arguments(parser)
    parser.add_argument("--only", help="the scenarios to run, comma separated by name; every one when absent")
    parser.add_argument("--media", choices=["s3", "directory"],
                        help="where the deployment keeps files: S3 (SeaweedFS), or a directory it serves itself; "
                             "S3 for the full deployment and a directory for aspen-ul when not given")
    parser.add_argument("--shard", type=shard, default=(1, 1), metavar="K/N",
                        help="run the K-th of N parts of the scenarios (every N-th from the K-th), for runs "
                             "on N machines at once; the whole when absent")
    args = parser.parse_args()
    only = None if args.only is None else {name.strip() for name in args.only.split(",")}
    if only is not None and (unknown := only - {scenario.__name__ for scenario in SCENARIOS}):
        parser.error(f"--only names no scenario: {', '.join(sorted(unknown))}")
    part, parts = args.shard
    if not args.ul and shutil.which("docker") is None:
        sys.exit("permissions: docker is required")
    deployments.prepare_services(args, args.start_services, args.media)
    dev_ca.authority()
    check = Checks()
    try:
        say("starting aspen-ul" if args.ul else
            "starting a database and a NATS of its own, the chat server, and the voice server")
        with deployments.deployment(args, "permissions", PORTS, SETTINGS, public_host="localhost",
                                    media=args.media) as stack:
            run = format(int(time.time() * 1000) % 36**6, "x")
            for index, scenario in enumerate(SCENARIOS):
                if only is not None and scenario.__name__ not in only:
                    continue
                # Taken in turn rather than in runs, so each part holds a fair share of the long
                # scenarios, which lie together.
                if index % parts != part - 1:
                    continue
                # Each starts from a community and accounts of its own, so one that fails, or stops
                # on a request refused, leaves the rest fair.
                try:
                    scenario(World(stack, f"{run}s{index:02d}"), check)
                except Failed as stopped:
                    check(f"{scenario.__name__} ran to its end", False, stopped)
            if check.failed:
                raise Failed(f"{len(check.failed)} of {check.passed + len(check.failed)} checks failed")
        say(f"passed: {check.passed} checks")
    except Failed as failure:
        say(f"FAILED: {failure}")
        for what in check.failed:
            say(f"  {what}")
        sys.exit(1)


if __name__ == "__main__":
    main()
