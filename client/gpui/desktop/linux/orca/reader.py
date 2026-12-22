"""Starts Orca as `/usr/bin/orca` does, but under a name of its own, and without looking for an Orca
already running: the desktop's own Orca, if any, looks for others by that name and would refuse to
start beside this one. What it presents goes to the files `session.py` names over D-Bus."""

import os
import sys

# Orca finds its own files from the prefix it is installed under.
sys.prefix = "/usr"
sys.argv = ["aspen-orca-check"]

from gi.repository import GLib  # noqa: E402
from orca import dbus_service, orca, remote_controller_bridge  # noqa: E402

dbus_service.get_remote_controller().set_handler(remote_controller_bridge.get_bridge())
for part in ("extensions", "sounds"):
    os.makedirs(os.path.join(GLib.get_user_data_dir(), "orca", part), exist_ok=True)
sys.exit(orca.main())
