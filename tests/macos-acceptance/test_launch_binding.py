# SPDX-License-Identifier: AGPL-3.0-only
"""Run via python3 -IB -m unittest discover -s tests/macos-acceptance."""
import unittest

from launch_binding import BindingError, ready_launch


class LaunchTests(unittest.TestCase):
    def setUp(self):
        self.app = dict(pid=42, ready=True, started=104.2, exe="/copy/bin", own=True)

    def probe(self, *rows, locked=None):
        return ready_launch(rows, requested=100, verify=lambda row: row["own"], locked=locked)

    def test_rejected_pid_is_never_locked(self):
        locked = None
        for observations in ([dict(self.app, pid=41, ready=False)], [], [self.app]):
            locked = self.probe(*observations, locked=locked)
        self.assertEqual(locked, self.app)
        self.assertIsNot(locked, self.app)

    def test_wait_for_launch(self):
        self.assertIsNone(self.probe())
        self.assertIsNone(self.probe(dict(ready=False)))
        self.assertIsNone(self.probe(dict(ready=1)))

    def test_ambiguous_or_foreign(self):
        for rows in ([self.app, self.app], [dict(self.app, own=False)]):
            with self.subTest(rows=rows), self.assertRaises(BindingError):
                self.probe(*rows)

    def test_invalid_or_old(self):
        for field in (dict(pid=0), dict(pid=-1), dict(started=0), dict(started=98),
                      dict(started=float("inf")), dict(started=float("nan"))):
            with self.subTest(field=field), self.assertRaises(BindingError):
                self.probe(dict(self.app, **field))

    def test_post_launch_replacement(self):
        for field in (dict(pid=43), dict(exe="/other"), dict(started=105), dict(own=False)):
            with self.subTest(field=field), self.assertRaises(BindingError):
                self.probe(dict(self.app, **field), locked=self.app)

    def test_native_time_rounding_does_not_move_lock(self):
        current = self.probe(dict(self.app, started=104.2007), locked=self.app)
        self.assertIs(current, self.app)
        with self.assertRaises(BindingError):
            self.probe(dict(self.app, started=104.2014), locked=current)
