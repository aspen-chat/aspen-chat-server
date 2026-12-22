"""What a desktop's panel and notification server are to the app, on the sandbox's own bus,
keeping what the app asks of them: a StatusNotifierWatcher, with which a tray icon registers, and
the notification server of the Desktop Notifications Specification. And the check's own object,
which the compositor's scripts (`windows.py`) answer to. dbus-python serves them on GLib's main
loop, which the desktop runs while it waits (`Desktop.listen`)."""

from __future__ import annotations

from dataclasses import dataclass

import dbus
import dbus.service

PROPERTIES = "org.freedesktop.DBus.Properties"

WATCHER = "org.kde.StatusNotifierWatcher"
NOTIFICATIONS = "org.freedesktop.Notifications"
# The name and interface the compositor's scripts call back on.
CHECK = "org.aspen_chat.ShellCheck"


class Watcher(dbus.service.Object):
    """The StatusNotifierWatcher a panel runs, with a host registered, as KDE Plasma's and GNOME's
    AppIndicator extension's both say they always have. An item is forgotten when the connection
    that registered it leaves the bus, as theirs forget it."""

    def __init__(self, bus: dbus.Bus):
        self.bus = bus
        self.name = dbus.service.BusName(WATCHER, bus)
        super().__init__(self.name, "/StatusNotifierWatcher")
        # Each item's service, as it registered it.
        self.items: list[str] = []

    @dbus.service.method(WATCHER, in_signature="s", sender_keyword="sender")
    def RegisterStatusNotifierItem(self, service: str, sender: str) -> None:  # noqa: N802
        # A service may be a bus name, or a path on the sender's connection.
        service = service if not service.startswith("/") else f"{sender}{service}"
        if service in self.items:
            return
        self.items.append(service)
        self.StatusNotifierItemRegistered(service)

        def owner_changed(owner: str) -> None:
            if not owner and service in self.items:
                self.items.remove(service)
                self.StatusNotifierItemUnregistered(service)

        self.bus.watch_name_owner(sender, owner_changed)

    @dbus.service.method(WATCHER, in_signature="s")
    def RegisterStatusNotifierHost(self, _service: str) -> None:  # noqa: N802
        pass

    @dbus.service.signal(WATCHER, signature="s")
    def StatusNotifierItemRegistered(self, _service: str) -> None:  # noqa: N802
        pass

    @dbus.service.signal(WATCHER, signature="s")
    def StatusNotifierItemUnregistered(self, _service: str) -> None:  # noqa: N802
        pass

    def _properties(self) -> dict[str, object]:
        return {
            "RegisteredStatusNotifierItems": dbus.Array(self.items, signature="s"),
            "IsStatusNotifierHostRegistered": dbus.Boolean(True),
            "ProtocolVersion": dbus.Int32(0),
        }

    @dbus.service.method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, _interface: str, name: str) -> object:  # noqa: N802
        return self._properties()[name]

    @dbus.service.method(PROPERTIES, in_signature="s", out_signature="a{sv}")
    def GetAll(self, _interface: str) -> dict[str, object]:  # noqa: N802
        return self._properties()


@dataclass
class Notified:
    """A notification as the app asked for it."""

    app_name: str
    summary: str
    body: str
    actions: list[str]


class Notifications(dbus.service.Object):
    """The notification server, which shows nothing and keeps what it was asked to show."""

    def __init__(self, bus: dbus.Bus):
        self.name = dbus.service.BusName(NOTIFICATIONS, bus)
        super().__init__(self.name, "/org/freedesktop/Notifications")
        self.notified: list[Notified] = []

    @dbus.service.method(NOTIFICATIONS, in_signature="susssasa{sv}i", out_signature="u")
    def Notify(  # noqa: N802
        self,
        app_name: str,
        replaces: int,
        _icon: str,
        summary: str,
        body: str,
        actions: list[str],
        _hints: dict,
        _timeout: int,
    ) -> int:
        self.notified.append(Notified(str(app_name), str(summary), str(body), list(actions)))
        return replaces or len(self.notified)

    @dbus.service.method(NOTIFICATIONS, in_signature="u")
    def CloseNotification(self, _id: int) -> None:  # noqa: N802
        pass

    @dbus.service.method(NOTIFICATIONS, out_signature="as")
    def GetCapabilities(self) -> list[str]:  # noqa: N802
        return ["body", "actions"]

    @dbus.service.method(NOTIFICATIONS, out_signature="ssss")
    def GetServerInformation(self) -> tuple[str, str, str, str]:  # noqa: N802
        return ("aspen-shell-check", "Aspen", "1", "1.2")

    @dbus.service.signal(NOTIFICATIONS, signature="uu")
    def NotificationClosed(self, _id: int, _reason: int) -> None:  # noqa: N802
        pass

    @dbus.service.signal(NOTIFICATIONS, signature="us")
    def ActionInvoked(self, _id: int, _action: str) -> None:  # noqa: N802
        pass


class Answers(dbus.service.Object):
    """What the compositor's scripts answer, by the name each was asked under."""

    def __init__(self, bus: dbus.Bus):
        self.name = dbus.service.BusName(CHECK, bus)
        super().__init__(self.name, "/")
        self.answers: dict[str, str] = {}

    @dbus.service.method(CHECK, in_signature="ss")
    def Answer(self, asked: str, answer: str) -> None:  # noqa: N802
        self.answers[str(asked)] = str(answer)
