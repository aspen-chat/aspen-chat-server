#!/usr/bin/env python3
"""Checks that the places which must say the same thing do.

    scripts/check_lockstep.py [RULE ...]

Each rule below reads the real sources on both sides and fails, naming both places and what to
change, when they disagree. With no arguments every rule runs; naming rules runs those alone, and a
name it does not know is refused.

- `postgres-minimum`: the oldest PostgreSQL Aspen supports, which `docker-compose.yaml` runs,
  against every other place it is written or run, `AGENTS.md` and `docs/development/` among them.
- `postgres-extensions`: the extensions the migrations create, against the operator guide's
  PostgreSQL row, and how the migrations create them.
- `service-images`: the services the checks run (`IMAGES` in `scripts/stack.py`), against the
  ones `docker-compose.yaml` and CI's service containers run.
- `crate-diagram`: the crates of the root workspace and the GPUI client's (`client/gpui`), the
  forks either patches in, and their dependencies, against `docs/diagrams/crates.md`.
- `client-diagram`: the client's packages and their workspace dependencies, against
  `docs/diagrams/client.md`.
- `nats-diagram`: the NATS subjects, streams, buckets, and durable consumers the servers name,
  against `docs/diagrams/deployment.md`.
- `translations`: the languages the server and the web client are translated into, against each
  other and against the strings the iOS and Android shells translate themselves.
- `pinned-actions`: every action a workflow uses from anyone but GitHub is pinned by a commit,
  with its tag beside it, and one tag names one commit everywhere.
- `rust-toolchain`: nothing that builds Rust names a toolchain of its own instead of the one
  `rust-toolchain.toml` pins.
- `media-prefixes`: the prefixes the server stores public objects under (`PublicPrefix`), against
  each read path's list of them: AWS's bucket policy and the development Caddy.
- `merge-patches`: no Rust source names `double_option` but the one that defines it and
  `message_gen`, which reads it into every merge patch it builds.
- `unknown-fields`: nothing but the configuration files the servers and `aspen-bench` read
  refuses fields it does not know (`deny_unknown_fields`): no request does.
- `diesel-cli`: the Diesel CLI CI checks `schema.rs` with, against the release of Diesel the
  workspace locks.
- `limits-enforced`: every field of the limits `GET /deployment` serves (`aspen_wire::limits`) is
  read by the code that enforces it, so none is served to clients and enforced as something else.
- `sent`: every type that derives `Serialize` and a schema (`ToSchema`, `JsonSchema`) and holds an
  `Option` carries `#[sent]`, which makes the options it always writes required in its schemas,
  or is listed in `NOT_SENT` with its reason.
- `settings-search-ids`: every setting the GPUI client's settings search finds (`Setting` in
  `client/gpui/app/src/settings_search/index.rs`) is named by an id of the TypeScript client's
  indexes (`client/packages/app/src/features/settings-search/`), so both clients call one setting
  one thing, or is listed in `GPUI_ONLY_SETTINGS` with its reason.
- `usage-descriptions`: the reasons the GPUI client's macOS bundle gives for the microphone, the
  camera, and the screen (`USAGE_DESCRIPTIONS` in `client/gpui/desktop/macos/bundle.py`), against
  the Electron app's (`mac.extendInfo` in `client/packages/desktop/electron-builder.yml`).
- `gpui-linux-packages`: the ids, name, and Flatpak base the GPUI client's Linux packages use
  (`client/gpui/desktop/linux/`), against the app's own (`APP_ID`, `APP_NAME`, its identity), the
  Electron app's Flatpak, and the zypak the Electron app's attributions list.
- `screen-quality`: the size a shared screen is sent within and the frames a second it is captured
  at by the GPUI client's WebRTC shim (`client/gpui/webrtc/shim/shim.h`), against the TypeScript
  client's `SCREEN_QUALITY` (`client/packages/protocol/src/browserMedia.ts`).
- `gpui-forks`: the crates forked in `client/gpui/forks/`, against the sections of its `README.md`,
  one for each.

It reads files alone and needs PyYAML (`python3-yaml`) for the YAML it reads. Formats with no
parser in Python (Mermaid, HCL, Rust, Caddy, Xcode's project file, `.strings`) are read by patterns
anchored to the whole line or block, which refuse what they cannot read rather than skip it.
"""

from __future__ import annotations

import ast
import json
import re
import sys
import tomllib
import xml.etree.ElementTree as ElementTree
from pathlib import Path
from typing import Callable

import yaml

sys.path.insert(0, str(Path(__file__).resolve().parent))
import postgres_extensions as extensions  # noqa: E402

REPO = Path(__file__).resolve().parent.parent


class Disagreement(Exception):
    """What one rule found, each line a place that disagrees and what to change."""

    def __init__(self, findings: list[str]):
        super().__init__("\n".join(findings))
        self.findings = findings


class Unreadable(Exception):
    pass


def named(path: Path) -> str:
    return str(path.relative_to(REPO))


def read(path: Path) -> str:
    try:
        return path.read_text(encoding="utf-8")
    except FileNotFoundError:
        raise Unreadable(f"{named(path)} is missing") from None


def load_yaml(path: Path):
    return yaml.safe_load(read(path))


def python_constant(path: Path, name: str):
    """The literal value a Python file assigns to the module-level `name`."""
    for node in ast.parse(read(path)).body:
        if isinstance(node, ast.Assign) and any(isinstance(t, ast.Name) and t.id == name for t in node.targets):
            try:
                return ast.literal_eval(node.value)
            except ValueError:
                raise Unreadable(f"{named(path)} assigns `{name}` something other than a literal") from None
    raise Unreadable(f"{named(path)} assigns no `{name}` at its top level")


def markdown_table_row(path: Path, first_cell: str) -> list[str]:
    """The cells of the one row of a Markdown table in `path` whose first cell is `first_cell`."""
    rows = []
    for line in read(path).splitlines():
        if line.startswith("|") and line.rstrip().endswith("|"):
            cells = [cell.strip() for cell in line.strip()[1:-1].split("|")]
            if cells[0] == first_cell:
                rows.append(cells)
    if len(rows) != 1:
        raise Unreadable(f"{named(path)} has {len(rows)} table rows headed `{first_cell}`, not one")
    return rows[0]


def finish(findings: list[str]) -> None:
    if findings:
        raise Disagreement(findings)


# --- postgres-minimum -------------------------------------------------------------------------

COMPOSE = REPO / "docker-compose.yaml"
CI = REPO / ".github" / "workflows" / "ci.yml"
STACK = REPO / "scripts" / "stack.py"
PACKAGE_UL = REPO / "scripts" / "package_ul.py"
AWS_VARIABLES = REPO / "deploy" / "aws" / "variables.tf"
SERVICES_GUIDE = REPO / "docs" / "operators" / "installing" / "1-services.md"
AGENTS = REPO / "AGENTS.md"
DEVELOPMENT_DOCS = REPO / "docs" / "development"
# The sentence that states the minimum, opening `AGENTS.md`'s PostgreSQL version section.
MINIMUM_SENTENCE = re.compile(r"Aspen\s+runs\s+on\s+PostgreSQL\s+(\d+)\s+or\s+later\b")
# The minimum written in prose anywhere `postgres-minimum` reads it.
MINIMUM_IN_PROSE = re.compile(r"\bPostgreSQL\s+(\d+)\s+or\s+later\b")
LEAVING_UL = REPO / "docs" / "operators" / "ultra-lite" / "leaving.md"

# The official image's tags: a major alone, or with its minor, and a variant (`18-alpine`).
POSTGRES_IMAGE = re.compile(r"(?:public\.ecr\.aws/docker/library/)?postgres:(\d+)(?:\.\d+)?(?:-[a-z0-9]+)?")
ARM_TEST_JOB = "arm64-native-test"


def image_major(image: object, where: str) -> int:
    shape = POSTGRES_IMAGE.fullmatch(str(image))
    if shape is None:
        raise Unreadable(f"{where} runs `{image}`, which is not a `postgres:<major>…` image")
    return int(shape[1])


