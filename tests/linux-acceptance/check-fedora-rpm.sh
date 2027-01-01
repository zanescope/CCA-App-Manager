#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
# Run only in a disposable Fedora guest, after installing the RPM with DNF.
set -euo pipefail

if [[ $# != 3 || ! $1 =~ ^(default|configured)$ || ! $2 =~ ^(x11|wayland)$ ||
      ! $3 =~ ^(forward|cold|portal-codex|portal-claude|vault-local|vault-lock|vault-reconnect|vault-in-place)$ ]]; then
  echo "usage: $0 default|configured x11|wayland forward|cold|portal-codex|portal-claude|vault-local|vault-lock|vault-reconnect|vault-in-place" >&2
  exit 2
fi
[[ $EUID == 0 && -f /etc/fedora-release && -x /usr/bin/cca-app-manager ]]
[[ $(id -u ccaqa) != 0 ]]
# Reject host drives before launching a guest process, even if the distro
# remaps its mount root. WSL's own 9p tools and graphics mounts are separate.
mounts=$(findmnt --noheadings --raw --output TARGET,FSTYPE,OPTIONS)
if grep -Eqi '^/mnt/[a-z](/| )|^[^ ]+ drvfs |^[^ ]+ 9p .*aname=drvfs' <<< "$mounts"; then
  echo "Run in a dedicated Fedora guest with Windows drive mounts disabled." >&2
  exit 2
fi
rpm -V cca-app-manager
probe="$(dirname "$(realpath "$0")")/rpm-desktop.py"
# Keep the test code outside the private mounts. Only this namespace sees
# the temporary directories. Ending PID 1 also ends any orphaned WebViews.
cd /
exec unshare --net --ipc --pid --fork --kill-child --mount --mount-proc -- bash -ec '
  mount --make-rprivate /
  mount -o remount,hidepid=2 /proc
  for dir in /tmp /run /home /mnt; do
    mount -t tmpfs -o nodev,nosuid,mode=755 tmpfs "$dir"
  done
  chmod 1777 /tmp
  install -d -o ccaqa -g ccaqa -m 0700 /home/ccaqa
  exec setpriv --reuid=ccaqa --regid=ccaqa --clear-groups env -i \
    PATH=/usr/bin:/usr/sbin HOME=/home/ccaqa USER=ccaqa LANG=C.UTF-8 \
    XDG_RUNTIME_DIR=/home/ccaqa/run XDG_CONFIG_HOME=/home/ccaqa/config \
    XDG_CACHE_HOME=/home/ccaqa/cache XDG_DATA_HOME=/home/ccaqa/share \
    /bin/bash "$@"
' rpm-display "$(dirname "$probe")/display.sh" "$probe" "$@"
