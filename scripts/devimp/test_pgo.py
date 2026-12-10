"""dvpgo.py 聚焦回归：去重、版本筛选、样本来源准入与倾斜路径，不碰设备。"""
import io
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

import dvpgo as pgo

PERF = b"PERFILE2" + b"\0" * 120


class PgoTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(dir=Path(__file__).parent)
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)

    def add_snapshot(self, name, manifest_rows=(), files=()):
        pgo_dir = self.root / f"x_{name}" / "pgo"
        pgo_dir.mkdir(parents=True)
        if manifest_rows:
            (pgo_dir / "manifest.txt").write_text("\n".join(manifest_rows) + "\n", encoding="utf-8")
        for file in files:
            (pgo_dir / file).write_bytes(PERF)
        return pgo_dir

    def test_snapshot_manifest_parses_fields(self):
        d = self.add_snapshot("1000-000000", ["ts=1 file=perf_1.data tier=2 size=8 dur=120 "
                                              "freq=1000 soc=sm8550 kernel=k exe=1:2 fg=com.x"])
        rows = pgo._snapshot_manifests(self.root)
        self.assertEqual(len(rows), 1)
        self.assertEqual(rows[0]["fg"], "com.x")
        self.assertEqual(rows[0]["_pgo_dir"], str(d))

    def test_duplicate_perf_is_one_round(self):
        row = "ts=1 file=perf_1.data tier=2 size=8 dur=120 freq=1000 soc=sm8550 kernel=k exe=1:2"
        self.add_snapshot("1000-000000", [row], ["perf_1.data"])
        self.add_snapshot("1001-000000", [row], ["perf_1.data"])
        accepted, skipped = pgo.collect(self.root)
        self.assertEqual(len(accepted), 1)
        self.assertEqual(skipped, [])

    def test_legacy_freq_rejected_by_default(self):
        self.add_snapshot("1000-000000", ["ts=1 file=perf_1.data tier=2 size=8 dur=60 "
                                          "freq=200 soc=sm8550 kernel=k exe=1:2"],
                          ["perf_1.data"])
        accepted, skipped = pgo.collect(self.root)
        self.assertEqual(accepted, [])
        self.assertEqual(skipped[0][1], "freq_not_1000")

    def test_orphan_only_with_explicit_flag(self):
        self.add_snapshot("1000-000000", [], ["perf_1.data"])
        legacy, _ = pgo.collect(self.root)
        accepted, _ = pgo.collect(self.root, allow_orphan=True)
        self.assertEqual(legacy, [])
        self.assertEqual(accepted[0][0]["tier"], "orphan")

    def test_mixed_executables_rejected_unless_validation(self):
        self.add_snapshot("1000-000000", [
            "ts=1 file=perf_1.data tier=2 freq=1000 exe=1:2",
            "ts=2 file=perf_2.data tier=2 freq=1000 exe=3:4",
        ], ["perf_1.data", "perf_2.data"])
        accepted, _ = pgo.collect(self.root)
        self.assertIsNone(pgo._select_snapshot(accepted))
        self.assertEqual(len(pgo._select_snapshot(accepted, True)), 2)

    def test_argument_parser_requires_manifest(self):
        with redirect_stdout(io.StringIO()):
            with self.assertRaises(SystemExit):
                pgo.main(["some-dir"])


if __name__ == "__main__":
    unittest.main()