def postgres_minimum() -> None:
    """Development runs the oldest PostgreSQL Aspen supports, so every other place that says or
    runs the minimum says what `docker-compose.yaml` runs."""
    compose = load_yaml(COMPOSE)
    minimum = image_major(compose["services"]["database"]["image"], f"{named(COMPOSE)}'s `database` service")
    found: dict[str, int] = {}

    job = load_yaml(CI)["jobs"].get(ARM_TEST_JOB)
    if job is None:
        raise Unreadable(f"{named(CI)} has no job `{ARM_TEST_JOB}`")
    where = f"{named(CI)} ({ARM_TEST_JOB}'s `database` service)"
    found[where] = image_major(job["services"]["database"]["image"], where)

    where = f"{named(STACK)} (IMAGES['postgres'], which the checks run)"
    found[where] = image_major(python_constant(STACK, "IMAGES")["postgres"], where)

    variables = read(AWS_VARIABLES)
    block = re.search(r'^variable "database" \{\n(.*?)^\}', variables, re.M | re.S)
    if block is None:
        raise Unreadable(f"{named(AWS_VARIABLES)} has no `variable \"database\"` block")
    engines = re.findall(r'^\s*engine_version\s*=\s*optional\(string, "(\d+)"\)$', block[1], re.M)
    descriptions = re.findall(r'^\s*description\s*=\s*".*\bPostgreSQL (\d+) or later\b.*"$', block[1], re.M)
    if len(engines) != 1 or len(descriptions) != 1:
        raise Unreadable(f"{named(AWS_VARIABLES)}'s `database` variable does not have one `engine_version` default "
                         'of a major alone and one description saying "PostgreSQL <major> or later"')
    found[f"{named(AWS_VARIABLES)} (database.engine_version's default)"] = int(engines[0])
    found[f"{named(AWS_VARIABLES)} (database's description)"] = int(descriptions[0])

    sections = re.findall(r"^### PostgreSQL version\n\n(.*?)(?=^#)", read(AGENTS), re.M | re.S)
    if len(sections) != 1:
        raise Unreadable(f"{named(AGENTS)} has {len(sections)} `### PostgreSQL version` sections, not one")
    said = MINIMUM_SENTENCE.match(sections[0])
    if said is None:
        raise Unreadable(f"{named(AGENTS)}'s PostgreSQL version section does not open with "
                         "`Aspen runs on PostgreSQL <major> or later`")
    found[f"{named(AGENTS)} (PostgreSQL version's first sentence)"] = int(said[1])
    for path in [AGENTS, *sorted(DEVELOPMENT_DOCS.glob("*.md"))]:
        text = read(path)
        for said in MINIMUM_IN_PROSE.finditer(text):
            found[f"{named(path)}:{text.count(chr(10), 0, said.start()) + 1}"] = int(said[1])

    row = markdown_table_row(SERVICES_GUIDE, "PostgreSQL")
    said = re.match(r"(\d+) or later\b", row[1])
    if said is None:
        raise Unreadable(f"{named(SERVICES_GUIDE)}'s PostgreSQL row does not start with `<major> or later`")
    found[f"{named(SERVICES_GUIDE)} (the PostgreSQL row)"] = int(said[1])

    row = markdown_table_row(LEAVING_UL, "The database")
    said = re.search(r"\bPostgreSQL \((\d+) or later\)", row[1])
    if said is None:
        raise Unreadable(f"{named(LEAVING_UL)}'s `The database` row does not say `PostgreSQL (<major> or later)`")
    found[f"{named(LEAVING_UL)} (the database row)"] = int(said[1])

    findings = [
        f"{where} says PostgreSQL {major}, but the minimum {named(COMPOSE)} runs is {minimum}: "
        "change every place the minimum is written together"
        for where, major in found.items() if major != minimum
    ]
    bundled = str(python_constant(PACKAGE_UL, "POSTGRES_VERSION"))
    if not re.fullmatch(r"\d+\.\d+", bundled):
        raise Unreadable(f"{named(PACKAGE_UL)}'s POSTGRES_VERSION `{bundled}` is not `<major>.<minor>`")
    if int(bundled.split(".")[0]) < minimum:
        findings.append(f"{named(PACKAGE_UL)} bundles PostgreSQL {bundled}, older than the minimum {minimum} "
                        f"{named(COMPOSE)} runs: bundle {minimum} or later")
    finish(findings)


# --- postgres-extensions ----------------------------------------------------------------------

DROP_EXTENSION = re.compile(r"\bDROP\s+EXTENSION\b", re.I)
# What pg_trgm alone provides, which a migration using it must create pg_trgm for first.
TRIGRAM_USE = re.compile(r"\b(gin_trgm_ops|gist_trgm_ops|word_similarity|strict_word_similarity|similarity)\b", re.I)


def postgres_extensions_rule() -> None:
    """Every extension a migration creates is created `IF NOT EXISTS` before its first use in that
    migration, is never dropped, and is named in the operator guide's PostgreSQL row. Ultra Lite's
    build reads the same list (`scripts/postgres_extensions.py`), so it needs no check."""
    findings = []
    for source in extensions.sources():
        text = extensions.text_of(source)
        if source.name == "down.sql":
            if DROP_EXTENSION.search(text):
                findings.append(f"{named(source)} drops an extension, which another migration or the operator "
                                "may rely on: leave it")
            continue
        made_at: dict[str, int] = {}
        for made in extensions.CREATE_EXTENSION.finditer(text):
            made_at.setdefault(made[2].lower(), made.start())
            if not made[1]:
                findings.append(f"{named(source)} creates `{made[2]}` without `IF NOT EXISTS`, which fails where "
                                "another migration or the operator made it: add `IF NOT EXISTS`")
        used = TRIGRAM_USE.search(text)
        if used and made_at.get("pg_trgm", len(text)) > used.start():
            findings.append(f"{named(source)} uses pg_trgm's `{used[1]}` without first running "
                            "`CREATE EXTENSION IF NOT EXISTS pg_trgm;` itself: add it before the first use")

    created = extensions.created()
    row = markdown_table_row(SERVICES_GUIDE, "PostgreSQL")[1]
    guide = {name for name in re.findall(r"`([^`]+)`", row) if re.fullmatch(r"\w+", name)}
    findings += [
        f"{named(where)} creates `{name}`, which {named(SERVICES_GUIDE)}'s PostgreSQL row does not name: "
        "name it there, since the database's owner must allow it"
        for name, where in sorted(created.items()) if name not in guide
    ]
    findings += [
        f"{named(SERVICES_GUIDE)}'s PostgreSQL row names `{name}`, which no migration creates: take it out, or "
        "write it without backticks if it is not an extension"
        for name in sorted(guide - set(created))
    ]
    finish(findings)


# --- service-images ---------------------------------------------------------------------------

# Which of docker-compose.yaml's services each of the checks' images is.
COMPOSE_SERVICES = {"postgres": "database", "nats": "nats", "valkey": "valkey", "seaweedfs": "seaweedfs"}


def service_images() -> None:
    """The checks' services (`IMAGES` in `scripts/stack.py`, which every script that starts its own
    reads) are the ones development runs, and so are CI's service containers. CI's PostgreSQL is
    held to the minimum by `postgres-minimum`."""
    images = python_constant(STACK, "IMAGES")
    if set(images) != set(COMPOSE_SERVICES):
        raise Unreadable(f"{named(STACK)}'s IMAGES names {sorted(images)}, not {sorted(COMPOSE_SERVICES)}")
    services = load_yaml(COMPOSE)["services"]
    findings = [
        f"{named(COMPOSE)} runs `{services[service]['image']}` as `{service}`, but {named(STACK)}'s IMAGES['{name}'] "
        f"is `{images[name]}`: change both together"
        for name, service in COMPOSE_SERVICES.items() if services[service]["image"] != images[name]
    ]
    repositories = {image.split(":")[0]: (name, image) for name, image in images.items()}
    for path in sorted(p for pattern in WORKFLOW_FILES for p in (REPO / ".github").glob(pattern)):
        for job_name, job in (load_yaml(path).get("jobs") or {}).items():
            for service_name, service in (job.get("services") or {}).items():
                image = service.get("image", "") if isinstance(service, dict) else str(service)
                known = repositories.get(image.split(":")[0])
                if known is not None and known[0] != "postgres" and image != known[1]:
                    findings.append(f"{named(path)}'s job `{job_name}` runs `{image}` as `{service_name}`, but "
                                    f"development runs `{known[1]}` ({named(STACK)}'s IMAGES): run the same")
    finish(findings)


# --- Mermaid ----------------------------------------------------------------------------------

# A node's first definition: its id, the shape's opening, and its label.
NODE = re.compile(r'(\w+)\s*(?:\[\[|\[\(|\(\[|\[/|\[\\|\(\(|\[|\(|\{\{|\{|>)"([^"]*)"')
# An arrow, labelled (`-- "text" -->`) or not, either way or both.
ARROW = re.compile(r'\s*(<?--\s+"[^"]*"\s+-->|<?-->|<?--\s+"[^"]*"\s+---|<?---)\s*')
ARROW_LABEL = re.compile(r'"([^"]*)"')
STRUCTURE = re.compile(r"(flowchart|graph)\s+\w+|subgraph\b.*|end|direction\s+\w+|%%.*|(classDef|class|style|linkStyle)\b.*")


