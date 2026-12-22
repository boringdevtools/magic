"""usage: shot.py out.png cols rows cwd path KEY...
KEY: '~0.5' sleeps, 'L:text' = literal text, else a tmux key name."""
import html, os, re, subprocess as sp, sys, tempfile, time, unicodedata

out, cols, rows, cwd, path, *keys = sys.argv[1:]
W, H = int(cols), int(rows)
sock = "vvshot%d" % os.getpid()
VV = os.environ.get("VV", "vv")


def t(*a):
    return sp.run(["tmux", "-L", sock, *a], capture_output=True, text=True)


state = os.environ.get("STATE") or tempfile.mkdtemp()
theme = os.environ.get("CASCIVO_THEME", "")
t("-f", "/dev/null", "new-session", "-d", "-s", "x", "-x", cols, "-y", rows, "-c", cwd,
  f"env XDG_STATE_HOME={state} TERM=tmux-256color COLORTERM=truecolor CASCIVO_THEME={theme} {VV} {path}")
t("set", "-g", "status", "off")
time.sleep(1.2)
for k in keys:
    if k[0] == "~":
        time.sleep(float(k[1:]))
    elif k.startswith("L:"):
        t("send-keys", "-l", k[2:])
    else:
        t("send-keys", k)
    time.sleep(0.12)
time.sleep(0.6)
txt = t("capture-pane", "-p", "-e", "-N").stdout.split("\n")[:H]
cx, cy, cv = t("display", "-p", "#{cursor_x} #{cursor_y} #{cursor_flag}").stdout.split()
t("kill-server")

BG, FG = os.environ.get("BG", "#0b0d10"), os.environ.get("FG", "#e6e8eb")
B = ["#1c1f24", "#e5534b", "#57ab5a", "#c69026", "#539bf5", "#b083f0", "#39c5cf", "#adbac7",
     "#636e7b", "#ff938a", "#6bc46d", "#daaa3f", "#6cb6ff", "#dcbdfb", "#56d4dd", "#ffffff"]


def pal(n):
    if n < 16:
        return B[n]
    if n < 232:
        n -= 16
        f = lambda v: 0 if v == 0 else 55 + 40 * v
        return "#%02x%02x%02x" % (f(n // 36), f(n // 6 % 6), f(n % 6))
    return "#%02x%02x%02x" % ((8 + 10 * (n - 232),) * 3)


ZERO = dict(fg=None, bg=None, b=0, d=0, u=0, r=0, i=0)
cells, a = [], dict(ZERO)


def sgr(p):
    global a
    i = 0
    while i < len(p):
        c = p[i]
        if c == 0:
            a = dict(ZERO)
        elif c in (1, 2, 3, 4, 7):
            a[{1: "b", 2: "d", 3: "i", 4: "u", 7: "r"}[c]] = 1
        elif c == 22:
            a["b"] = a["d"] = 0
        elif c in (23, 24, 27):
            a[{23: "i", 24: "u", 27: "r"}[c]] = 0
        elif 30 <= c < 38:
            a["fg"] = B[c - 30]
        elif 90 <= c < 98:
            a["fg"] = B[c - 82]
        elif 40 <= c < 48:
            a["bg"] = B[c - 40]
        elif 100 <= c < 108:
            a["bg"] = B[c - 92]
        elif c == 39:
            a["fg"] = None
        elif c == 49:
            a["bg"] = None
        elif c in (38, 48):
            k = "fg" if c == 38 else "bg"
            if p[i + 1] == 2:
                a[k] = "#%02x%02x%02x" % tuple(p[i + 2:i + 5])
                i += 4
            else:
                a[k] = pal(p[i + 2])
                i += 2
        i += 1


for y, line in enumerate(txt):
    x = 0
    for m in re.finditer(r"\x1b\[([\d;:]*)m|\x1b[()].|\x0e|\x0f|(.)", line):
        if m.group(2) is None:
            if m.group(1) is not None:
                sgr([int(v or 0) for v in re.split("[;:]", m.group(1))])
            continue
        ch = m.group(2)
        w = 2 if unicodedata.east_asian_width(ch) in "WF" else 1
        f, g = a["fg"] or FG, a["bg"]
        if a["r"]:
            f, g = (g or BG), f
        if cv == "1" and (x, y) == (int(cx), int(cy)):
            f, g = BG, FG
        cells.append((x, y, w, ch, f, g, a["b"], a["d"], a["u"]))
        x += w

CW, CH = 9, 20
h = ""
for x, y, w, c, f, g, b, d, u in cells:
    if c == " " and not g and not u:
        continue
    st = f"left:{x*CW}px;top:{y*CH}px;width:{w*CW}px;color:{f};"
    st += f"background:{g};" if g else ""
    st += "font-weight:700;" if b else ""
    st += "opacity:.6;" if d else ""
    st += "text-decoration:underline;" if u else ""
    h += f'<i style="{st}">{html.escape(c)}</i>'
page = os.path.abspath(out) + ".html"
open(page, "w").write(
    f"<meta charset=utf8><style>body{{margin:0;background:{BG}}}"
    f"#t{{position:relative;margin:12px;width:{W*CW}px;height:{H*CH}px;"
    f'font:15px/{CH}px "DejaVu Sans Mono",monospace;white-space:pre}}'
    f"i{{position:absolute;height:{CH}px;font-style:normal}}</style><div id=t>{h}</div>")
js = (
    "const {chromium}=require('playwright');(async()=>{const b=await chromium.launch();"
    f"const p=await b.newPage({{viewport:{{width:{W*CW+24},height:{H*CH+24}}},"
    f"deviceScaleFactor:{os.environ.get('SCALE', '1')}}});"
    f"await p.goto('file://{page}');await p.screenshot({{path:'{os.path.abspath(out)}'}});"
    "await b.close()})()")
r = sp.run(["node", "-e", js], capture_output=True, text=True)
print(out, r.stderr[:300])
os.remove(page)
