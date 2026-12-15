#!/usr/bin/env python3
"""Seeds a "Memory probe" community with one channel per message type, each filled to the
client's window cap (300), for measuring a client's memory (`main.rs` beside this says how).

    seed.py --origin http://127.0.0.1:19300 --media DIR --state seeded.json [channel ...]

The content is the TypeScript client's 2026-10 memory audit's, made by the same seed, so the
clients are measured over the same messages: the same random seed, words, pictures, and order.
`--media` holds `img/` (the pictures) and `emoji/` (the custom emoji) that audit posted. It
registers its two accounts, bob1024 (who owns the community) and kate1024. Rate limits must be
suspended (`limits suspend --scope all`) and channel mana raised past a burst of 300 messages
(`settings set --mana-max ... --mana-max-recharge ...`). Each picture and link waits for its
preview, as a person's would have one: the deployment previews a limited number at a time and
skips the rest."""
import argparse, json, os, random, sys, time, urllib.parse, urllib.request

arguments = argparse.ArgumentParser()
arguments.add_argument("--origin", required=True, help="the deployment's public URL")
arguments.add_argument("--media", required=True, help="the directory holding img/ and emoji/")
arguments.add_argument("--state", required=True, help="where the ids made are kept, read again by a later run")
arguments.add_argument("only", nargs="*", help="the channels to fill; every one when none is named")
options = arguments.parse_args()
ORIGIN = options.origin.rstrip("/")
API = ORIGIN + "/api/v1"
MEDIA = options.media
PASSWORD = "hunter22!!"
N = 300
random.seed(1024)


def call(method, path, token=None, body=None, raw=None, ctype=None, url=None):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url or API + path, data=data, method=method)
    if token:
        req.add_header("Authorization", "Bearer " + token)
    if data is not None:
        req.add_header("Content-Type", ctype or "application/json")
    for attempt in range(6):
        try:
            with urllib.request.urlopen(req, timeout=60) as r:
                text = r.read()
                return json.loads(text) if text and r.headers.get_content_type().endswith("json") else None
        except urllib.error.HTTPError as e:
            msg = e.read().decode()[:300]
            if e.code in (429, 500, 502, 503) and attempt < 5:
                time.sleep(1 + attempt)
                continue
            raise SystemExit(f"{method} {path} -> {e.code} {msg}")


def register(user):
    """Makes the account, or finds it made by an earlier run."""
    req = urllib.request.Request(API + "/users", data=json.dumps({"name": user, "password": PASSWORD}).encode(),
                                 method="POST", headers={"Content-Type": "application/json"})
    try:
        urllib.request.urlopen(req, timeout=60).read()
    except urllib.error.HTTPError as e:
        problem = json.loads(e.read() or b"{}")
        if e.code != 409:
            raise SystemExit(f"registering {user} -> {e.code} {problem}")


def login(user):
    register(user)
    r = call("POST", "/auth/login", body={"username": user, "password": PASSWORD})
    return r["sessionToken"], r["userId"]


bob, bob_id = login("bob1024")
kate, kate_id = login("kate1024")

state_path = options.state
state = json.load(open(state_path)) if os.path.exists(state_path) else {}
if "community" not in state:
    c = call("POST", "/communities", bob, {"name": "Memory probe"})
    state["community"] = c["id"]
    inv = call("POST", f"/communities/{c['id']}/invites", bob, {})
    call("PUT", f"/communities/{c['id']}/members/@me", kate, {"inviteCode": inv["code"]})
    state["channels"] = {}
community = state["community"]
save = lambda: json.dump(state, open(state_path, "w"), indent=1)
save()


def upload(token, path, mime, kind="attachments", w=None, h=None):
    body = {"mimeType": mime, "byteSize": os.path.getsize(path)}
    if kind == "attachments":
        body["fileName"] = os.path.basename(path)
        if w:
            body.update(width=w, height=h)
    handle = call("POST", "/" + kind, token, body)
    call("PUT", None, raw=open(path, "rb").read(), ctype=handle.get("contentType") or mime, url=handle["uploadUrl"])
    call("POST", f"/{kind}/{handle['id']}/confirm", token)
    if kind == "attachments" and mime.startswith("image/"):
        for _ in range(80):
            if call("GET", f"/attachments/{handle['id']}", token).get("preview"):
                break
            time.sleep(0.25)
    return handle["id"]


# Custom emoji, made once.
if "emoji" not in state:
    files = sorted(os.listdir(os.path.join(MEDIA, "emoji")))
    state["emoji"] = []
    for i, f in enumerate(files):
        icon = upload(bob, os.path.join(MEDIA, "emoji", f), "image/png", kind="icons")
        e = call("POST", f"/communities/{community}/emoji", bob, {"name": f"probe{i:02d}", "icon": icon})
        state["emoji"].append(e["id"])
    save()
EMOJI = state["emoji"]
UNICODE = ["👍", "❤️", "😂", "🎉", "🔥", "👀", "🙏", "😮", "✅", "🚀", "🌲", "🍂", "💯", "🤔", "😢", "🥳"]