class Diagram:
    """The nodes and edges of the Mermaid flowcharts in one Markdown file."""

    def __init__(self, path: Path):
        self.path = path
        self.labels: dict[str, str] = {}
        self.edges: list[tuple[str, str, str | None]] = []
        blocks = re.findall(r"^```mermaid\n(.*?)^```$", read(path), re.M | re.S)
        if not blocks:
            raise Unreadable(f"{named(path)} has no Mermaid block")
        for block in blocks:
            for line in block.splitlines():
                self._statement(line.strip())

    def _statement(self, line: str) -> None:
        if not line or STRUCTURE.fullmatch(line):
            return
        parts = ARROW.split(line)
        operands, arrows = parts[0::2], parts[1::2]
        groups = []
        for operand in operands:
            ids = []
            for item in operand.split(" & "):
                item = item.strip()
                node = NODE.match(item)
                if node is not None:
                    self.labels.setdefault(node[1], node[2])
                    if node.end() != len(item) and not re.fullmatch(r"[\]\)\}/\\>]+", item[node.end():]):
                        raise Unreadable(f"{named(self.path)}: cannot read the node `{item}`")
                    ids.append(node[1])
                elif re.fullmatch(r"\w+", item):
                    ids.append(item)
                else:
                    raise Unreadable(f"{named(self.path)}: cannot read `{item}` in `{line}`")
            groups.append(ids)
        for (sources, arrow, targets) in zip(groups, arrows, groups[1:]):
            label = ARROW_LABEL.search(arrow)
            for source in sources:
                for target in targets:
                    self.edges.append((source, target, label[1] if label else None))

    def name(self, node: str) -> str:
        """The first word of a node's label, which names the crate or package it stands for."""
        label = self.labels.get(node, node)
        return label.split("<br/>")[0].split(" ")[0]


def normalized(crate: str) -> str:
    return crate.replace("-", "_")


# --- crate-diagram ----------------------------------------------------------------------------

CRATES_DIAGRAM = REPO / "docs" / "diagrams" / "crates.md"
# The Cargo workspaces whose crates `crates.md` draws: the servers' and the GPUI client's.
WORKSPACES = (REPO, REPO / "client" / "gpui")
DEPENDENCY_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")


def manifest_dependencies(manifest: dict) -> set[str]:
    tables = [manifest.get(table, {}) for table in DEPENDENCY_TABLES]
    for target in manifest.get("target", {}).values():
        tables += [target.get(table, {}) for table in DEPENDENCY_TABLES]
    found = set()
    for table in tables:
        for key, spec in table.items():
            found.add(normalized(spec.get("package", key) if isinstance(spec, dict) else key))
    return found


def crate_diagram() -> None:
    """Every crate of each workspace in `WORKSPACES`, every crate one excludes, and every fork one
    patches in from the tree (a `[patch]` entry with a `path`) is drawn, and every arrow drawn from
    one of their crates to another of them, or to a fork, is a dependency its `Cargo.toml`
    declares."""
    crates: dict[str, set[str]] = {}
    excluded: dict[str, str] = {}
    forks: dict[str, str] = {}
    for root in WORKSPACES:
        document = tomllib.loads(read(root / "Cargo.toml"))
        workspace = document["workspace"]
        for member in workspace["members"]:
            manifest = tomllib.loads(read(root / member / "Cargo.toml"))
            crate = normalized(manifest["package"]["name"])
            if crate in crates:
                raise Unreadable(f"two workspaces have a crate named `{crate}`, which the diagram cannot tell apart")
            crates[crate] = manifest_dependencies(manifest)
        for path in workspace.get("exclude", []):
            manifest = tomllib.loads(read(root / path / "Cargo.toml"))
            excluded[named(root / path)] = normalized(manifest["package"]["name"])
        for source in document.get("patch", {}).values():
            for key, spec in source.items():
                if isinstance(spec, dict) and "path" in spec:
                    forks[named(root / spec["path"])] = normalized(spec.get("package", key))

    diagram = Diagram(CRATES_DIAGRAM)
    drawn = {normalized(diagram.name(node)) for node in diagram.labels}
    every_label = " ".join(diagram.labels.values())
    findings = [
        f"{named(CRATES_DIAGRAM)} draws no node for the workspace crate `{crate}`: draw it with its dependencies"
        for crate in sorted(set(crates) - drawn)
    ]
    findings += [
        f"{named(CRATES_DIAGRAM)} draws no node for `{path}` (`{crate}`), which the workspace excludes: "
        "draw it in Outside the workspace"
        for path, crate in sorted(excluded.items()) if crate not in drawn and path not in every_label
    ]
    findings += [
        f"{named(CRATES_DIAGRAM)} draws no node for the fork `{path}` (`{crate}`), which a workspace patches in: "
        "draw it with what depends on it"
        for path, crate in sorted(forks.items()) if crate not in drawn
    ]
    for source, target, label in diagram.edges:
        if label is not None:
            continue
        depender, dependee = normalized(diagram.name(source)), normalized(diagram.name(target))
        known = dependee in crates or dependee in forks.values()
        if depender in crates and known and dependee not in crates[depender]:
            findings.append(f"{named(CRATES_DIAGRAM)} draws `{depender}` depending on `{dependee}`, which its "
                            "Cargo.toml does not: take the arrow out, or label it with what it is instead")
    finish(findings)


# --- client-diagram ---------------------------------------------------------------------------

CLIENT = REPO / "client"
CLIENT_DIAGRAM = REPO / "docs" / "diagrams" / "client.md"
WORKSPACE_EDGE = "workspace dependency"


def client_diagram() -> None:
    """Every package of the client's workspace is drawn, and the arrows labelled as workspace
    dependencies are exactly the `workspace:` dependencies between them."""
    globs = load_yaml(CLIENT / "pnpm-workspace.yaml")["packages"]
    packages: dict[str, set[str]] = {}
    for pattern in globs:
        for manifest in sorted(CLIENT.glob(f"{pattern}/package.json")):
            package = json.loads(read(manifest))
            packages[package["name"]] = {
                name for table in ("dependencies", "devDependencies", "peerDependencies", "optionalDependencies")
                for name, version in package.get(table, {}).items() if str(version).startswith("workspace:")
            }
    if not packages:
        raise Unreadable(f"{named(CLIENT / 'pnpm-workspace.yaml')} names no packages with a package.json")
    diagram = Diagram(CLIENT_DIAGRAM)
    drawn = {diagram.name(node) for node in diagram.labels}
    findings = [
        f"{named(CLIENT_DIAGRAM)} draws no node for the client package `{name}`: draw it"
        for name in sorted(set(packages) - drawn)
    ]
    declared = {(name, dependency) for name, dependencies in packages.items() for dependency in dependencies}
    arrows = {(diagram.name(s), diagram.name(t)) for s, t, label in diagram.edges if label == WORKSPACE_EDGE}
    findings += [
        f"`{a}`'s package.json depends on `{b}` through the workspace, which {named(CLIENT_DIAGRAM)} does not draw: "
        f'draw `{a}` -- "{WORKSPACE_EDGE}" --> `{b}`'
        for a, b in sorted(declared - arrows)
    ]
    findings += [
        f"{named(CLIENT_DIAGRAM)} draws `{a}` with a workspace dependency on `{b}`, which its package.json does not "
        "declare: take the arrow out"
        for a, b in sorted(arrows - declared)
    ]
    finish(findings)


# --- nats-diagram -----------------------------------------------------------------------------

DEPLOYMENT_DIAGRAM = REPO / "docs" / "diagrams" / "deployment.md"
NATS_SECTION = "## What NATS carries"
# A subject or subject root, as the servers write it in a string: `aspen.` and dotted lowercase
# tokens, a token possibly a `{placeholder}` that `format!` fills.
SUBJECT = re.compile(r'"(aspen\.[a-z0-9_-]+(?:\.(?:[a-z0-9_-]+|\{[a-z_]*\}))*)"')
NOT_SUBJECTS = {"aspen.toml"}
# A constant naming a stream, a key-value bucket, or a durable consumer.
NAMED_THING = re.compile(r'^\s*(?:pub(?:\([a-z]+\))?\s+)?const\s+(\w*(?:STREAM|STREAM_NAME|BUCKET|CONSUMER))\s*:\s*&str\s*=\s*"(aspen_\w+)";')


def rust_sources() -> list[Path]:
    workspace = tomllib.loads(read(REPO / "Cargo.toml"))["workspace"]
    sources = []
    for member in workspace["members"]:
        sources += [p for p in (REPO / member / "src").rglob("*.rs")
                    if p.name != "tests.rs" and "tests" not in p.relative_to(REPO / member).parts]
    return sorted(sources)


