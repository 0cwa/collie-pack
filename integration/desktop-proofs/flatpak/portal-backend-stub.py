#!/usr/bin/python3
"""Headless stand-in for a desktop's portal backend (KDE's or GNOME's) so xdg-desktop-portal can answer
Background.RequestBackground inside the test container. It logs every call it gets and approves them."""
import sys
import dbus, dbus.service, dbus.mainloop.glib
from gi.repository import GLib

LOG = open(sys.argv[1], "a", buffering=1)
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)

class Background(dbus.service.Object):
    I = "org.freedesktop.impl.portal.Background"
    @dbus.service.method(I, out_signature="a{sv}")
    def GetAppState(self):
        return {}
    @dbus.service.method(I, in_signature="oss", out_signature="ua{sv}")
    def NotifyBackground(self, handle, app_id, name):
        LOG.write("backend NotifyBackground %s %s\n" % (app_id, name)); return 0, {"result": dbus.UInt32(2)}
    @dbus.service.method(I, in_signature="sbasu", out_signature="b")
    def EnableAutostart(self, app_id, enable, commandline, flags):
        LOG.write("backend EnableAutostart app=%s enable=%s cmd=%s\n" % (app_id, bool(enable), list(map(str, commandline)))); return True

class Access(dbus.service.Object):
    I = "org.freedesktop.impl.portal.Access"
    @dbus.service.method(I, in_signature="osssssa{sv}", out_signature="ua{sv}")
    def AccessDialog(self, handle, app_id, parent, title, subtitle, body, options):
        LOG.write("backend AccessDialog app=%s title=%r subtitle=%r body=%r\n" % (app_id, str(title), str(subtitle), str(body))); return 0, {}

bus = dbus.SessionBus()
name = dbus.service.BusName("org.freedesktop.impl.portal.desktop.stub", bus)
Background(bus, "/org/freedesktop/portal/desktop"); Access(bus, "/org/freedesktop/portal/desktop")
GLib.MainLoop().run()
