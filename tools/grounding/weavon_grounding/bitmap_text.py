from .pdf import Raster


GLYPHS = {
    "A": "ehhvhhh", "B": "uhhuhhu", "C": "fgggggf", "D": "uhhhhhu", "E": "vgguggv",
    "F": "vgguggg", "G": "fggnhhf", "H": "hhhvhhh", "I": "e44444e", "J": "71111he",
    "K": "hikokih", "L": "ggggggv", "M": "hrrlhhh", "N": "hppnjjh", "O": "ehhhhhe",
    "P": "uhhuggg", "Q": "ehhhlid", "R": "uhhukih", "S": "fgge11u", "T": "v444444",
    "U": "hhhhhhe", "V": "hhhhha4", "W": "hhhllla", "X": "hha4ahh", "Y": "hha4444",
    "Z": "v1248gv", "0": "ehjlphe", "1": "4c4444e", "2": "eh1248v", "3": "u11e11u",
    "4": "26aiv22", "5": "vggu11u", "6": "egguhhe", "7": "v122444", "8": "ehhehhe",
    "9": "ehhf11e", " ": "0000000", ".": "0000066", ",": "0000064", ":": "0600060",
    "-": "000v000", "/": "01248g0", "#": "aavava0", "(": "2488842", ")": "8422248",
    "?": "eh12404", "|": "4444444", "'": "4400000", '"': "aa00000", "!": "4444404",
    "%": "op248j3", "+": "004v400", "$": "4fke5u4", "=": "00v0v00", "_": "000000v",
}


def render(lines):
    width, height = 1224, 1584
    image = bytearray(b"\xff" * (width * height * 3))
    for x, y, size, text in lines:
        for i, char in enumerate(text):
            left = round(2 * x + 1.2 * size * i)
            for j, bits in enumerate(GLYPHS.get(char.upper(), GLYPHS["?"])):
                mask = int(bits, 32)
                for k in range(5):
                    if mask & (16 >> k):
                        start = left + round(k * size / 5)
                        pixels = round((k + 1) * size / 5) - round(k * size / 5)
                        for line in range(round(j * size / 5), round((j + 1) * size / 5)):
                            pos = ((round(2 * y + size * .6) + line) * width + start) * 3
                            image[pos:pos + pixels * 3] = b"\x17\x29\x40" * pixels
    return Raster(width, height, bytes(image))