def outside_tests(text: str) -> list[str]:
    """The lines of a Rust file outside its `#[cfg(test)] mod … { … }` blocks written at the top
    level, and outside comments."""
    lines, kept, skipping = text.splitlines(), [], False
    for index, line in enumerate(lines):
        if skipping:
            skipping = line != "}"
            continue
        if line == "#[cfg(test)]" and index + 1 < len(lines) and re.fullmatch(r"mod \w+ \{", lines[index + 1]):
            skipping = True
            continue
        if not line.lstrip().startswith("//"):
            kept.append(line)
    return kept


def nats_diagram() -> None:
    """Every NATS subject, stream, bucket, and durable consumer the servers name appears in
    `docs/diagrams/deployment.md`'s section on what NATS carries."""
    text = read(DEPLOYMENT_DIAGRAM)
    start = text.find(NATS_SECTION)
    if start < 0:
        raise Unreadable(f"{named(DEPLOYMENT_DIAGRAM)} has no section `{NATS_SECTION}`")
    end = text.find("\n## ", start + len(NATS_SECTION))
    section = text[start:end if end >= 0 else len(text)]

    named_in: dict[str, str] = {}
    for source in rust_sources():
        for line in outside_tests(read(source)):
            for subject in SUBJECT.findall(line):
                root = subject.split(".{")[0]
                if root not in NOT_SUBJECTS:
                    named_in.setdefault(root, named(source))
            thing = NAMED_THING.match(line)
            if thing is not None:
                named_in.setdefault(thing[2], f"{named(source)} ({thing[1]})")
    if not named_in:
        raise Unreadable("no Rust source names a NATS subject")
    findings = [
        f"{where} names the NATS subject, stream, bucket, or consumer `{name}`, which {named(DEPLOYMENT_DIAGRAM)}'s "
        f"`{NATS_SECTION[3:]}` never mentions: draw who publishes and who reads it"
        for name, where in sorted(named_in.items()) if not re.search(rf"(?<![\w.]){re.escape(name)}(?![\w])", section)
    ]
    finish(findings)


# --- translations -----------------------------------------------------------------------------

SERVER_LOCALES = REPO / "server" / "locales"
CLIENT_LOCALES = REPO / "client" / "packages" / "app" / "src" / "i18n" / "locales"
ANDROID_RES = REPO / "client" / "packages" / "mobile" / "android" / "app" / "src" / "main" / "res"
IOS = REPO / "client" / "packages" / "mobile" / "ios" / "App"
IOS_TARGETS = ("App", "AspenNotificationService", "AspenBroadcast")
XCODE_PROJECT = IOS / "App.xcodeproj" / "project.pbxproj"
SOURCE_LANGUAGE = "en"
STRINGS_ENTRY = re.compile(r'"((?:[^"\\]|\\.)*)"\s*=\s*"(?:[^"\\]|\\.)*";')


def android_keys(path: Path, translatable: bool = True) -> set[str]:
    """The names of a `strings.xml`'s strings, those marked `translatable="false"` alone when
    `translatable` is false and the rest otherwise."""
    root = ElementTree.fromstring(read(path))
    return {element.get("name") for element in root
            if element.get("name") is not None and (element.get("translatable") != "false") == translatable}


def strings_keys(path: Path) -> set[str]:
    """The keys of an Apple `.strings` file of `"key" = "value";` lines and comments."""
    text = re.sub(r"/\*.*?\*/", "", read(path), flags=re.S)
    keys = set()
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("//"):
            continue
        entry = STRINGS_ENTRY.fullmatch(line)
        if entry is None:
            raise Unreadable(f"{named(path)}: cannot read the line `{line}`")
        keys.add(entry[1])
    return keys


def translations() -> None:
    """The server, the web client, and the phones' shells are translated into the same languages,
    and each shell's translation has the source language's keys."""
    languages = {p.stem for p in SERVER_LOCALES.glob("*.yml")}
    if SOURCE_LANGUAGE not in languages:
        raise Unreadable(f"{named(SERVER_LOCALES)} has no {SOURCE_LANGUAGE}.yml")
    places: dict[str, set[str]] = {
        f"{named(CLIENT_LOCALES)}/<language>.json": {p.stem for p in CLIENT_LOCALES.glob("*.json")},
        f"{named(ANDROID_RES)}/values-<language>/strings.xml":
            {SOURCE_LANGUAGE} | {p.parent.name.removeprefix("values-") for p in ANDROID_RES.glob("values-*/strings.xml")},
    }
    for target in IOS_TARGETS:
        places[f"{named(IOS / target)}/<language>.lproj"] = {p.stem for p in (IOS / target).glob("*.lproj")} - {"Base"}
    regions = re.findall(r"^\t+knownRegions = \(\n(.*?)\n\t+\);$", read(XCODE_PROJECT), re.M | re.S)
    if len(regions) != 1:
        raise Unreadable(f"{named(XCODE_PROJECT)} has {len(regions)} `knownRegions` lists, not one")
    places[f"{named(XCODE_PROJECT)} (knownRegions)"] = {
        region.strip().rstrip(",").strip('"') for region in regions[0].splitlines()} - {"Base"}

    findings = []
    for where, found in places.items():
        for language in sorted(languages - found):
            findings.append(f"{named(SERVER_LOCALES)}/{language}.yml translates the server, but {where} has no "
                            f"`{language}`: translate it there too, or take the server's out")
        for language in sorted(found - languages):
            findings.append(f"{where} has `{language}`, which the server ({named(SERVER_LOCALES)}) is not translated "
                            "into: add the server's, or take it out")

    english = android_keys(ANDROID_RES / "values" / "strings.xml")
    fixed = android_keys(ANDROID_RES / "values" / "strings.xml", translatable=False)
    for path in sorted(ANDROID_RES.glob("values-*/strings.xml")):
        for key in sorted(android_keys(path) & fixed):
            findings.append(f"{named(path)} translates `{key}`, which values/strings.xml marks "
                            '`translatable="false"`: take it out')
        for key in sorted(android_keys(path) - english - fixed):
            findings.append(f"{named(path)} translates `{key}`, which values/strings.xml lacks: take it out")
        for key in sorted(english - android_keys(path)):
            findings.append(f"{named(path)} lacks `{key}`, which values/strings.xml has: translate it, or mark it "
                            '`translatable="false"` there if no language changes it')
    for target in IOS_TARGETS:
        source = IOS / target / f"{SOURCE_LANGUAGE}.lproj"
        files = {p.name for p in source.glob("*.strings")}
        for lproj in sorted((IOS / target).glob("*.lproj")):
            if lproj.stem in ("Base", SOURCE_LANGUAGE):
                continue
            for file in sorted(files - {p.name for p in lproj.glob("*.strings")}):
                findings.append(f"{named(lproj)} lacks {file}, which {named(source)} has: translate it")
            for file in sorted(files):
                if (lproj / file).exists():
                    theirs, ours = strings_keys(lproj / file), strings_keys(source / file)
                    findings += [f"{named(lproj / file)} lacks `{key}`: translate it" for key in sorted(ours - theirs)]
                    findings += [f"{named(lproj / file)} has `{key}`, which {named(source / file)} lacks: take it out"
                                 for key in sorted(theirs - ours)]
    finish(findings)


# --- pinned-actions ---------------------------------------------------------------------------

WORKFLOW_FILES = ("workflows/*.yml", "workflows/*.yaml", "actions/*/action.yml", "actions/*/action.yaml")
# A step's `uses:` line, with the comment YAML parsers drop, which is where the tag is written.
USES = re.compile(r"^\s*(?:-\s+)?uses:\s*(?P<ref>[^\s#]+)\s*(?:#\s*(?P<comment>.*?))?\s*$")
PINNED = re.compile(r"(?P<action>[\w.-]+/[\w.-]+(?:/[\w./-]+)?)@(?P<commit>[0-9a-f]{40})")
TAG = re.compile(r"v\d+(?:\.\d+){0,2}")


def uses_of(document) -> list[str]:
    """Every `uses:` value in a parsed workflow or action, which the line reading must account for."""
    if isinstance(document, dict):
        found = [value for key, value in document.items() if key == "uses" and isinstance(value, str)]
        return found + [u for value in document.values() for u in uses_of(value)]
    if isinstance(document, list):
        return [u for value in document for u in uses_of(value)]
    return []


