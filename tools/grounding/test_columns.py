import unittest

from weavon_grounding.columns import encode, decode


class Columns(unittest.TestCase):
    def test_round_trip(self):
        rows = [dict(id=str(i), address="book#b1", kind="table", text="日本" * i,
                     rows=[["1", ""], ["α", "β"]], score=0.5) for i in range(4)]
        for suffix in [".arrow", ".arrows", ".parquet"]:
            with self.subTest(suffix=suffix):
                data = encode(rows, suffix)
                if suffix == ".parquet":
                    self.assertEqual(data[:4], b"PAR1")
                    self.assertEqual(data[-4:], b"PAR1")
                else:
                    self.assertEqual(data[:4], b"\xff" * 4)
                    self.assertEqual(data[-8:], b"\xff" * 4 + bytes(4))
                self.assertEqual(decode(data), rows)
                for position in (0, len(data) // 2, data.index("日本".encode()), -1):
                    broken = bytearray(data)
                    broken[position] ^= 1
                    with self.assertRaises(ValueError):
                        decode(bytes(broken))
                with self.assertRaises(ValueError):
                    decode(data[:-1])
