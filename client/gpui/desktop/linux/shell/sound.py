"""A PipeWire of the sandbox's own, whose speakers are null sinks: what plays to one goes nowhere
but its monitor, which the check records. Its sockets are made in the sandbox's `XDG_RUNTIME_DIR`,
inside the sandbox's own `/run`, so no program outside the sandbox can reach it, and it has no
device to play to (`sandbox.py` gives the sandbox no `/dev/snd`)."""

from __future__ import annotations

import math
import os
import struct
import subprocess
import wave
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
        begins = onsets(recording)
        if not begins:
            raise ValueError(f"{file} is silent")
        recordings[file.stem] = recording[begins[0] :]
    return recordings


def onsets(recorded: tuple[int, ...]) -> list[int]:
    found, quiet = [], QUIET_BEFORE
    for at, sample in enumerate(recorded):
        if abs(sample) > ONSET:
            if quiet >= QUIET_BEFORE:
                found.append(at)
            quiet = 0
        else:
            quiet += 1
    return found


def alike(recorded: tuple[int, ...], at: int, recording: tuple[int, ...]) -> float:
    """How closely what was recorded from `at` follows `recording`, at the nearest of the offsets
    within `SLACK`: 1 for the same samples at any volume."""
    theirs = recording[:COMPARED]
    their_size = math.sqrt(sum(sample * sample for sample in theirs))
    best = 0.0
    for offset in range(-SLACK, SLACK + 1):
        start = at + offset
        ours = recorded[start : start + len(theirs)]
        if start < 0 or len(ours) < len(theirs):
            continue
        size = math.sqrt(sum(sample * sample for sample in ours)) * their_size
        if size:
            best = max(best, sum(a * b for a, b in zip(ours, theirs, strict=True)) / size)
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
        """The sounds recorded so far, in order, each named by the recording it is, or `unknown`."""
        recorded = samples(self.file.read_bytes())
        named: list[str] = []
        # Where the sound last named ends, before which a quiet moment in it is no onset.
        ends = 0
        for at in onsets(recorded):
            if at < ends:
                continue
            likeness = {name: alike(recorded, at, sound) for name, sound in recordings.items()}
            name, closest = max(likeness.items(), key=lambda pair: pair[1])
            if closest >= ALIKE:
                named.append(name)
                ends = at + len(recordings[name])
            else:
                named.append("unknown")
        return named

    def stop(self) -> int:
        """Stops recording, and answers the loudest sample recorded."""
        self.recorder.terminate()
        self.desktop.ended(f"record-{self.speaker}")
        return self.loudest()
