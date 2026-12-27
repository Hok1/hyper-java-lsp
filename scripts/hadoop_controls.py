"""Run negative controls against an intact public Windows measurement on stdin."""
import re
import sys
import unittest

from check_hadoop import verify

LOG = sys.stdin.read()


class Receipt(unittest.TestCase):
    def test_replay(self):
        self.assertEqual(verify(LOG)["endpoints"], 459)

    def test_wrong_page_boundary(self):
        lines = LOG.splitlines()
        at = next(i for i, line in enumerate(lines) if "references status=Ok complete=true n=200 " in line)
        lines.insert(at - 1, lines.pop(at))
        with self.assertRaises(ValueError):
            verify("\n".join(lines))

    def test_interleaved_operations(self):
        lines = LOG.splitlines()
        at = next(i for i, line in enumerate(lines) if "MIX hadoop definition status=" in line)
        next_op = next(i for i, line in enumerate(lines) if "ENDPOINT implementation " in line)
        lines.insert(next_op, lines.pop(at))
        with self.assertRaises(ValueError):
            verify("\n".join(lines))

    def test_wrong_phase_order(self):
        lines = LOG.splitlines()
        cold = next(i for i, line in enumerate(lines) if "MIX hadoop cold " in line)
        reopen = next(i for i, line in enumerate(lines) if "MIX hadoop reopen " in line)
        lines[cold], lines[reopen] = lines[reopen], lines[cold]
        with self.assertRaises(ValueError):
            verify("\n".join(lines))

    def test_other_sdk(self):
        with self.assertRaises(ValueError):
            verify(re.sub(r"(?<=[=#])[a-f0-9]{40}", "0"*40, LOG, flags=re.MULTILINE))

    def test_reject_changes(self):
        for before, after in (
            ("failed_files=10690", "failed_files=11992"),
            ("hits=1362 ", "hits=0 "),
            ("parses=21375 ", "parses=23984 "),
            ("java features=[persistent]", "java features=[unknown]"),
            ("line: 30, character: 7", "line: 30, character: 8"),
            ("references status=Ok complete=true n=400", "references status=Partial complete=false n=400"),
            ("mid_cancel=Cancelled items=0", "mid_cancel=Cancelled items=1"),
            ("production=381 test=74", "production=382 test=73"),
            ("4286d307e210d42d", "0286d307e210d42d"),
            ("MIX hadoop ws=", "uncaptured ws="),
            ("mid_cancel=Cancelled items=0", "mid_cancel=Cancelled items=01"),
            ("MIX hadoop reopen us=", "MIX hadoop reopen unknown="),
            ("MIX hadoop definition status=Ok", "MIX hadoop definition status=Stale"),
            ("exact=1 us=", "exact=1 us=missing"),
        ):
            with self.subTest(before=before):
                self.assertIn(before, LOG)
                with self.assertRaises(ValueError):
                    changed = LOG.replace(before, after)
                    if before.startswith("failed_files="):
                        changed = changed.replace("writes=1302 ", "writes=0 ")
                    verify(changed)


if __name__ == "__main__":
    unittest.main()
