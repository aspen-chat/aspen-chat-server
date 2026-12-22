"""Runs a command where nothing of the desktop it is started from exists: a process namespace of its
own, a `/run` and `/tmp` of its own (so no session bus, accessibility bus, Wayland, X, PipeWire, or
speech socket from outside), a `/dev` with no input and no sound device, a home of its own, and a
D-Bus session that starts the accessibility bus and nothing else. The graphics card and the network
are shared, the network for the deployment on loopback. It dies with whatever started it.

Sound goes nowhere, unless the command starts a PipeWire of its own (`shell/sound.py`), whose
sockets are in the sandbox's own `/run`, where nothing outside it can reach them."""

from __future__ import annotations

import os
import shutil
from pathlib import Path

# Where the run's directory and the checks of `desktop/linux` are found inside.
RUN, LINUX = Path("/aspen/run"), Path("/aspen/linux")
RUNTIME = Path("/run/aspen")
WAYLAND_DISPLAY = "aspen-nested"

BUS_LAUNCHER = "/usr/lib/at-spi-bus-launcher"
BUS_LAUNCHERS = (BUS_LAUNCHER, "/usr/libexec/at-spi-bus-launcher")

SESSION_CONFIG = f"""<!DOCTYPE busconfig PUBLIC
 "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <keep_umask/>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <servicedir>{RUN}/services</servicedir>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"""

# Sound that has nowhere to go, over there being no device to send it to.
SILENCE = {
    "PULSE_SERVER": "unix:/nowhere/pulse",
    "PIPEWIRE_REMOTE": "/nowhere/pipewire",
    "ALSA_CONFIG_PATH": "/dev/null",
}
# Sound that goes to the PipeWire the command starts in the sandbox, at the sockets it makes in
# `XDG_RUNTIME_DIR` by default, and to no device of ALSA's.
OWN_SOUND = {
    "PULSE_SERVER": f"unix:{RUNTIME}/pulse/native",
    "ALSA_CONFIG_PATH": "/dev/null",
}

MEMORY_LIMIT = "8G"


def bus_launcher() -> str | None:
    return next((path for path in BUS_LAUNCHERS if os.path.exists(path)), None)


def command(run: Path, binds: list[Path], inside: list[str], sound: bool = False) -> list[str]:
    """The command running `inside` with `run` its directory to write, and `binds` to be read at
    their own paths; with `sound`, its programs' sound goes to the PipeWire `inside` starts."""
    run = run.resolve()
    services = run / "services"
    services.mkdir(parents=True, exist_ok=True)
    (run / "home").mkdir(exist_ok=True)
    (services / "org.a11y.Bus.service").write_text(
        f"[D-BUS Service]\nName=org.a11y.Bus\nExec={bus_launcher()}\n"
    )
    (run / "session.conf").write_text(SESSION_CONFIG)
    home = RUN / "home"
    environment = {
        "HOME": str(home),
        "USER": "aspen",
        "PATH": "/usr/bin",
        "LANG": "en_US.UTF-8",
        "XDG_RUNTIME_DIR": str(RUNTIME),
        "XDG_CONFIG_HOME": str(home / "config"),
        "XDG_DATA_HOME": str(home / "data"),
        "XDG_CACHE_HOME": str(home / "cache"),
        "XDG_STATE_HOME": str(home / "state"),
        "XDG_SESSION_TYPE": "wayland",
        "WAYLAND_DISPLAY": WAYLAND_DISPLAY,
        "GSETTINGS_BACKEND": "memory",
        "ATSPI_DBUS_IMPLEMENTATION": "dbus-daemon",
        **(OWN_SOUND if sound else SILENCE),
    }
    graphics = [
        device
        for device in ("dri", "nvidia0", "nvidiactl", "nvidia-modeset", "nvidia-uvm")
        if os.path.exists(f"/dev/{device}")
    ]
    sandbox = [
        *("bwrap", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--die-with-parent"),
        *("--new-session", "--clearenv"),
        *("--ro-bind", "/usr", "/usr", "--ro-bind", "/etc", "/etc", "--ro-bind", "/sys", "/sys"),
        *("--symlink", "usr/bin", "/bin", "--symlink", "usr/lib", "/lib"),
        *("--symlink", "usr/bin", "/sbin", "--symlink", "usr/lib64", "/lib64"),
        *("--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp", "--tmpfs", "/run"),
        *("--perms", "0700", "--dir", str(RUNTIME), "--tmpfs", "/var", "--tmpfs", "/dev/shm"),
        *(part for bind in binds for part in ("--ro-bind", str(bind), str(bind))),
        *("--ro-bind", str(Path(__file__).resolve().parents[1]), str(LINUX)),
        *("--bind", str(run), str(RUN), "--chdir", str(RUN)),
        *(
            part
            for device in graphics
            for part in ("--dev-bind", f"/dev/{device}", f"/dev/{device}")
        ),
        *(part for name, value in environment.items() for part in ("--setenv", name, value)),
    ]
    session = ["dbus-run-session", f"--config-file={RUN}/session.conf", "--"]
    return [*memory_bound(), *sandbox, *session, *inside]


def memory_bound() -> list[str]:
    """Bounds what the session may take, where a systemd user session is there to do it, as a
    compositor that leaks would otherwise take the machine."""
    runtime = os.environ.get("XDG_RUNTIME_DIR", "")
    if not (shutil.which("systemd-run") and os.path.exists(f"{runtime}/systemd/private")):
        return []
    limits = (f"MemoryMax={MEMORY_LIMIT}", "MemorySwapMax=0")
    return ["systemd-run", "--user", "--scope", "-q", *(f"-p{limit}" for limit in limits), "--"]
