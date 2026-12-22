"""A PipeWire of the sandbox's own, whose speakers are null sinks: what plays to one goes nowhere
but its monitor, which the check records. Its sockets are made in the sandbox's `XDG_RUNTIME_DIR`,
inside the sandbox's own `/run`, so no program outside the sandbox can reach it, and it has no
device to play to (`sandbox.py` gives the sandbox no `/dev/snd`)."""

from __future__ import annotations

import dataclasses
import math
import os
import struct
import subprocess
import wave
from collections.abc import Sequence
from pathlib import Path

from desktop import Desktop
from sandbox import RUN

# The speakers, as their node names, which PulseAudio's clients know them by: the first is the
# system's default, where voice chat plays unless one is chosen.
VOICE, NOTIFICATIONS = "aspen_voice", "aspen_notifications"
RATE = 48_000
# The loudest a recording may be and still be silence: a null sink's monitor is all zeros where
# nothing plays.
SILENT = 0
# Where a sound begins: the first sample this loud after a tenth of a second of none.
ONSET, QUIET_BEFORE = 200, RATE // 10
# How much of a sound is compared, and how far either way of its onset: the app's sounds reach the
# speaker sample for sample (WebRTC plays at the recordings' rate, and the voice is at full volume),
# so a sound is the recording it correlates with all but exactly.
COMPARED, SLACK, ALIKE = RATE // 10, 8, 0.98


def sink(name: str, priority: int) -> str:
    """A null sink named `name`, which WirePlumber prefers as the default over one of a lower
    `priority`."""
    return f"""  {{ factory = adapter
    args = {{
      factory.name = support.null-audio-sink
      node.name = "{name}"
      node.description = "{name}"
      media.class = Audio/Sink
      object.linger = true
      audio.position = [ FL FR ]
      priority.session = {priority}
      priority.driver = {priority}
    }}
  }}
"""


class Sound:
    def __init__(self, desktop: Desktop):
        """Starts PipeWire, WirePlumber, which links what plays to a speaker, and PipeWire's
        PulseAudio server, which the app plays through."""
        self.desktop = desktop
        configured = Path(os.environ["XDG_CONFIG_HOME"]) / "pipewire" / "pipewire.conf.d"
        configured.mkdir(parents=True, exist_ok=True)
        sinks = sink(VOICE, 2000) + sink(NOTIFICATIONS, 1000)
        (configured / "aspen-speakers.conf").write_text(f"context.objects = [\n{sinks}]\n")
        for program in ("pipewire", "wireplumber", "pipewire-pulse"):
            desktop.start(program, program)
        desktop.until("PipeWire's PulseAudio server", self._speakers_listed, 30)

    def _speakers_listed(self) -> bool:
        listed = subprocess.run(
            ["pactl", "list", "short", "sinks"], capture_output=True, text=True, check=False
        )
        names = {line.split("\t")[1] for line in listed.stdout.splitlines() if "\t" in line}
        return {VOICE, NOTIFICATIONS} <= names

    def record(self, speaker: str) -> Recording:
        return Recording(self.desktop, speaker)


def samples(data: bytes) -> tuple[int, ...]:
    count = len(data) // 2
    return struct.unpack(f"<{count}h", data[: count * 2])


def read_recordings(folder: Path) -> dict[str, tuple[int, ...]]:
    """The app's sounds, by their file's name without `.wav`, from the folder the app builds them
    in from (`app::sounds`), each from its onset."""
    recordings = {}
    for file in sorted(folder.glob("*.wav")):
        with wave.open(str(file)) as read:
            if (read.getframerate(), read.getnchannels(), read.getsampwidth()) != (RATE, 1, 2):
                raise ValueError(f"{file} is not 16-bit mono at {RATE} Hz")
            recording = samples(read.readframes(read.getnframes()))
        begins = onset(recording)
        if begins is None:
            raise ValueError(f"{file} is silent")
        recordings[file.stem] = recording[begins:]
    return recordings


def onset(recorded: Sequence[int], start: int = 0) -> int | None:
    """The first onset at or after `start`, the recording's beginning counting as quiet."""
    quiet = 0
    for sample in reversed(recorded[max(0, start - QUIET_BEFORE) : start]):
        if abs(sample) > ONSET:
            break
        quiet += 1
    if quiet == start:
        quiet = QUIET_BEFORE
    for at in range(start, len(recorded)):
        if abs(recorded[at]) > ONSET:
            if quiet >= QUIET_BEFORE:
                return at
            quiet = 0
        else:
            quiet += 1
    return None


@dataclasses.dataclass
class Match:
    """How closely what was recorded follows a recording from `at`, where it lines up best:
    `likeness` is 1 for the same samples at any volume, and `volume` what it is played at."""

    likeness: float
    at: int
    volume: float


def alike(recorded: Sequence[int], at: int, recording: Sequence[int]) -> Match:
    """How closely what was recorded from `at` follows `recording`, at the nearest of the offsets
    within `SLACK`."""
    theirs = recording[:COMPARED]
    their_power = sum(sample * sample for sample in theirs)
    best = Match(0.0, at, 0.0)
    for offset in range(-SLACK, SLACK + 1):
        start = at + offset
        ours = recorded[start : start + len(theirs)]
        if start < 0 or len(ours) < len(theirs):
            continue
        size = math.sqrt(sum(sample * sample for sample in ours) * their_power)
        if size:
            product = sum(a * b for a, b in zip(ours, theirs, strict=True))
            if product / size > best.likeness:
                best = Match(product / size, start, product / their_power)
    return best


class Recording:
    """What plays to a speaker from now until it is read."""

    def __init__(self, desktop: Desktop, speaker: str):
        self.speaker = speaker
        self.file = RUN / f"recorded-{speaker}.raw"
        self.file.unlink(missing_ok=True)
        self.recorder = desktop.start(
            f"record-{speaker}",
            *("parecord", f"--device={speaker}.monitor", "--raw", "--format=s16le"),
            *(f"--rate={RATE}", "--channels=1", "--latency-msec=20", str(self.file)),
        )
        self.desktop = desktop
        self.desktop.until(f"recording {speaker}", self.file.exists)

    def loudest(self) -> int:
        """The loudest sample recorded so far."""
        return max(map(abs, samples(self.file.read_bytes())), default=0)

    def heard(self, recordings: dict[str, tuple[int, ...]]) -> list[str]:
        """The sounds recorded so far, in order, each named by the recording it is, or `unknown`.

        Each sound named is taken out of what was recorded before the next is looked for, so one
        that begins while another plays, or in the quiet of its tail, is found as it would be
        alone; and a quiet moment within a sound named is no onset."""
        recorded = list(samples(self.file.read_bytes()))
        named: list[str] = []
        at = onset(recorded)
        while at is not None:
            matches = {name: alike(recorded, at, sound) for name, sound in recordings.items()}
            name, match = max(matches.items(), key=lambda pair: pair[1].likeness)
            if match.likeness >= ALIKE:
                named.append(name)
                for index, sample in enumerate(recordings[name][: len(recorded) - match.at]):
                    recorded[match.at + index] -= round(sample * match.volume)
            else:
                named.append("unknown")
            at = onset(recorded, at + 1)
        return named

    def stop(self) -> int:
        """Stops recording, and answers the loudest sample recorded."""
        self.recorder.terminate()
        self.desktop.ended(f"record-{self.speaker}")
        return self.loudest()
