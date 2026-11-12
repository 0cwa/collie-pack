#!/usr/bin/python3
"""Headless portal backend for desktop/test/proof.sh."""
import sys

import dbus
import dbus.service
import dbus.mainloop.glib
from gi.repository import GLib


log = open(sys.argv[1], "a", buffering=1)
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)


class Backend(dbus.service.Object):
    @dbus.service.method("org.freedesktop.impl.portal.Background", out_signature="a{sv}")
    def GetAppState(self):
        return {}

    @dbus.service.method(
        "org.freedesktop.impl.portal.Background",
        in_signature="oss",
        out_signature="ua{sv}",
    )
    def NotifyBackground(self, handle, app_id, name):
        log.write(f"NotifyBackground app={app_id} name={name}\n")
        return 0, {"result": dbus.UInt32(2)}

    @dbus.service.method(
        "org.freedesktop.impl.portal.Background",
        in_signature="sbasu",
        out_signature="b",
    )
    def EnableAutostart(self, app_id, enable, commandline, flags):
        log.write(f"EnableAutostart app={app_id} enable={bool(enable)} commandline={list(map(str, commandline))}\n")
        return True

    @dbus.service.method(
        "org.freedesktop.impl.portal.Access",
        in_signature="osssssa{sv}",
        out_signature="ua{sv}",
    )
    def AccessDialog(self, handle, app_id, parent, title, subtitle, body, options):
        log.write(f"AccessDialog app={app_id} title={title!r}\n")
        return 0, {}


bus = dbus.SessionBus()
name = dbus.service.BusName("org.freedesktop.impl.portal.desktop.stub", bus)
backend = Backend(bus, "/org/freedesktop/portal/desktop")
GLib.MainLoop().run()
