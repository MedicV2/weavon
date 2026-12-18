from dataclasses import dataclass
import zlib


@dataclass(frozen=True)
class Raster:
    width: int
    height: int
    rgb: bytes

    def png(self):
        from struct import pack

        def chunk(tag, data):
            return pack(">I", len(data)) + tag + data + pack(">I", zlib.crc32(tag + data))

        stride = self.width * 3
        pixels = b"".join(b"\0" + self.rgb[i:i + stride] for i in range(0, len(self.rgb), stride))
        header = pack(">IIBBBBB", self.width, self.height, 8, 2, 0, 0, 0)
        return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
                + chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))

    def crop(self, bounds):
        x0, y0, x1, y1 = bounds
        rows = (self.rgb[3 * (y * self.width + x0):3 * (y * self.width + x1)]
                for y in range(y0, y1))
        return Raster(x1 - x0, y1 - y0, b"".join(rows))


def text(x, y, size, value):
    literal = value.encode("ascii", "backslashreplace").decode()
    literal = literal.replace("\\", "\\\\").replace("(", "\\(").replace(")", "\\)")
    return f"BT /F {size} Tf {x} {y} Td ({literal}) Tj ET\n"


def document(pages, description=None):
    objects = [b"<< /Type /Catalog /Pages 2 0 R >>", None,
               b"<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>"]
    refs = []

    def stream(data, attrs=""):
        objects.append(f"<< {attrs} /Length {len(data)} >>\nstream\n".encode()
                       + data + b"\nendstream")
        return len(objects)

    for width, height, drawing, background in pages:
        resources = "/Font << /F 3 0 R >>"
        if background:
            image = stream(zlib.compress(background.rgb),
                           f"/Type /XObject /Subtype /Image /Width {background.width} "
                           f"/Height {background.height} /ColorSpace /DeviceRGB "
                           "/BitsPerComponent 8 /Filter /FlateDecode")
            resources += f" /XObject << /Im {image} 0 R >>"
        content = stream(drawing.encode("ascii"))
        objects.append(f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width} {height}] "
                       f"/Resources << {resources} >> /Contents {content} 0 R >>".encode())
        refs.append(f"{len(objects)} 0 R")
    objects[1] = f"<< /Type /Pages /Count {len(refs)} /Kids [{' '.join(refs)}] >>".encode()

    data = bytearray(b"%PDF-1.7\n%\xe2\xe3\xcf\xd3\n")
    if description:
        data.extend(f"%weavon {description}\n".encode("ascii"))
    index = [b"0000000000 65535 f \n"]
    for i, obj in enumerate(objects, 1):
        index.append(f"{len(data):010} 00000 n \n".encode())
        data.extend(f"{i} 0 obj\n".encode() + obj + b"\nendobj\n")
    start = len(data)
    data.extend(f"xref\n0 {len(index)}\n".encode() + b"".join(index))
    data.extend(f"trailer\n<< /Size {len(index)} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n".encode())
    return bytes(data)
