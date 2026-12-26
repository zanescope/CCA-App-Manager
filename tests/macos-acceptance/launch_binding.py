# SPDX-License-Identifier: AGPL-3.0-only
"""Select the one finished AppKit launch that a macOS acceptance run owns."""

import math


class BindingError(Exception):
    """No UI action or termination is allowed on an ambiguous or replaced target."""


def ready_launch(rows, *, requested, verify, locked=None):
    """Return a verified launch or None while Launch Services is still starting it.

    A rejected launch can be replaced by an approved one before AppKit finishes
    launching. Only a finished launch can establish ownership. Once established,
    PID, executable and launch date must match the original Swift quit guard.
    The verifier must check the bundle, including its origin when translocated.
    """
    if not rows:
        return None
    if len(rows) != 1:
        raise BindingError("AMBIGUOUS_LAUNCH")
    row = rows[0]
    if row.get("ready") is not True:
        return None
    pid, started = row.get("pid"), row.get("started")
    if (type(pid) is not int or pid <= 1 or type(started) not in (int, float)
            or not math.isfinite(started) or started <= 0 or started < requested - 1):
        raise BindingError("LAUNCH_IDENTITY")
    if locked is not None and (
        pid != locked["pid"] or row.get("exe") != locked.get("exe")
        or abs(started - locked["started"]) >= 0.001
    ):
        raise BindingError("BINDING_CHANGED")
    if not verify(row):
        raise BindingError("FOREIGN_LAUNCH")
    # Keep the very first launch date. Never accumulate drift across probes.
    return locked if locked is not None else row.copy()
