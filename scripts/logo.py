"""the logo alpha as ascii art. usage: logo.py <png> <cols> <rows>"""
import sys
from PIL import Image
path, cols, rows = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
a = Image.open(path).convert('RGBA').getchannel('A')
a = a.crop(a.point(lambda v: 255 if v > 128 else 0).getbbox()).resize((cols, rows), Image.BOX)
ramp = " .:-=+*#%@"
for y in range(rows):
    line = "".join(ramp[min(9, a.getpixel((x, y)) * 10 // 256)] for x in range(cols))
    print(line.rstrip())
