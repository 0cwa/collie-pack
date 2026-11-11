# Environment for the Flatpak proof, sourced inside the container: throwaway HOME, private session bus.
export HOME=/fphome XDG_RUNTIME_DIR=/run/user/0 QT_QPA_PLATFORM=offscreen
export DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/0/bus
