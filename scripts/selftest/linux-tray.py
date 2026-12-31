# Pretends to be a panel with a tray, so that a program believes its icon can be seen. Prints the icons that register.
import dbus, dbus.service, dbus.mainloop.glib
from gi.repository import GLib
dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
N = "org.kde.StatusNotifierWatcher"
class Tray(dbus.service.Object):
    items = []
    @dbus.service.method(N, in_signature="s", sender_keyword="who")
    def RegisterStatusNotifierItem(self, item, who=None): self.items.append(str(who) + str(item)); print("icon", item, flush=True)
    @dbus.service.method(N, in_signature="s")
    def RegisterStatusNotifierHost(self, h): pass
    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="ss", out_signature="v")
    def Get(self, i, p): return {"IsStatusNotifierHostRegistered": True, "ProtocolVersion": dbus.Int32(0)}.get(p, dbus.Array(self.items, signature="s"))
    @dbus.service.method("org.freedesktop.DBus.Properties", in_signature="s", out_signature="a{sv}")
    def GetAll(self, i): return {"IsStatusNotifierHostRegistered": True, "ProtocolVersion": dbus.Int32(0), "RegisteredStatusNotifierItems": dbus.Array(self.items, signature="s")}
bus = dbus.SessionBus(); name = dbus.service.BusName(N, bus); Tray(bus, "/StatusNotifierWatcher"); GLib.MainLoop().run()
