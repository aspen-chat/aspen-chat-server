"""The people of a run and what they post, over the deployment's REST API, outside the sandbox."""

from __future__ import annotations

import json
import struct
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import zlib
from dataclasses import dataclass, field
from pathlib import Path

PASSWORD = "correct horse battery staple"
API = "/api/v1"


def png(width: int, height: int, colour: tuple[int, int, int]) -> bytes:
    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    rows = (b"\0" + bytes(colour) * width) * height
    return b"".join(
        (
            b"\x89PNG\r\n\x1a\n",
            chunk(b"IHDR", header),
            chunk(b"IDAT", zlib.compress(rows)),
            chunk(b"IEND", b""),
        )
    )


def device(origin: str) -> str:
    """The credential a request without a session presents, as `scripts/` earns one."""
    sys.path.append(str(Path(__file__).resolve().parents[5] / "scripts"))
    import device_credential

    def post(method: str, path: str, body: dict) -> tuple[int, str]:
        headers = {"Content-Type": "application/json"}
        answer = send(f"{origin}{API}{path}", method, json.dumps(body).encode(), headers)
        return 200, json.dumps(answer)

    return device_credential.earn(post)


class Person:
    def __init__(self, origin: str, device: str, name: str, display: str):
        self.origin, self.device, self.token = origin, device, None
        self.name, self.display = name, display
        self.call(
            "POST", "/users", {"name": name, "password": PASSWORD, "displayName": display}
        )
        session = self.call("POST", "/auth/login", {"username": name, "password": PASSWORD})
        self.token, self.id = session["sessionToken"], session["userId"]

    def call(self, method: str, path: str, body: object = None) -> dict:
        data = None if body is None else json.dumps(body).encode()
        headers = {"Content-Type": "application/json"} if data else {}
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        else:
            headers["Aspen-Device"] = self.device
        return send(f"{self.origin}{API}{path}", method, data, headers)

    def post(self, channel: str, content: str, **more: object) -> str:
        body = {"content": content, "attachments": [], **more}
        return self.call("POST", f"/channels/{channel}/messages", body)["id"]

    def upload(self, kind: str, data: bytes, **more: object) -> str:
        body = {"byteSize": len(data), "mimeType": "image/png", **more}
        held = self.call("POST", f"/{kind}", body)
        stored = {"Content-Type": held.get("contentType") or "image/png"}
        send(held["uploadUrl"], "PUT", data, stored)
        self.call("POST", f"/{kind}/{held['id']}/confirm")
        return held["id"]

    def picture(self, name: str, description: str | None = None) -> str:
        width, height = 320, 200
        data = png(width, height, (90, 140, 200))
        held = self.upload("attachments", data, fileName=name, width=width, height=height)
        if description:
            self.call("PATCH", f"/attachments/{held}", {"description": description})
        return held

    def react(self, message: str, emoji: str) -> None:
        emoji = urllib.parse.quote(emoji, safe="")
        self.call("PUT", f"/messages/{message}/reactions/{emoji}/@me")


def send(url: str, method: str, data: bytes | None, headers: dict[str, str]) -> dict:
    request = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            answer = response.read()
            held = "json" in (response.headers.get("Content-Type") or "")
            return json.loads(answer) if answer and held else {}
    except urllib.error.HTTPError as error:
        raise RuntimeError(f"{method} {url}: {error.code} {error.read().decode()[:400]}") from error


@dataclass
class Posted:
    """A message as it must be heard: the words Orca says of it in order to be read at all, and those
    it must never say."""

    kind: str
    says: str
    never: str = ""


@dataclass
class World:
    """What the app is signed in to, for the sandbox to read."""

    origin: str
    name: str
    password: str
    other: str
    # The channel of `posted`, oldest first, and another to leave it for.
    channel: str
    elsewhere: str
    posted: list[Posted] = field(default_factory=list)
    conversation: str = ""
    # A session of the person signed in as, which writes as another of their devices.
    token: str = ""

    def prefer(self, **values: object) -> None:
        """Writes the account's preferences from another device: a JSON Merge Patch, so `None`
        clears one."""
        headers = {"Content-Type": "application/json", "Authorization": f"Bearer {self.token}"}
        body = json.dumps(values).encode()
        send(f"{self.origin}{API}/users/@me/preferences", "PATCH", body, headers)


