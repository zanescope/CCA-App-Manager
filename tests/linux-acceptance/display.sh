#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Private display for check-fedora-rpm.sh. Never attach to the user's display.
set -euo pipefail
[[ $EUID != 0 && $HOME == /home/ccaqa && ! -e $XDG_RUNTIME_DIR ]]
umask 077
ulimit -c 0
cd "$HOME"
mkdir "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME"
wait_socket() {
  for ((i=0; i<300; i++)); do
    [[ ! -S $1 ]] || return 0
    sleep 0.05
  done
  tail -n 12 "$2" >&2
  exit 1
}

export LIBGL_ALWAYS_SOFTWARE=1
Xvfb :89 -nolisten tcp -noreset -screen 0 1600x1080x24 >x11.log 2>&1 &
wait_socket /tmp/.X11-unix/X89 x11.log
export GDK_BACKEND="$3" XDG_SESSION_TYPE="$3"
case "$3" in
  x11) export DISPLAY=:89 ;;
  wayland)
    # Nested Weston supplies a keyboard seat. Only Weston sees DISPLAY.
    export WAYLAND_DISPLAY=wayland-qa
    DISPLAY=:89 GDK_BACKEND=x11 weston -Bx11 --renderer=pixman --no-config \
      --socket="$WAYLAND_DISPLAY" --width=1440 --height=1000 --idle-time=0 >weston.log 2>&1 &
    wait_socket "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" weston.log
    ;;
  *) exit 2 ;;
esac
exec dbus-run-session -- python3 -I -B "$@"