WORDS = ("aspen grove root ring leaf bark branch trunk canopy quaking clone shoot river stone meadow "
         "summit trail campfire lantern compass harbor signal relay cluster shard window queue deploy "
         "server voice screen share reaction poll thread channel message member role invite").split()


def sentence(lo=4, hi=18):
    return " ".join(random.choice(WORDS) for _ in range(random.randint(lo, hi))).capitalize() + random.choice([".", "!", "?", "", "…"])


def plain():
    r = random.random()
    if r < 0.6:
        return sentence(2, 14)
    if r < 0.9:
        return " ".join(sentence() for _ in range(random.randint(2, 4)))
    return "\n\n".join(" ".join(sentence() for _ in range(4)) for _ in range(random.randint(2, 4)))


def rich():
    w = lambda: random.choice(WORDS)
    parts = [
        f"**{w()} {w()}** and *{w()}* with `inline_{w()}()` and ~~{w()}~~",
        "\n".join(f"- {sentence(2, 6)}" for _ in range(random.randint(2, 5))),
        "\n".join(f"{i}. {sentence(2, 6)}" for i in range(1, random.randint(3, 6))),
        "> " + sentence() + "\n> " + sentence(),
        f"| {w()} | {w()} | {w()} |\n|---|---|---|\n" + "\n".join(f"| {w()} | {random.randint(1, 999)} | {w()} |" for _ in range(3)),
        f"||{sentence(3, 8)}|| spoiler, and <@{kate_id}> tagged",
        f"### {sentence(2, 4)}\n{sentence()}",
        f"see <https://example.org/{w()}/{w()}> and <@{bob_id}>",
    ]
    return "\n\n".join(random.sample(parts, random.randint(2, 4)))


CODE = {
    "rust": "fn {n}(input: &[u8]) -> Result<Vec<u8>, Error> {{\n    let mut out = Vec::with_capacity(input.len());\n    for (i, b) in input.iter().enumerate() {{\n        if *b == b'\\n' {{ continue; }}\n        out.push(b.wrapping_add(i as u8));\n    }}\n    Ok(out)\n}}",
    "typescript": "export async function {n}(store: RecordStore, id: string): Promise<Message | undefined> {{\n  const cached = store.message(id);\n  if (cached) return cached;\n  const {{ data, error }} = await client.GET(\"/messages/{{message}}\", {{ params: {{ path: {{ message: id }} }} }});\n  if (error) throw new Error(error.detail);\n  return data;\n}}",
    "python": "def {n}(rows):\n    totals = {{}}\n    for row in rows:\n        key = (row['kind'], row['label'])\n        totals[key] = totals.get(key, 0) + row['kb']\n    return sorted(totals.items(), key=lambda kv: -kv[1])",
    "json": "{{\n  \"name\": \"{n}\",\n  \"enabled\": true,\n  \"limits\": {{ \"requests\": 120, \"per_seconds\": 60 }},\n  \"tags\": [\"aspen\", \"probe\", \"memory\"]\n}}",
    "sql": "SELECT m.id, m.content, count(r.*) AS reactions\nFROM message m\nLEFT JOIN react r ON r.message_id = m.id\nWHERE m.channel_id = $1 AND m.id < $2\nGROUP BY m.id\nORDER BY m.id DESC\nLIMIT 50; -- {n}",
}


def code():
    lang = random.choice(list(CODE))
    body = CODE[lang].format(n=f"{random.choice(WORDS)}_{random.randint(1, 9999)}")
    return f"{sentence(3, 8)}\n```{lang}\n{body}\n```"


images = sorted(os.listdir(os.path.join(MEDIA, "img")))
SIZES = {"photo": (1600, 1067), "shot": (1920, 1080), "tall": (1080, 1620)}


def image_msg(token, idx, count=1):
    ids = []
    for k in range(count):
        f = images[(idx * 3 + k) % len(images)]
        w, h = SIZES[f.split("_")[0]]
        mime = "image/png" if f.endswith("png") else "image/jpeg"
        ids.append(upload(token, os.path.join(MEDIA, "img", f), mime, w=w, h=h))
    return ids


WIKI = ["Populus_tremuloides", "Pando_(tree)", "Rust_(programming_language)", "TypeScript", "PostgreSQL",
        "WebRTC", "Electron_(software_framework)", "Qt_(software)", "Flutter_(software)", "Chromium_(web_browser)",
        "Raspberry_Pi", "Discord", "Matrix_(protocol)", "IRC", "XMPP", "Opus_(audio_format)", "H.264", "AV1",
        "WebAssembly", "Linux", "Arch_Linux", "Kubernetes", "Docker_(software)", "NATS_Messaging", "Tokio_(software)",
        "React_(software)", "Tailwind_CSS", "Unicode", "Emoji", "Markdown", "JSON", "OpenAPI_Specification",
        "Mount_Rainier", "Yellowstone_National_Park", "Colorado", "Rocky_Mountains", "Aspen,_Colorado", "Birch",
        "Forest", "Photosynthesis", "Moose", "Elk", "Black_bear", "Bald_eagle", "Salmon", "Glacier", "Volcano",
        "Northern_lights", "Milky_Way", "Saturn"]