def make(origin: str) -> World:
    """Two people, `Maya Reed`, whom the app signs in as, and `Tomas Bell`, with a community, a DM,
    one message of each kind, and two messages pinned and two saved."""
    tag = str(time.time_ns())[-10:-3]
    earned = device(origin)
    maya = Person(origin, earned, f"maya{tag}", "Maya Reed")
    tomas = Person(origin, earned, f"tomas{tag}", "Tomas Bell")
    community = maya.call("POST", "/communities", {"name": "Aspen Grove"})
    here = f"/communities/{community['id']}"
    invite = maya.call("POST", f"{here}/invites", {})
    tomas.call("PUT", f"{here}/members/@me", {"inviteCode": invite["code"]})

    def channel(name: str, place: int, ty: str = "text") -> str:
        body = {"community": community["id"], "name": name, "sortIndex": place, "ty": ty}
        return maya.call("POST", "/channels", body)["id"]

    kinds, news = channel("kinds", 1), channel("news", 2)
    channel("Lounge", 3, "voice")
    leaf = {"name": "leaf", "icon": maya.upload("icons", png(64, 64, (60, 160, 70)))}
    emoji = maya.call("POST", f"{here}/emoji", leaf)["id"]

    posted: list[Posted] = []

    def heard(kind: str, by: Person, says: str, never: str = "") -> None:
        posted.append(Posted(kind, f"{by.display} {says}", never))

    maya.post(kinds, "Good morning, is everyone around?")
    heard("plain text", maya, "Good morning is everyone around")
    tomas.post(kinds, "The notes are at https://example.com/release today.")
    heard("a link", tomas, "The notes are at https example com release today")
    maya.post(kinds, f"Thanks <@{tomas.id}>, I will read them.")
    heard("a mention", maya, "Thanks Tomas Bell I will read them")
    tomas.post(kinds, f"Well done <:{emoji}>")
    heard("a custom emoji", tomas, "Well done leaf")
    maya.post(kinds, "The ending is ||everyone lives|| after all.")
    heard("a spoiler", maya, "The ending is hidden spoiler after all", never="everyone lives")
    tomas.post(kinds, "Run this:\n```sh\ncargo test\ncargo build\n```")
    heard("code", tomas, "Run this cargo test cargo build")
    jobs = maya.post(kinds, "To do:\n\n- buy milk\n- water the tree")
    heard("a list", maya, "To do buy milk water the tree")
    tomas.post(kinds, "I can do that one.", replyTo=jobs)
    heard("a reply", tomas, "Replying to Maya Reed I can do that one")
    lake = maya.picture("lake.png", "A lake at dawn")
    maya.post(kinds, "Look at this", attachments=[lake])
    heard("a picture described", maya, "Look at this Image A lake at dawn")
    maya.post(kinds, "And at this", attachments=[maya.picture("harbour.png")])
    heard("a picture not described", maya, "And at this Image harbour png")
    question = {
        "question": "Where shall we meet?",
        "options": [{"label": "The park"}, {"label": "The library"}],
        "multipleChoice": False,
        "allowWriteIns": False,
        "anonymous": False,
        "durationSeconds": 86_400,
    }
    tomas.call("POST", f"/channels/{kinds}/polls", question)
    heard("a poll", tomas, "Poll Where shall we meet The park The library")
    shipped = maya.post(kinds, "We shipped it")
    tomas.react(shipped, "👍")
    maya.react(shipped, "👍")
    heard("reactions", maya, "We shipped it Reactions 2")
    tomas.post(kinds, "## Plans\n\nWe go **north** first.\n\n> Pack light")
    heard("a heading and a quote", tomas, "Plans We go north first Quote Pack light")
    maya.post(kinds, f"مرحبا <@{tomas.id}> هذا هو الرابط الجديد")
    heard("Arabic", maya, "مرحبا Tomas Bell هذا هو الرابط الجديد")
    edited = tomas.post(kinds, "We meat at noon")
    tomas.call("PATCH", f"/messages/{edited}", {"content": "We meet at noon"})
    heard("an edited message", tomas, "We meet at noon Edited", never="meat")
    soup = maya.post(kinds, "Who brings the soup?")
    maya.call("PUT", f"/messages/{soup}/thread")
    reply = {"content": "I will bring it", "attachments": []}
    tomas.call("POST", f"/messages/{soup}/thread/messages", reply)
    heard("a thread's start", maya, "Who brings the soup 1 reply")

    opened = maya.post(news, "The news channel is open")
    tomas.post(news, f"Welcome <@{maya.id}>")
    # Two rows in each of the lists of messages out of their channels, whose keys are their own.
    for message in (jobs, shipped):
        maya.call("PUT", f"/messages/{message}/pin")
    for message in (jobs, opened):
        maya.call("PUT", f"/users/@me/saved-messages/{message}")
    dm = maya.call("POST", "/users/@me/dms", {"recipients": [tomas.id]})["id"]
    tomas.post(dm, "Hello from the DM")
    return World(
        origin,
        maya.name,
        PASSWORD,
        tomas.display,
        "kinds",
        "news",
        posted,
        "Hello from the DM",
        maya.token,
    )
