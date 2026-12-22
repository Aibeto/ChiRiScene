"""test_dvai.py —— dvai 纯函数回归（无需设备/网络）。"""

import math
import unittest

import dvai


class DvaiTests(unittest.TestCase):
    def test_parse_header_reads_schema_and_names(self):
        header = dvai.parse_header(
            "# chiri-ai v=2 model=m schema=2 input=45 hidden=8 output=7 "
            "features=a,b outputs=x,y log=jsonl keys=\n"
        )
        self.assertEqual(header["v"], 2)
        self.assertEqual(header["model"], "m")
        self.assertEqual(header["features"], ["a", "b"])
        self.assertEqual(header["outputs"], ["x", "y"])

    def test_solve_zero_bias_centers_tanh_mean(self):
        ys = [-0.8, -0.4, -0.1, 0.2, 0.7]
        pre = [math.atanh(v) for v in ys]
        delta = dvai.solve_zero_bias(pre)
        after = [math.tanh(v + delta) for v in pre]
        self.assertAlmostEqual(sum(after) / len(after), 0.0, places=9)

    def test_solve_zero_bias_clamps_saturated_log_values(self):
        delta = dvai.solve_zero_bias([math.atanh(dvai.clamp_y(v)) for v in (-1.0, 0.5, 1.0)])
        self.assertTrue(math.isfinite(delta))
        self.assertLess(abs(sum(math.tanh(math.atanh(dvai.clamp_y(v)) + delta)
                                for v in (-1.0, 0.5, 1.0)) / 3.0), 1e-6)

    def test_preference_mapping_respects_limits(self):
        limits = {name: 0.1 for name in dvai.OUTPUT_NAMES}
        raw = [0.0] * len(dvai.OUTPUT_NAMES)
        perf = dvai.preference_map(raw, limits, [4] * 7)
        save = dvai.preference_map(raw, limits, [-4] * 7)
        self.assertAlmostEqual(perf[0], -0.1)
        self.assertAlmostEqual(perf[1], 0.1)
        self.assertAlmostEqual(save[0], 0.1)
        self.assertAlmostEqual(save[1], -0.1)

    def test_load_repo_model_and_forward_is_bounded(self):
        model = dvai.load_model(dvai.DEFAULT_MODEL)
        self.assertEqual(model["id"], "chiri-ai-v0.3-calibrated")
        self.assertEqual(len(model["b2"]), len(dvai.OUTPUT_NAMES))
        self.assertTrue(all(math.isfinite(v) and -1.0 < v < 1.0
                            for v in dvai.forward(model, [0.0] * model["input_dim"])))

    def test_load_limits_reads_nested_block(self):
        # 用项目真实配置只做字段完整性检查；避免在测试里复制整套 YAML。
        limits = dvai.load_limits(dvai.DEFAULT_LIMITS)
        self.assertEqual(set(limits), set(dvai.OUTPUT_NAMES))
        self.assertTrue(all(v > 0.0 for v in limits.values()))


if __name__ == "__main__":
    unittest.main()