def pinned_actions() -> None:
    """An action from anyone but GitHub (`actions/`) runs with the job's secrets, and its owner
    can move a tag, so it is pinned by the commit the tag names, with the tag beside it."""
    files = sorted(p for pattern in WORKFLOW_FILES for p in (REPO / ".github").glob(pattern))
    findings = []
    commits: dict[tuple[str, str], dict[str, str]] = {}
    for path in files:
        lines = [(number, USES.match(line)) for number, line in enumerate(read(path).splitlines(), 1)]
        read_lines = [(number, shape) for number, shape in lines if shape is not None]
        parsed = uses_of(load_yaml(path))
        if sorted(shape["ref"] for _, shape in read_lines) != sorted(parsed):
            raise Unreadable(f"{named(path)} has `uses:` written in a way this check cannot read line by line")
        for number, shape in read_lines:
            ref, where = shape["ref"], f"{named(path)}:{number}"
            if ref.startswith("./") or ref.startswith("actions/"):
                continue
            pinned = PINNED.fullmatch(ref)
            if pinned is None:
                findings.append(f"{where} uses `{ref}`, which is not pinned by a commit: pin it by the commit its "
                                "release tag names (`gh api repos/<owner>/<action>/git/ref/tags/<tag>`), "
                                "with the tag as a comment")
                continue
            tag = shape["comment"]
            if tag is None or not TAG.fullmatch(tag):
                findings.append(f"{where} pins `{pinned['action']}` without its tag beside it: add `# <tag>`")
                continue
            commits.setdefault((pinned["action"], tag), {}).setdefault(pinned["commit"], where)
    for (action, tag), seen in sorted(commits.items()):
        if len(seen) > 1:
            findings.append(f"`{action}` {tag} is pinned to different commits: "
                            + ", ".join(f"{commit} at {where}" for commit, where in sorted(seen.items()))
                            + "; a tag names one commit, so pin each to the one it names")
    finish(findings)


# --- rust-toolchain ---------------------------------------------------------------------------

TOOLCHAIN_FILE = REPO / "rust-toolchain.toml"
DOCKERFILE = REPO / "deploy" / "docker" / "Dockerfile"
# What would choose a toolchain other than the one `rust-toolchain.toml` pins.
OWN_TOOLCHAIN = re.compile(
    r"rustup\s+(?:toolchain\s+install|install|default|override\s+set)\s+(?!\\|$)[^\s|&;]+"
    r"|\bcargo\s+\+\S+|RUSTUP_TOOLCHAIN|--default-toolchain\s+(?!none\b)\S+"
    r"|uses:\s*(?:dtolnay/rust-toolchain|actions-rs/toolchain|actions-rust-lang/setup-rust-toolchain)\b"
)


def rust_toolchain() -> None:
    """Every build of the Rust code runs the toolchain `rust-toolchain.toml` pins: `rustup
    toolchain install` with no argument reads it, and nothing names another."""
    channel = tomllib.loads(read(TOOLCHAIN_FILE))["toolchain"].get("channel")
    if channel is None:
        raise Unreadable(f"{named(TOOLCHAIN_FILE)} pins no channel")
    files = sorted(p for pattern in WORKFLOW_FILES for p in (REPO / ".github").glob(pattern)) + [DOCKERFILE]
    findings = []
    for path in files:
        for number, line in enumerate(read(path).splitlines(), 1):
            if line.lstrip().startswith("#"):
                continue
            chosen = OWN_TOOLCHAIN.search(line)
            if chosen is not None:
                findings.append(f"{named(path)}:{number} chooses a toolchain (`{chosen[0]}`) instead of the one "
                                f"{named(TOOLCHAIN_FILE)} pins ({channel}): run `rustup toolchain install` alone")
    if "COPY rust-toolchain.toml" not in read(DOCKERFILE):
        findings.append(f"{named(DOCKERFILE)} does not copy rust-toolchain.toml before installing Rust: copy it")
    finish(findings)


# --- media-prefixes ---------------------------------------------------------------------------

MEDIA_STORE = REPO / "server" / "app" / "src" / "media_store.rs"
DEV_CADDY = REPO / "scripts" / "caddy" / "Caddyfile"
MEDIA_TOFU = REPO / "deploy" / "aws" / "modules" / "media" / "main.tf"

# The server's one list of the public prefixes: the arms of `PublicPrefix::as_str`.
PREFIX_LIST = re.compile(r"impl PublicPrefix \{\s*pub const fn as_str\(self\) -> &'static str \{\s*match self \{(.*?)\n\s*\}", re.S)
PREFIX_ARM = re.compile(r'PublicPrefix::(\w+) => "([a-z0-9-]+)",')
# The one path a read path's `@public` matcher passes: single objects under the prefixes.
PUBLIC_PATH = re.compile(r"\^(?P<under>(?:/[^/()|]+)*)/\((?P<prefixes>[a-z0-9|-]+)\)/\[\^/\]\+\$")


def server_prefixes() -> dict[str, str]:
    """Each prefix the server stores public objects under, and the variant that names it."""
    listed = PREFIX_LIST.search(read(MEDIA_STORE))
    if listed is None:
        raise Unreadable(f"{named(MEDIA_STORE)} has no `PublicPrefix::as_str` written as a match of names")
    arms = [arm.strip() for arm in listed.group(1).strip().splitlines()]
    found = {}
    for arm in arms:
        shape = PREFIX_ARM.fullmatch(arm)
        if shape is None:
            raise Unreadable(f"{named(MEDIA_STORE)}'s `PublicPrefix::as_str` has the arm `{arm}`, which is not "
                             "a variant and a plain name")
        found[shape[2]] = f"{named(MEDIA_STORE)} (PublicPrefix::{shape[1]})"
    if len(found) != len(arms) or not found:
        raise Unreadable(f"{named(MEDIA_STORE)}'s `PublicPrefix::as_str` names {len(found)} prefixes in {len(arms)} arms")
    return found


def caddy_prefixes(path: Path, under: str) -> set[str]:
    """The prefixes the `@public` matcher of a Caddy configuration passes, which it must pass
    under the path `under` and nowhere else."""
    matcher = re.search(r"^\t@public \{\n(.*?)^\t\}", read(path), re.M | re.S)
    if matcher is None:
        raise Unreadable(f"{named(path)} has no `@public` matcher")
    paths = re.findall(r"^\s*path_regexp (\S+)$", matcher.group(1), re.M)
    if len(paths) != 1:
        raise Unreadable(f"{named(path)}'s `@public` matcher has {len(paths)} `path_regexp` lines, not one")
    shape = PUBLIC_PATH.fullmatch(paths[0])
    if shape is None:
        raise Unreadable(f"{named(path)}'s `@public` matcher passes {paths[0]}, which is not `/(<prefixes>)/<one name>`")
    if shape["under"] != under:
        raise Unreadable(f"{named(path)}'s `@public` matcher passes paths under `{shape['under']}/`, not `{under}/`")
    return set(shape["prefixes"].split("|"))


def development_bucket() -> str:
    buckets = re.findall(r"^\s*- S3_BUCKET=(\S+)$", read(COMPOSE), re.M)
    if len(buckets) != 1:
        raise Unreadable(f"{named(COMPOSE)} sets `S3_BUCKET` {len(buckets)} times, not once")
    return buckets[0]


def tofu_prefixes(path: Path) -> set[str]:
    listed = re.findall(r"^\s*public_prefixes\s*=\s*\[([^\]]*)\]$", read(path), re.M)
    if len(listed) != 1:
        raise Unreadable(f"{named(path)} sets `public_prefixes` {len(listed)} times, not once")
    items = [item.strip() for item in listed[0].split(",")]
    if not all(re.fullmatch(r'"[a-z0-9-]+"', item) for item in items):
        raise Unreadable(f"{named(path)}'s `public_prefixes` is not a list of plain names: [{listed[0]}]")
    return {item.strip('"') for item in items}


def media_prefixes() -> None:
    """Clients read objects under a few prefixes of the bucket without credentials
    (docs/operators/installing/storage-read-path.md). The server lists them once, as `PublicPrefix`,
    under which it builds every public object's key, and each read path repeats them: the bucket
    policy on AWS and the development Caddy, which also names the bucket in the path SeaweedFS's
    filer serves it at, `docker-compose.yaml`'s. Ultra Lite serves its files itself, by the
    server's own list. A prefix the server writes and a read path lacks is a kind of file nobody can
    download there, and one a read path has beyond the server's is served without the server
    meaning it."""
    server = server_prefixes()
    copies = {
        named(DEV_CADDY): caddy_prefixes(DEV_CADDY, f"/buckets/{development_bucket()}"),
        named(MEDIA_TOFU): tofu_prefixes(MEDIA_TOFU),
    }
    findings = []
    for where, prefixes in copies.items():
        findings += [f"{where} lacks `{prefix}`, which {server[prefix]} stores under: add it"
                     for prefix in sorted(set(server) - prefixes)]
        findings += [f"{where} passes `{prefix}`, which the server stores nothing public under: take it out"
                     for prefix in sorted(prefixes - set(server))]
    finish(findings)


# --- merge-patches ----------------------------------------------------------------------------

