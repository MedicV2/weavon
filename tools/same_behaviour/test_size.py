import tempfile
import unittest
from pathlib import Path

import part_size


class PartSize(unittest.TestCase):
    def measure(self, size):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "program"
            path.write_bytes(b"\0" * size)
            return part_size.measure(part_size.ledger(path))

    def test_a_file_with_no_sections_is_measured_by_its_stripped_size(self):
        self.assertEqual(self.measure(4096), 4096)

    def test_sections_are_summed_when_the_ledger_has_them(self):
        report = {"stripped_bytes": 9_000_000, "sections": {"__TEXT,__text": 600, "__DATA,__const": 400}}
        self.assertEqual(part_size.measure(report), 1000)

    def test_planted_kilobyte_of_growth_is_a_difference(self):
        base, head = self.measure(100_000), self.measure(101_024)
        self.assertEqual(len(part_size.compare(base, head)), 1)

    def test_planted_kilobyte_inside_the_page_padding_is_a_difference(self):
        padded = 9_441_968
        base = part_size.measure({"stripped_bytes": padded, "sections": {"__TEXT,__text": 5_000_000}})
        head = part_size.measure({"stripped_bytes": padded, "sections": {"__TEXT,__text": 5_001_024}})
        self.assertEqual(len(part_size.compare(base, head)), 1)

    def test_growth_inside_the_tolerance_and_shrinking_are_no_difference(self):
        self.assertEqual(part_size.compare(1000, 1000 + part_size.TOLERANCE_BYTES), [])
        self.assertEqual(part_size.compare(2000, 1000), [])


if __name__ == "__main__":
    unittest.main()