YOUTUBE = ["dQw4w9WgXcQ", "jNQXAC9IVRw", "9bZkp7q19f0", "kJQP7kiw5Fk", "OPf0YbXqDm0", "fJ9rUzIMcZQ", "hTWKbfoikeg", "60ItHLz5WEA"]


def link():
    if random.random() < 0.2:
        return f"{sentence(2, 8)} https://www.youtube.com/watch?v={random.choice(YOUTUBE)}"
    return f"{sentence(2, 8)} https://en.wikipedia.org/wiki/{random.choice(WIKI)}"


def emoji_text():
    pick = lambda: f"<:{random.choice(EMOJI)}>"
    return f"{sentence(2, 8)} {pick()} {random.choice(UNICODE)} {pick()}{pick()}"


def post(channel, token, content, attachments=()):
    return call("POST", f"/channels/{channel}/messages", token, {"content": content, "attachments": list(attachments)})


def post_link(channel, token, content):
    """Posts and waits for the link's preview."""
    m = post(channel, token, content)
    for _ in range(40):
        time.sleep(0.25)
        if call("GET", f"/messages/{m['id']}", token)["data"]["linkPreviews"]:
            break
    return m


def react(token, message, emoji):
    call("PUT", f"/messages/{message}/reactions/{urllib.parse.quote(emoji, safe='')}/@me", token)


def poll(channel, token):
    opts = [{"label": sentence(1, 4), "emoji": random.choice([None, random.choice(UNICODE)])} for _ in range(random.randint(2, 6))]
    return call("POST", f"/channels/{channel}/polls", token, {
        "question": sentence(4, 10).rstrip(".!…") + "?", "options": opts, "multipleChoice": random.random() < 0.4,
        "allowWriteIns": random.random() < 0.3, "anonymous": random.random() < 0.3, "durationSeconds": 7 * 86400})


def channel(name, idx):
    if name not in state["channels"]:
        c = call("POST", "/channels", bob, {"community": community, "name": name, "sortIndex": idx, "ty": "text"})
        state["channels"][name] = c["id"]
        save()
    return state["channels"][name]


def fill(name, idx, make):
    ch = channel(name, idx)
    have = len(call("GET", f"/channels/{ch}/messages?limit=100", bob)["data"])
    if have >= 100:
        print(f"{name}: already seeded")
        return ch
    t0 = time.time()
    # Posted in order (sequential), alternating authors in runs as a conversation does.
    who = [bob, kate]
    author = 0
    for i in range(N):
        if random.random() < 0.35:
            author ^= 1
        make(ch, who[author], i)
    print(f"{name}: {N} in {time.time() - t0:.0f}s", flush=True)
    return ch


def m_plain(ch, tok, i): post(ch, tok, plain())
def m_rich(ch, tok, i): post(ch, tok, rich())
def m_code(ch, tok, i): post(ch, tok, code())
def m_images(ch, tok, i):
    count = 1 if random.random() < 0.8 else random.randint(2, 4)
    post(ch, tok, sentence(2, 8) if random.random() < 0.5 else "", image_msg(tok, i, count))
def m_links(ch, tok, i): post_link(ch, tok, link())
def m_reactions(ch, tok, i):
    m = post(ch, tok, emoji_text())
    picks = random.sample(UNICODE, random.randint(2, 5)) + [f"<:{e}>" for e in random.sample(EMOJI, random.randint(1, 3))]
    for e in picks:
        react(bob, m["id"], e)
        if random.random() < 0.5:
            react(kate, m["id"], e)
def m_polls(ch, tok, i): poll(ch, tok)

recent = []
def m_mixed(ch, tok, i):
    r = random.random()
    if r < 0.55: m = post(ch, tok, plain())
    elif r < 0.65: m = post(ch, tok, rich())
    elif r < 0.70: m = post(ch, tok, code())
    elif r < 0.80: m = post(ch, tok, sentence(2, 6) if random.random() < 0.5 else "", image_msg(tok, i + 500, 1 if random.random() < 0.85 else 3))
    elif r < 0.87: m = post_link(ch, tok, link())
    elif r < 0.92: m = post(ch, tok, emoji_text())
    elif r < 0.95 and recent:
        target = random.choice(recent)
        m = post(ch, tok, f"{sentence(2, 6)} {ORIGIN}/communities/{community}/channels/{ch}/messages/{target}")
    elif r < 0.97: m = poll(ch, tok)
    else: m = post(ch, tok, "\n\n".join(" ".join(sentence() for _ in range(6)) for _ in range(5)))
    mid = m.get("messageId") or m["id"]
    recent.append(mid)
    if random.random() < 0.25:
        for e in random.sample(UNICODE, random.randint(1, 3)):
            react(random.choice([bob, kate]), mid, e)


plan = [("plain", m_plain), ("rich", m_rich), ("code", m_code), ("images", m_images),
        ("links", m_links), ("reactions", m_reactions), ("polls", m_polls), ("mixed", m_mixed)]
only = options.only
for idx, (name, make) in enumerate(plan):
    if not only or name in only:
        fill(name, idx, make)
save()
print(json.dumps(state["channels"], indent=1))