WIRE_LIB = REPO / "server" / "wire" / "src" / "lib.rs"
MESSAGE_GEN = REPO / "message_gen"
DOUBLE_OPTION = re.compile(r"\bdouble_option\b")


def merge_patches() -> None:
    """A merge patch's nullable fields read a present `null` as `Some(None)` through
    `aspen_wire::double_option`, and its other fields keep `null` out of their schemas. Both rules
    live in `message_gen`, which applies them to every generated update request and to every
    struct `#[merge_patch]` makes, so a patch whose fields are written by hand, which can follow
    one rule and miss the other, is one that names `double_option` itself."""
    if not any(DOUBLE_OPTION.search(line) for line in outside_tests(read(WIRE_LIB))):
        raise Unreadable(f"{named(WIRE_LIB)} no longer defines `double_option`")
    findings = [
        f"{named(source)} names `double_option`: write the patch with `#[merge_patch]`, or make its record "
        "an entity of `message_enum.rs`, whose update request is generated"
        for source in rust_sources()
        if source != WIRE_LIB and not source.is_relative_to(MESSAGE_GEN)
        and any(DOUBLE_OPTION.search(line) for line in outside_tests(read(source)))
    ]
    finish(findings)


# --- unknown-fields ---------------------------------------------------------------------------

# The files a person writes for one program, which refuse a misspelled key rather than ignore it.
CONFIGURATION_READERS = [
    REPO / "server" / "app" / "src" / "aspen_config.rs",
    REPO / "server" / "ul" / "src" / "config.rs",
    REPO / "voice_server" / "src" / "config.rs",
    REPO / "tls" / "src" / "lib.rs",
    REPO / "bench" / "src" / "profile.rs",
]
DENY_UNKNOWN_FIELDS = re.compile(r"\bdeny_unknown_fields\b")


def unknown_fields() -> None:
    """Other versions' and deployments' clients call the API, and the apps carry the dashboard,
    so a request that refused a field it did not know would fail every save a newer client makes
    to an older deployment. Clients check a capability before sending what an older one may not
    know; requests ignore the rest. Only a configuration file refuses unknown keys, which are
    typos there."""
    findings = [
        f"{named(source)} refuses fields it does not know (`deny_unknown_fields`): take it out, since no "
        "request may; a client checks a capability before sending what an older deployment may not know"
        for source in rust_sources()
        if source not in CONFIGURATION_READERS
        and any(DENY_UNKNOWN_FIELDS.search(line) for line in outside_tests(read(source)))
    ]
    findings += [
        f"{named(source)} no longer refuses unknown keys: take it out of `CONFIGURATION_READERS`"
        for source in CONFIGURATION_READERS
        if not any(DENY_UNKNOWN_FIELDS.search(line) for line in outside_tests(read(source)))
    ]
    finish(findings)


# --- diesel-cli -------------------------------------------------------------------------------

CARGO_LOCK = REPO / "Cargo.lock"
DIESEL_CLI_INSTALL = re.compile(r"\bcargo\s+install\s+diesel_cli\b(?P<rest>[^\n]*)")
DIESEL_CLI_VERSION = re.compile(r"--version[ =](?P<version>\d+\.\d+\.\d+)\b")


def run_scripts(document) -> list[str]:
    """Every `run:` value in a parsed workflow."""
    if isinstance(document, dict):
        found = [value for key, value in document.items() if key == "run" and isinstance(value, str)]
        return found + [r for value in document.values() for r in run_scripts(value)]
    if isinstance(document, list):
        return [r for value in document for r in run_scripts(value)]
    return []


def diesel_cli() -> None:
    """`schema.rs` is what `diesel print-schema` writes, which CI checks with the Diesel CLI it
    installs; a CLI of another release than the workspace's Diesel may write it otherwise, so the
    two are of one release (major and minor)."""
    lock = tomllib.loads(read(CARGO_LOCK))
    locked = sorted({package["version"] for package in lock["package"] if package["name"] == "diesel"})
    if len(locked) != 1:
        raise Unreadable(f"{named(CARGO_LOCK)} locks {len(locked)} versions of diesel, not one")
    release = locked[0].split(".")[:2]
    installs = [match for script in run_scripts(load_yaml(CI)) for match in DIESEL_CLI_INSTALL.finditer(script)]
    if not installs:
        raise Unreadable(f"{named(CI)} installs no diesel_cli, which checks server/schema/src/schema.rs")
    findings = []
    for install in installs:
        version = DIESEL_CLI_VERSION.search(install["rest"])
        if version is None:
            findings.append(f"{named(CI)} installs diesel_cli without `--version X.Y.Z`: pin it to the "
                            f"release of diesel {named(CARGO_LOCK)} locks ({locked[0]})")
        elif version["version"].split(".")[:2] != release:
            findings.append(f"{named(CI)} installs diesel_cli {version['version']}, while {named(CARGO_LOCK)} "
                            f"locks diesel {locked[0]}: install the diesel_cli of that release")
    finish(findings)


# --- limits-enforced --------------------------------------------------------------------------

LIMITS_SOURCE = REPO / "server" / "wire" / "src" / "limits.rs"
# Writes the limits into the OpenAPI document's request schemas; it reads the fields but enforces
# none, so its reading is not counted.
LIMITS_DOCUMENTED = REPO / "server" / "api" / "src" / "schema" / "limits.rs"
LIMITS_STRUCT = re.compile(r"^pub struct Limits \{\n(.*?)^\}$", re.MULTILINE | re.DOTALL)
LIMITS_FIELD = re.compile(r"^    pub (\w+): u32,$")


def limits_enforced() -> None:
    """Clients hold their forms to the limits a deployment serves, and the server holds requests to
    the constants its modules name; each such constant reads its field of `LIMITS`, so a field no
    code reads is one the server enforces through a number of its own, or not at all."""
    struct = LIMITS_STRUCT.search(read(LIMITS_SOURCE))
    if struct is None:
        raise Unreadable(f"{named(LIMITS_SOURCE)} no longer defines `pub struct Limits {{ … }}`")
    fields = []
    for line in struct.group(1).splitlines():
        stripped = line.strip()
        # A field's attributes (a default for a deployment that predates it) go with the field
        # on the line after them.
        if stripped == "" or stripped.startswith("///") or stripped.startswith("#["):
            continue
        field = LIMITS_FIELD.fullmatch(line)
        if field is None:
            raise Unreadable(f"{named(LIMITS_SOURCE)}: cannot read `{stripped}` as a field of `Limits`")
        fields.append(field.group(1))
    read_lines = [line for source in rust_sources() if source not in (LIMITS_SOURCE, LIMITS_DOCUMENTED)
                  for line in outside_tests(read(source))]
    findings = [
        f"{named(LIMITS_SOURCE)}: `LIMITS.{field}` is served to clients but read nowhere: make the constant "
        "that enforces it read the field, or take the field out"
        for field in fields
        if not any(re.search(rf"\bLIMITS\.{field}\b", line) for line in read_lines)
    ]
    finish(findings)


# --- sent -------------------------------------------------------------------------------------


class NotSent:
    """Why a type that derives `Serialize` and a schema is not one the server sends."""

    REQUEST = "a request body, serialized only to be kept as it came; its options are optional"
    READ_FROM_OTHERS = "written by another program, whose omissions the schema allows"
    STORED = "kept in the server's own storage, never sent"


# Types exempt from `#[sent]`, by file and name, with their reasons.
NOT_SENT: dict[tuple[str, str], str] = {
    # The frames a client sends on the event stream, serialized by the GPUI client.
    ("server/wire/src/event_stream.rs", "ClientMessage"): NotSent.READ_FROM_OTHERS,
}

# A `#[derive(...)]`, the attributes and comments around it, and the item it is on.
DERIVED_ITEM = re.compile(
    r"((?:[ \t]*(?:#\[[^\n]*(?:\n(?![ \t]*(?:pub|#\[|//))[^\n]*)*\]|//[^\n]*)\n)*)"
    r"[ \t]*(?:pub(?:\([^)]*\))?\s+)?(struct|enum)\s+(\w+)[^{;(]*\{"
)
SENT_ATTRIBUTE = re.compile(r"#\[(?:(?:aspen_wire|message_gen|voice_protocol|crate)::)?sent\]")


def item_body(text: str, opening: int) -> str:
    """The text between the brace at `opening` and the one that closes it."""
    depth = 0
    for index in range(opening, len(text)):
        if text[index] == "{":
            depth += 1
        elif text[index] == "}":
            depth -= 1
            if depth == 0:
                return text[opening:index]
    raise Unreadable(f"an item's braces never close: {text[opening:opening + 80]!r}")


def sent() -> None:
    """utoipa and schemars take every `Option` field to be optional, so a type the server sends
    says "absent or a value" of what it always writes as `null` or a value, unless `#[sent]`
    decides from its serde attributes which it always writes. A response that forgot it would
    read as fine everywhere but in its clients' types."""
    findings, listed = [], set()
    for source in rust_sources():
        relative = str(source.relative_to(REPO))
        text = "\n".join(outside_tests(read(source)))
        for match in DERIVED_ITEM.finditer(text):
            attributes, name = match.group(1), match.group(3)
            derives = " ".join(re.findall(r"#\[derive\(([^\]]*)\)\]", attributes, re.S))
            if not re.search(r"(?<!De)\bSerialize\b", derives.replace("Deserialize", "")):
                continue
            if not re.search(r"\b(?:ToSchema|JsonSchema)\b", derives):
                continue
            if "Option<" not in item_body(text, match.end() - 1):
                continue
            key = (relative, name)
            if key in NOT_SENT:
                listed.add(key)
                if SENT_ATTRIBUTE.search(attributes):
                    findings.append(f"{relative}: {name} carries `#[sent]` and is listed in `NOT_SENT`; take it out of one")
            elif not SENT_ATTRIBUTE.search(attributes):
                findings.append(
                    f"{relative}: {name} derives `Serialize` and a schema and holds an `Option` but has no "
                    "`#[sent]`: put `#[aspen_wire::sent]` above its `#[derive(...)]`, or list it in `NOT_SENT` with "
                    "its reason"
                )
    findings += [
        f"{path}: {name} is listed in `NOT_SENT` but no longer derives `Serialize` and a schema with an "
        "`Option` there; take it out"
        for (path, name) in NOT_SENT
        if (path, name) not in listed
    ]
    finish(findings)


# --- settings-search-ids ---------------------------------------------------------------------

GPUI_SETTINGS = REPO / "client" / "gpui" / "app" / "src" / "settings_search" / "index.rs"
TS_SETTINGS = REPO / "client" / "packages" / "app" / "src" / "features" / "settings-search"
GPUI_SETTING_ENUM = re.compile(r"^pub enum Setting \{\n(.*?)^\}$", re.MULTILINE | re.DOTALL)
GPUI_SETTING_ID = re.compile(r'^    #\[strum\(serialize = "([^"]+)"\)\]$')
GPUI_SETTING_VARIANT = re.compile(r"^    ([A-Z]\w*),$")
# An index is the array `settingIndex<…>()([ … ])` holds; its entries are written as objects
# (`id: "…"`) or through a helper whose first argument is the id (`tab("…", …)`).
TS_INDEX = re.compile(r"\bsettingIndex<[^\n]*>\(\)\(\[\n(.*?)^\]\);$", re.MULTILINE | re.DOTALL)
TS_INDEX_ID = re.compile(r'^\s*(?:\{\s*)?id: "([^"]+)",|^\s*\w+\("([^"]+)",')


class GpuiOnly:
    """Why a setting of the GPUI client's has no counterpart in the TypeScript client."""

    BROWSER_PROVIDES = "what the setting controls, the TypeScript client's browser engine provides itself"


# GPUI settings no TypeScript index has, by id, with their reasons.
GPUI_ONLY_SETTINGS: dict[str, str] = {
    # OpenH264 on Linux: Chromium and WebKit play H.264 themselves.
    "user.audio.h264": GpuiOnly.BROWSER_PROVIDES,
    # The spell checker on Linux: Chromium and Electron check spelling themselves.
    "user.language.spelling": GpuiOnly.BROWSER_PROVIDES,
}


def gpui_setting_ids() -> list[str]:
    """The id of each variant of the GPUI client's `Setting`, which its strum name is."""
    enum = GPUI_SETTING_ENUM.search(read(GPUI_SETTINGS))
    if enum is None:
        raise Unreadable(f"{named(GPUI_SETTINGS)} no longer defines `pub enum Setting {{ … }}`")
    ids, pending = [], None
    for line in enum.group(1).splitlines():
        if line.strip() == "" or line.strip().startswith("///"):
            continue
        attribute, variant = GPUI_SETTING_ID.fullmatch(line), GPUI_SETTING_VARIANT.fullmatch(line)
        if attribute is not None and pending is None:
            pending = attribute.group(1)
        elif variant is not None and pending is not None:
            ids.append(pending)
            pending = None
        else:
            raise Unreadable(
                f"{named(GPUI_SETTINGS)}: cannot read `{line.strip()}` as a `Setting` variant under its "
                '`#[strum(serialize = "…")]`'
            )
    if pending is not None or not ids:
        raise Unreadable(f"{named(GPUI_SETTINGS)}: `Setting` has no variants, or an id with no variant under it")
    return ids


def typescript_setting_ids() -> set[str]:
    """Every id of the TypeScript client's settings search indexes."""
    ids, indexes = set(), 0
    for source in sorted(TS_SETTINGS.glob("*.ts")):
        for index in TS_INDEX.finditer(read(source)):
            indexes += 1
            for line in index.group(1).splitlines():
                found = TS_INDEX_ID.match(line)
                if found is not None:
                    ids.add(found.group(1) or found.group(2))
                elif re.search(r"\bid\b", line) and not re.search(r"\bid\(", line):
                    raise Unreadable(f"{named(source)}: cannot read the id in `{line.strip()}`")
    if indexes == 0 or not ids:
        raise Unreadable(f"{named(TS_SETTINGS)} holds no `settingIndex<…>()([ … ]);` with ids")
    return ids


def settings_search_ids() -> None:
    """The settings search finds the same settings in both clients by the same ids: a reader of
    either client's index, or of the anchors, finds the setting the other means, and a setting
    one client adds under a new name is caught before the two diverge."""
    known, gpui = typescript_setting_ids(), gpui_setting_ids()
    findings = [
        f"{named(GPUI_SETTINGS)}: `{setting}` is no id of the TypeScript client's settings search "
        f"({named(TS_SETTINGS)}): name it by the id the TypeScript client's index gives the same setting, "
        "add the setting there first, or list it in `GPUI_ONLY_SETTINGS` with its reason"
        for setting in gpui
        if setting not in known and setting not in GPUI_ONLY_SETTINGS
    ]
    findings += [
        f"`{setting}` is listed in `GPUI_ONLY_SETTINGS`, but the TypeScript client's settings search has it; "
        "take it out"
        for setting in GPUI_ONLY_SETTINGS
        if setting in known
    ]
    findings += [
        f"`{setting}` is listed in `GPUI_ONLY_SETTINGS`, but the GPUI client has no such setting; take it out"
        for setting in GPUI_ONLY_SETTINGS
        if setting not in gpui
    ]
    finish(findings)


# --- usage-descriptions -----------------------------------------------------------------------

MAC_BUNDLE = REPO / "client" / "gpui" / "desktop" / "macos" / "bundle.py"
ELECTRON_BUILDER = REPO / "client" / "packages" / "desktop" / "electron-builder.yml"


def usage_descriptions() -> None:
    """Both desktop apps give macOS the same reason for each device they ask for, so a person
    is asked alike whichever Aspen they run, and one that asks for something new says why in
    both."""
    gpui = python_constant(MAC_BUNDLE, "USAGE_DESCRIPTIONS")
    extended = (load_yaml(ELECTRON_BUILDER).get("mac") or {}).get("extendInfo")
    if not isinstance(extended, dict):
        raise Unreadable(f"{named(ELECTRON_BUILDER)} has no `mac.extendInfo` table")
    electron = {key: value for key, value in extended.items() if key.endswith("UsageDescription")}
    findings = []
    for key in sorted(gpui.keys() | electron.keys()):
        if key not in electron:
            findings.append(f"{named(MAC_BUNDLE)} gives `{key}`, which {named(ELECTRON_BUILDER)}'s "
                            "`mac.extendInfo` lacks: add it there, or take it out of `USAGE_DESCRIPTIONS`")
        elif key not in gpui:
            findings.append(f"{named(ELECTRON_BUILDER)}'s `mac.extendInfo` gives `{key}`, which "
                            f"`USAGE_DESCRIPTIONS` in {named(MAC_BUNDLE)} lacks: add it there")
        elif gpui[key] != electron[key]:
            findings.append(f"`{key}` reads {gpui[key]!r} in {named(MAC_BUNDLE)} but {electron[key]!r} in "
                            f"{named(ELECTRON_BUILDER)}: word them alike")
    finish(findings)


# --- gpui-linux-packages ----------------------------------------------------------------------

LINUX_PACKAGE = REPO / "client" / "gpui" / "desktop" / "linux" / "package.py"
GPUI_FLATPAK = REPO / "client" / "gpui" / "desktop" / "linux" / "com.aspen_chat.client.gpui.yml"
ELECTRON_FLATPAK = REPO / "client" / "packages" / "desktop" / "flatpak" / "com.aspen_chat.client.yml"
GPUI_DESKTOP_MAIN = REPO / "client" / "gpui" / "desktop" / "src" / "main.rs"
GPUI_PROFILE = REPO / "client" / "gpui" / "io" / "src" / "native_profile.rs"
GPUI_BACKGROUND = REPO / "client" / "gpui" / "app" / "src" / "background.rs"
GPUI_COLLECT = REPO / "client" / "gpui" / "attributions" / "src" / "collect.rs"
NATIVE_ATTRIBUTIONS = REPO / "client" / "packages" / "app" / "attributions" / "native.ts"
FLATPAK_FILES = REPO / "client" / "packages" / "desktop" / "src" / "release" / "flatpakFiles.ts"


def one_match(path: Path, pattern: str, what: str) -> re.Match:
    """The one match of `pattern`, anchored to whole lines, in `path`."""
    found = list(re.finditer(pattern, read(path), re.M))
    if len(found) != 1:
        raise Unreadable(f"{named(path)} has {len(found)} lines declaring {what}, not one")
    return found[0]


def gpui_linux_packages() -> None:
    """The GPUI client's Linux packages name the app as the app names itself, install the desktop
    entry and icons its window and tray name, list the zypak the Electron app's attributions list
    at the base app both Flatpaks are built on, and find their runtime where the Electron app's
    bundle says."""
    name = python_constant(LINUX_PACKAGE, "NAME")
    title = python_constant(LINUX_PACKAGE, "TITLE")
    flatpak_id = python_constant(LINUX_PACKAGE, "FLATPAK_ID")
    runtime_repo = python_constant(LINUX_PACKAGE, "RUNTIME_REPO")
    findings = []

    def compare(ours: str, where: Path, theirs: str, what: str) -> None:
        if ours != theirs:
            findings.append(f"{named(LINUX_PACKAGE)} gives {what} as {ours!r}, but {named(where)} as "
                            f"{theirs!r}: make them the same")

    compare(name, GPUI_DESKTOP_MAIN,
            one_match(GPUI_DESKTOP_MAIN, r'^const APP_ID: &str = "([^"]+)";$', "`APP_ID`")[1], "the app's id")
    compare(title, GPUI_PROFILE,
            one_match(GPUI_PROFILE, r'^pub const APP_NAME: &str = "([^"]+)";$', "`APP_NAME`")[1], "the app's name")
    identity = one_match(GPUI_BACKGROUND, r'^\s*cx\.set_app_identity\("([^"]+)", "([^"]+)"\);$', "the app's identity")
    compare(flatpak_id, GPUI_BACKGROUND, identity[1], "the Flatpak's id")
    compare(title, GPUI_BACKGROUND, identity[2], "the app's name")
    compare(runtime_repo, FLATPAK_FILES,
            one_match(FLATPAK_FILES, r'^export const RUNTIME_REPO = "([^"]+)";$', "`RUNTIME_REPO`")[1],
            "where the runtime is found")
    ours, theirs = load_yaml(GPUI_FLATPAK), load_yaml(ELECTRON_FLATPAK)
    if ours.get("app-id") != flatpak_id:
        findings.append(f"{named(GPUI_FLATPAK)} is the Flatpak {ours.get('app-id')!r}, not {flatpak_id!r}")
    for key in ("runtime", "runtime-version", "sdk", "base", "base-version"):
        if ours.get(key) != theirs.get(key):
            findings.append(f"{named(GPUI_FLATPAK)} gives `{key}` as {ours.get(key)!r}, but {named(ELECTRON_FLATPAK)} "
                            f"as {theirs.get(key)!r}: both are built on the one base app sources.json pins")
    zypak = one_match(GPUI_COLLECT, r'^const ZYPAK_VERSION: &str = "([^"]+)";$', "`ZYPAK_VERSION`")[1]
    electron_zypak = one_match(
        NATIVE_ATTRIBUTIONS,
        r'^    name: "zypak",\n(?:    (?!version:).*\n)*?    version: \{ flatpak: BASE_APP_COMMIT, own: "([^"]+)" \},$',
        "zypak's version",
    )[1]
    if zypak != electron_zypak:
        findings.append(f"{named(GPUI_COLLECT)} lists zypak {zypak}, but {named(NATIVE_ATTRIBUTIONS)} {electron_zypak}: "
                        "both Flatpaks carry the base app's")
    finish(findings)


# --- screen-quality ---------------------------------------------------------------------------

BROWSER_MEDIA = REPO / "client" / "packages" / "protocol" / "src" / "browserMedia.ts"
WEBRTC_SHIM = REPO / "client" / "gpui" / "webrtc" / "shim" / "shim.h"


def screen_quality() -> None:
    """Both clients send a shared screen at its own size up to the same bound, at up to the same
    frames a second: the TypeScript client asks the browser's capture for it, the GPUI client's
    shim scales and paces what it captures to it."""
    block = one_match(
        BROWSER_MEDIA,
        r"^const SCREEN_QUALITY: MediaTrackConstraints = \{\n((?:  .*\n)*?)\};$",
        "`SCREEN_QUALITY`",
    )[1]
    typescript = {}
    for key in ("width", "height", "frameRate"):
        found = re.findall(rf"^  {key}: \{{[^}}]*\bmax: (\d+)\b[^}}]*\}},$", block, re.M)
        if len(found) != 1:
            raise Unreadable(f"{named(BROWSER_MEDIA)}'s `SCREEN_QUALITY` has {len(found)} `{key}` maxima, not one")
        typescript[key] = int(found[0])
    shim = read(WEBRTC_SHIM)

    def constant(name: str) -> int:
        found = re.findall(rf"\b{name} = (\d+)\b", shim)
        if len(found) != 1:
            raise Unreadable(f"{named(WEBRTC_SHIM)} gives `{name}` {len(found)} values, not one")
        return int(found[0])

    findings = []
    for key, name in (
        ("width", "AWR_SCREEN_MAX_WIDTH"),
        ("height", "AWR_SCREEN_MAX_HEIGHT"),
        ("frameRate", "AWR_SCREEN_FPS"),
    ):
        if constant(name) != typescript[key]:
            findings.append(f"{named(WEBRTC_SHIM)} gives `{name}` {constant(name)}, but {named(BROWSER_MEDIA)}'s "
                            f"`SCREEN_QUALITY` asks for a `{key}` of at most {typescript[key]}: make them agree")
    finish(findings)


GPUI_FORKS = REPO / "client" / "gpui" / "forks"


def gpui_forks() -> None:
    """`GPUI_FORKS/README.md` says of each fork what differs from upstream and when to drop it, in
    one section under the fork's directory name."""
    held = sorted(manifest.parent.name for manifest in GPUI_FORKS.glob("*/Cargo.toml"))
    readme = GPUI_FORKS / "README.md"
    described = re.findall(r"^## `([^`]+)`$", read(readme), re.MULTILINE)
    findings = []
    for name in sorted({*held, *described}):
        if name not in held:
            findings.append(f"{named(readme)} describes `{name}`, which is no fork: remove its section")
        elif described.count(name) != 1:
            findings.append(f"{named(readme)} has {described.count(name)} sections named `{name}`: "
                            "give each fork one")
    finish(findings)


RULES: dict[str, Callable[[], None]] = {
    "postgres-minimum": postgres_minimum,
    "postgres-extensions": postgres_extensions_rule,
    "service-images": service_images,
    "crate-diagram": crate_diagram,
    "client-diagram": client_diagram,
    "nats-diagram": nats_diagram,
    "translations": translations,
    "pinned-actions": pinned_actions,
    "rust-toolchain": rust_toolchain,
    "media-prefixes": media_prefixes,
    "merge-patches": merge_patches,
    "unknown-fields": unknown_fields,
    "diesel-cli": diesel_cli,
    "limits-enforced": limits_enforced,
    "sent": sent,
    "settings-search-ids": settings_search_ids,
    "usage-descriptions": usage_descriptions,
    "gpui-linux-packages": gpui_linux_packages,
    "screen-quality": screen_quality,
    "gpui-forks": gpui_forks,
}


def main(arguments: list[str]) -> int:
    unknown = [name for name in arguments if name not in RULES]
    if unknown:
        print(f"lockstep: no rule named {', '.join(unknown)}; the rules are {', '.join(RULES)}", file=sys.stderr)
        return 2
    failed = False
    for name in arguments or list(RULES):
        try:
            RULES[name]()
        except Disagreement as disagreement:
            failed = True
            for finding in disagreement.findings:
                print(f"lockstep {name}: {finding}", file=sys.stderr)
        except Unreadable as error:
            failed = True
            print(f"lockstep {name}: {error}", file=sys.stderr)
        else:
            print(f"lockstep {name}: agrees")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
