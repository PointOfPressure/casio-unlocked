#!/usr/bin/env python3
"""Walks the real window through whole flows against a made-up calculator (no hardware, nothing on the net).

  cargo build --release --features fake-drive --target-dir target/fake
  tools/fake-calc.py target/fake/release/casio-unlocked BUILD OUT

BUILD: a CG100+ build with parts (parts.json, CGOS.g3a, CG*.CGP). OUT: a picture of every screen that asks for a press.
The calculator is a folder with a made-up size, so FAT itself is not tested here; the OS write is only played. It presses the
one red button of a screen, as a person would, ticks subjects and boards on "What do you study?", and at the end compares what is on
the "calculator" with what should be. A download that fails and a copy that breaks off are among them, and calculators with 1.0.2,
whose OS has to be written once more. ONLY=os: just those. ONLY=notes, with HANDS=1: the notes for eActivity. (The 1.0.2 files come from this repository's history.)

HANDS=1, and always on Windows and macOS: no screen is looked at and no mouse moved. The window itself says what it shows and
takes the presses (src/ui_hands.rs), so it runs anywhere and needs nothing but Python; OUT then gets the texts of the screens.
BUILD may be a made-up one (tools/stub-payload.py build DIR), with the made-up old files in it too: that is how GitHub runs it."""
import hashlib, importlib.util, json, os, re, shutil, subprocess, sys, tempfile, time

WIN = sys.platform == "win32"
HANDS = bool(os.environ.get("HANDS")) or not sys.platform.startswith("linux")
if not HANDS:
    from PIL import Image

BIN, BUILD, OUT = map(os.path.abspath, sys.argv[1:4])
ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
STOCK, BIG = 4739072, 15024128    # src/layout.rs
run = lambda *a, **k: subprocess.run(a, check=True, capture_output=True, text=True, **k).stdout
# A name such as people have: a space in it, and letters that aren't English.
T = tempfile.mkdtemp(prefix="cu-fake Zo\u00eb \u0141 ")
os.makedirs(OUT, exist_ok=True)
state, drive = T + "/usb", T + "/calc"
size, procs, bad = BIG, [], []
SUBJECTS, EXTRAS = [], []    # main() fills them from BUILD; EXTRAS: what is ticked by itself
ROWS = []    # every tick of the page, in its order
spec = importlib.util.spec_from_file_location("cgplus_list", ROOT + "/tools/cgplus-list.py")
LISTS = importlib.util.module_from_spec(spec)
spec.loader.exec_module(LISTS)


def plug(s):
    with open(state + ".new", "w", encoding="utf-8") as f:
        f.write(s)
    swap(state + ".new", state)


def swap(new, old):
    """os.replace; on Windows it is refused while the app has the old one open, for a moment."""
    for _ in range(50):
        try:
            return os.replace(new, old)
        except PermissionError:
            time.sleep(0.05)
    os.replace(new, old)


def detach():
    plug("none")


def attach():
    """USB Flash mode with the folder as the storage."""
    plug(f"flash {size} {drive}")


def storage(s, files):
    """A fresh storage of this size holding these files."""
    global size
    detach()
    time.sleep(1.5)
    size = s
    shutil.rmtree(drive, ignore_errors=True)
    os.makedirs(drive)
    for n, d in files.items():
        with open(f"{drive}/{n}", "wb") as f:
            f.write(d)


def read(n):
    try:
        with open(f"{drive}/{n}", "rb") as f:
            return f.read()
    except OSError:
        return None


def check(what, ok):
    print((" ok   " if ok else " FAIL ") + what, flush=True)
    if not ok:
        bad.append(what)


class App:
    def __init__(self, name, cache):
        self.name, self.n = name, 0
        self.dir = f"{T}/{name}"
        os.makedirs(self.dir + "/home/Documents")
        shutil.copy(BIN, self.dir + "/app")
        r, w = os.pipe()
        x = subprocess.Popen(["Xvfb", "-noreset", "-displayfd", str(w), "-screen", "0", "1400x1500x24"], pass_fds=[w], stderr=subprocess.DEVNULL)
        procs.append(x)
        self.env = {**os.environ, "DISPLAY": ":" + os.read(r, 20).decode().strip(), "HOME": self.dir + "/home", "XDG_CACHE_HOME": cache,
                    "CU_FAKE_USB": state, "CU_NO_UPDATE": "1", "VK_ICD_FILENAMES": "/usr/share/vulkan/icd.d/lvp_icd.json"}
        self.env.pop("WAYLAND_DISPLAY", None)
        self.p = subprocess.Popen([self.dir + "/app"], env=self.env, stdout=open(self.dir + "/out", "w"), stderr=subprocess.STDOUT)
        procs.append(self.p)
        self.win = None

    def log(self):
        try:
            return open(self.dir + "/casio-unlocked.log", errors="replace").read()
        except OSError:
            return ""

    def shot(self):
        if self.p.poll() is not None:
            return None
        if not self.win:
            r = subprocess.run(["xdotool", "search", "--name", "Casio Unlocked"], env=self.env, capture_output=True, text=True).stdout.split()
            if not r:
                return None
            self.win = r[0]
            subprocess.run(["xdotool", "mousemove", "--window", self.win, "5", "300"], env=self.env)
        # Without a compositor the window draws only when something moves over it.
        self.k = 11 - getattr(self, "k", 5)
        subprocess.run(["xdotool", "mousemove", "--window", self.win, str(self.k), "300"], env=self.env)
        time.sleep(0.3)
        r = subprocess.run(["timeout", "30", "import", "-window", self.win, self.dir + "/s.png"], env=self.env, capture_output=True)
        return Image.open(self.dir + "/s.png").convert("RGB") if r.returncode == 0 else None

    def button(self, im):
        """The middle of the lit red button: the widest full-red run at least 20 rows high."""
        w, h = im.size
        px = im.load()
        for y in range(120, h - 10, 6):
            x = 0
            while x < w:
                if px[x, y] == (255, 26, 8):
                    e = x
                    while e < w and px[e, y] == (255, 26, 8):
                        e += 1
                    if e - x >= 40 and all(px[x + 7, yy] == (255, 26, 8) for yy in range(y, min(h, y + 20))):
                        return x + 7, y + 10
                    x = e
                x += 1
        return None

    def ticks(self, t=60):
        """The tick boxes of "What do you study?" as {name: (x, y)}: found on the picture, named in the list's order."""
        lit = lambda c: c == (255, 26, 8) or min(c) > 200
        end, last = time.time() + t, None
        self.shot()
        # Taller, so that the whole list shows; the subjects at its top stay where they are.
        size = lambda h: self.win and subprocess.run(["xdotool", "windowsize", self.win, "960", str(h)], env=self.env)
        size(1400)
        while time.time() < end:
            im = self.shot()
            ys, y = [], 90
            # The left edges of the boxes, one under the other.
            while im and y < im.size[1] - 40:
                n = 0
                while lit(im.getpixel((438, y + n))):
                    n += 1
                if 8 <= n <= 20:
                    ys.append((448, y + n // 2))
                y += n + 1
            if len(ys) == len(ROWS) and ys == last:
                im.save(f"{OUT}/{self.name}-all-ticks.png")
                size(760)
                time.sleep(1)
                return dict(zip(ROWS, ys))
            last = ys
            time.sleep(0.5)
        return self.fail("no tick boxes")

    def click(self, x, y):
        subprocess.run(["xdotool", "mousemove", "--window", self.win, str(x), str(y), "click", "1"], env=self.env)
        time.sleep(0.6)

    def keep(self, what):
        self.shot().save(f"{OUT}/{self.name}-{what}.png")

    def second_board(self, at):
        self.click(at[0] + 111, at[1] + 28)

    def subjects(self):
        """The page behind the first screen's "Your subjects", its first quiet button when there's no red one."""
        end = time.time() + 60
        while time.time() < end:
            im = self.shot()
            y = im and next((y for y in range(630, 645) if all(im.getpixel((x, y)) == (0x6e, 0x6e, 0x6e) for x in range(60, 120))), None)
            if y:
                self.n += 1
                im.save(f"{OUT}/{self.name}-{self.n}-current.png")
                return self.click(90, y + 18)
            time.sleep(0.5)
        return self.fail("no button for 'Your subjects'")

    def keys(self, *k):
        """The same without a mouse."""
        subprocess.run(["xdotool", "windowfocus", self.win], env=self.env)
        for i in k:
            subprocess.run(["xdotool", "key", i], env=self.env)
            time.sleep(0.3)

    def press(self, what, t=150, keys=()):
        """Waits for a red button, keeps a picture, presses it (or these keys)."""
        end = time.time() + t
        last = None
        while time.time() < end and self.p.poll() is None:
            im = self.shot()
            b = im and self.button(im)
            if b and b == last:
                self.n += 1
                im.save(f"{OUT}/{self.name}-{self.n}-{what}.png")
                if keys:
                    self.keys(*keys)
                else:
                    subprocess.run(["xdotool", "mousemove", "--window", self.win, str(b[0]), str(b[1]), "click", "1"], env=self.env)
                time.sleep(0.6)
                subprocess.run(["xdotool", "mousemove", "--window", self.win, "5", "300"], env=self.env)
                return True
            last = b
            time.sleep(0.5)
        return self.fail(f"no button for '{what}'")

    def seen(self, what):
        """A picture of the screen with a red button, nothing pressed."""
        end, last = time.time() + 60, None
        while time.time() < end:
            im = self.shot()
            b = im and self.button(im)
            if b and b == last:
                self.n += 1
                return im.save(f"{OUT}/{self.name}-{self.n}-{what}.png")
            last = b
            time.sleep(0.5)
        return self.fail(f"no button on '{what}'")

    def tick_first(self):
        """The first app on Games and apps."""
        self.shot().save(f"{OUT}/{self.name}-games.png")
        self.click(448, 130)

    def wait(self, pat, t=240):
        """Until the app's log has this."""
        end = time.time() + t
        while time.time() < end and self.p.poll() is None:
            if re.search(pat, self.log()):
                return True
            time.sleep(0.4)
        return self.fail(f"the log never said /{pat}/")

    def fail(self, why):
        im = self.shot()
        if im:
            im.save(f"{OUT}/{self.name}-stuck.png")
        check(f"{self.name}: {why}", False)
        print(self.log()[-3000:])
        raise SystemExit

    def end(self):
        time.sleep(1.5)
        self.shot().save(f"{OUT}/{self.name}-{self.n + 1}-end.png")
        self.p.terminate()
        self.p.wait()


class Hands(App):
    """The same presses without a screen: the window tells what it shows and is told what to press."""

    def __init__(self, name, cache):
        self.name, self.n, self.told = name, 0, 0
        self.dir = f"{T}/{name}"
        os.makedirs(self.dir + "/home/Documents")
        os.makedirs(self.dir + "/hands")
        exe = self.dir + ("/app.exe" if WIN else "/app")
        shutil.copy(BIN, exe)
        self.env = {**os.environ, "HOME": self.dir + "/home", "USERPROFILE": self.dir + "/home", "XDG_CACHE_HOME": cache, "LOCALAPPDATA": cache,
                    "CU_FAKE_USB": state, "CU_NO_UPDATE": "1", "CU_HANDS": self.dir + "/hands"}
        if sys.platform.startswith("linux"):
            r, w = os.pipe()
            procs.append(subprocess.Popen(["Xvfb", "-noreset", "-displayfd", str(w), "-screen", "0", "1400x1500x24"], pass_fds=[w], stderr=subprocess.DEVNULL))
            self.env["DISPLAY"] = ":" + os.read(r, 20).decode().strip()
            self.env["VK_ICD_FILENAMES"] = os.environ.get("VK_ICD_FILENAMES", "/usr/share/vulkan/icd.d/lvp_icd.json")
            self.env.pop("WAYLAND_DISPLAY", None)
        self.p = subprocess.Popen([*RUNNER, exe], env=self.env, stdout=open(self.dir + "/out", "w"), stderr=subprocess.STDOUT)
        procs.append(self.p)

    def now(self):
        """What the window shows: its size, the last thing it did, and [(kind, x, y, name)]."""
        out = {"done": 0, "missed": 0, "size": (0, 0, 0), "frames": 0, "helped": 0, "shown": []}
        try:
            with open(self.dir + "/hands/now", encoding="utf-8") as f:
                lines = f.read().split("\n")
        except OSError:
            return out
        for k, *v in (ln.split(" ", 3) for ln in lines if ln):
            if k == "size":
                out[k] = tuple(map(float, v))
            elif k in ("done", "missed", "frames", "helped"):
                out[k] = int(v[0])
            else:
                out["shown"].append((k, int(v[0]), int(v[1]), v[2]))
        return out

    def do(self, verb, what="", may_miss=False):
        """False: that button had gone by then (only where the caller looks again)."""
        self.told += 1
        with open(self.dir + "/hands/do.new", "w", encoding="utf-8") as f:
            f.write(f"{self.told} {verb} {what}")
        swap(self.dir + "/hands/do.new", self.dir + "/hands/do")
        end = time.time() + 60
        while time.time() < end and self.p.poll() is None:
            now = self.now()
            if now["done"] >= self.told:
                if now["missed"] == self.told:
                    if not may_miss:
                        self.fail(f"no '{what}' to press")
                    return False
                time.sleep(0.3)
                return True
            time.sleep(0.05)
        self.fail(f"the window didn't take '{verb} {what}'")

    def lit(self, kind="main"):
        """The names of these on screen that can be pressed: a dimmed one is followed by a mark in the same place."""
        s = self.now()["shown"]
        off = {(x, y) for k, x, y, _ in s if k == "dim"}
        return [n for k, x, y, n in s if k == kind and (x, y) not in off]

    def shot(self):
        return None

    def keep(self, what):
        self.note(what)

    def note(self, what):
        self.n += 1
        with open(f"{OUT}/{self.name}-{self.n}-{what}.txt", "w", encoding="utf-8") as f:
            f.write(repr(self.now()))

    def until(self, get, what, t=150):
        """The same answer twice in a row, or it's a failure."""
        end, last = time.time() + t, None
        while time.time() < end and self.p.poll() is None:
            v = get()
            if v and v == last:
                return v
            last = v
            time.sleep(0.4)
        return self.fail(what)

    def press(self, what, t=150, keys=()):
        b = self.until(self.lit, f"no button for '{what}'", t)
        self.note(what)
        if keys:
            self.keys(*keys)
        else:
            # The screen may have changed since it was read: then its button is looked for again.
            while not self.do("press", b[0], may_miss=True):
                b = self.until(self.lit, f"no button for '{what}'", t)
        return True

    def seen(self, what):
        self.until(self.lit, f"no button on '{what}'", 60)
        self.note(what)

    def ticks(self, t=60):
        rows = self.until(lambda: [n for n in self.lit("row") if n.startswith("row-")], "no tick boxes", t)
        if len(rows) != len(ROWS):
            self.fail(f"{len(rows)} tick boxes, not {len(ROWS)}: {rows}")
        return {name: ("press", r) for name, r in zip(ROWS, rows)}

    def second_board(self, at):
        subject = at[1].removeprefix("row-")
        self.do("press", [n for n in self.lit("word") if n.startswith(f"board-{subject}-")][1])

    def click(self, verb, what):
        self.do(verb, what)

    def subjects(self):
        self.until(lambda: "parts" in self.lit("quiet"), "no button for 'Your subjects'", 60)
        self.note("current")
        self.do("press", "parts")

    def keys(self, *k):
        for i in k:
            self.do("key", {"Return": "enter"}.get(i, i.lower()))

    def tick_first(self):
        self.do("press", self.until(lambda: self.lit("row"), "no apps")[0])

    def fail(self, why):
        check(f"{self.name}: {why}", False)
        print(self.now())
        print(self.log()[-3000:])
        with open(self.dir + "/out", errors="replace") as f:
            print(f.read()[-3000:], "exit code", self.p.poll())
        raise SystemExit

    def end(self):
        time.sleep(1.5)
        self.note("end")
        if self.p.poll() is not None:
            self.fail("the app ended by itself")
        self.p.terminate()
        self.p.wait()


# (another program that has to start the app: wine)
RUNNER = os.environ.get("RUNNER", "").split()


def window(cache):
    """It opens, draws and has a size, at 100 and at 150 %."""
    print("the window at 100 and 150 %")
    detach()
    for scale in (1, 1.5):
        if sys.platform.startswith("linux"):
            os.environ["GPUI_X11_SCALE_FACTOR"] = str(scale)
        a = Hands(f"window-{int(scale * 100)}", cache)
        size = a.until(lambda: a.now()["size"][0] and a.now()["size"], "no window", 120)
        if scale != 1 and WIN:
            a.do("dpi", str(int(96 * scale)))
            time.sleep(2)
            size = a.now()["size"]
        frames = a.now()["frames"]
        a.do("press", "more")
        rows = a.until(lambda: a.lit("row"), "nothing on 'Games and more'")
        a.do("key", "escape")
        a.until(lambda: "more" in a.lit("quiet"), "Esc doesn't go back")
        ok = 700 <= size[0] <= 2000 and 440 <= size[1] <= 1500 and len(rows) == 7 and a.now()["frames"] > frames
        if WIN and a.now()["helped"]:
            print("      note: Windows didn't ask for every frame:", a.now()["helped"], "of", a.now()["frames"], "were drawn by the test")
        # A Mac draws at its own display's scale.
        check(f"window: {size[0]:.0f} x {size[1]:.0f} at {size[2] * 100:.0f} %, draws, takes the mouse and the keyboard", ok and (size[2] == scale or sys.platform == "darwin"))
        a.end()
    os.environ.pop("GPUI_X11_SCALE_FACTOR", None)


def v102(name):
    """A file of the 1.0.2 release."""
    if os.path.isdir(BUILD + "/old"):
        with open(f"{BUILD}/old/{'mpm.bin' if name == 'menu-876.bin' else name}", "rb") as f:
            return f.read()
    d = subprocess.run(["git", "-C", ROOT, "show", f"84e4d37:payload/{name}.zst"], check=True, capture_output=True).stdout
    return subprocess.run(["zstd", "-dqc"], input=d, check=True, capture_output=True).stdout


Use = Hands if HANDS else App


def old_os():
    """Calculators whose loader came with the OS from before 2.0.0."""
    was = v102("menu-876.bin")
    check("old OS: the 1.0.2 loader isn't this app's", was != loader and len(was) > 8000)
    said = lambda a: "home: NeedsOs" in a.log()
    is_old = lambda core: read("mpm.bin") == was and read("CGOS.g3a") == core and kept()

    print("1.0.2 with 15 MB: the OS once more, the files stay")
    giac = v102("CGOS-giac.g3a")
    storage(BIG, {**mine, "mpm.bin": was, "CGOS.g3a": giac})
    attach()
    a = Use("os-big", cache)
    a.press("update")
    a.press("subjects")
    time.sleep(4)
    a.keep("3-to-os-update")
    check("os-big: said on the first screen, and nothing is written by then", said(a) and is_old(giac) and "playing" not in a.log())
    detach()
    time.sleep(3)
    plug("os")
    a.press("write")
    a.wait("fake calculator: playing")
    time.sleep(8)
    detach()
    time.sleep(3)
    attach()
    a.wait("copy done, ejected|every file read back")
    a.end()
    detach()
    check("os-big: CG100+ and the new loader are on it", whole("maths", *EXTRAS) and read("mpm.bin") == loader)
    check("os-big: the person's files are untouched", kept())

    print("the same calculator again")
    time.sleep(2)
    attach()
    a = Use("os-again", cache)
    a.subjects()
    check("os-again: up to date, the OS isn't asked for", "home: Current" in a.log() and not said(a))
    a.end()
    detach()

    print("1.0.2 with 4.7 MB: 15 MB, and the files (the old loader too) go back before the copy")
    storage(STOCK, {**mine, "mpm.bin": was, "CGOS.g3a": old})
    attach()
    a = Use("os-small", cache)
    a.press("update")
    a.press("subjects")
    a.wait("files saved:")
    check("os-small: said on the first screen, and nothing is written by then", said(a) and is_old(old) and "playing" not in a.log())
    time.sleep(3)
    detach()
    time.sleep(3)
    plug("os")
    a.press("write")
    a.wait("fake calculator: playing")
    time.sleep(8)
    storage(BIG, {})
    time.sleep(3)
    attach()
    a.wait("copy done, ejected|every file read back")
    a.end()
    detach()
    check("os-small: CG100+ and the new loader are on it, the files are back", whole("maths", *EXTRAS) and read("mpm.bin") == loader and kept())

    print("1.0.2, and its owner says no, but takes a game")
    storage(BIG, {**mine, "mpm.bin": was, "CGOS.g3a": giac})
    attach()
    a = Use("os-no", cache)
    a.seen("no")
    a.keys("Tab", "Tab", "Return")    # Update, Games and more
    time.sleep(2)
    a.keys("Tab", "Tab", "Tab", "Return")    # Back, CG100+, Games and apps
    time.sleep(3)
    a.tick_first()
    a.press("copy")
    a.wait("copy done, ejected|every file read back")
    a.end()
    detach()
    new = set(os.listdir(drive)) - {*mine, "mpm.bin", "CGOS.g3a"}
    check(f"os-no: the game is there ({' '.join(sorted(new))}), CG100+ and its loader are as they were", bool(new) and is_old(giac))

    print("1.0.2's add-in menu without CG100+ (what a model 875 has)")
    storage(STOCK, {**mine, "mpm.bin": was})
    attach()
    a = Use("os-menu", cache)
    a.seen("menu")
    check("os-menu: said on the first screen", said(a))
    a.end()
    detach()


def main():
    global whole, told, mine, kept, loader, old, cache, BUILD
    detach()
    # The app may hold this very build, and then it fetches nothing: a last byte changed in every part makes them other files.
    shutil.copytree(BUILD, T + "/build")
    BUILD = T + "/build"
    pj = json.load(open(BUILD + "/parts.json", encoding="utf-8"))
    for p in pj["parts"]:
        with open(f"{BUILD}/{p['file']}", "r+b") as f:
            d = f.read()
            f.seek(-1, 2)
            f.write(bytes([d[-1] ^ 1]))
        p["sha256"] = hashlib.sha256(d[:-1] + bytes([d[-1] ^ 1])).hexdigest()
    json.dump(pj, open(BUILD + "/parts.json", "w"))
    pj = json.load(open(BUILD + "/parts.json"))
    files = {c["file"]: open(f"{BUILD}/{c['file']}", "rb").read() for c in [pj["core"], *pj["parts"]]}
    # What the net would give, put where the app keeps it: the list and the files by their SHA-256.
    rel, cache = T + "/rel", T + "/cache"
    run(sys.executable, ROOT + "/tools/cgplus-list.py", "release", BUILD, rel, "https://example.invalid", "2026-12-24", "One new thing.", "Another new thing.")
    if os.path.isdir(BUILD + "/old"):
        # The app knows its own old loaders by heart; a made-up one has to be named.
        with open(rel + "/cgplus.json", encoding="utf-8") as f:
            d = json.load(f)
        d["loader"]["replaces"] = [hashlib.sha256(v102("menu-876.bin")).hexdigest()]
        with open(rel + "/cgplus.json", "w", encoding="utf-8") as f:
            json.dump(d, f)
    kept_in = cache + ("/Casio Unlocked" if WIN else "/casio-unlocked")
    os.makedirs(kept_in)
    shutil.copy(rel + "/cgplus.json", kept_in + "/cgplus.json")
    for f in os.listdir(rel):
        d = open(f"{rel}/{f}", "rb").read()
        if f != "cgplus.json":
            shutil.copy(f"{rel}/{f}", f"{kept_in}/{hashlib.sha256(d).hexdigest()}")
    # As the page has them: a subject once, then what is no subject's.
    SUBJECTS[:] = dict.fromkeys(p["subject"] for p in pj["parts"] if p.get("subject"))
    # The list has the last word: giac belongs to a subject there, and what is ticked by itself is said there.
    with open(rel + "/cgplus.json", encoding="utf-8") as f:
        said = {q["files"][0]["name"]: q for q in json.load(f)["parts"]}
    pj["parts"].sort(key=lambda p: list(said).index(p["file"]))
    for p in pj["parts"]:
        p["required"] = LISTS.required(p)
        p["subject"], p["default"] = said[p["file"]].get("subject"), said[p["file"]]["on"]
        if not p["default"]:
            p.pop("storage", None)
    free = [p for p in pj["parts"] if not p.get("subject") and not p["required"]]
    ROWS[:] = [*SUBJECTS, *(p["file"] for p in free)]
    EXTRAS[:] = [p["file"] for p in free if p["default"] or "storage" in p]

    def should(*ticked):
        """The files for these ticks, with what they need."""
        names = {pj["core"]["file"]} | {p["file"] for p in pj["parts"] if p["required"] or p.get("subject") in ticked or p["file"] in ticked}
        while more := {n for p in pj["parts"] if p["file"] in names for n in p["needs"]} - names:
            names |= more
        return names

    def whole(*ticked):
        have = {n for n in os.listdir(drive) if n.endswith(".CGP") or n == "CGOS.g3a"}
        return have == should(*ticked) and all(read(n) == files[n] for n in have) and b"done" in (read("CGPLUS.INF") or b"")

    told = lambda *lines: read("CGSUBJ.TXT") == "\r\n".join(["CG100+ subjects 1", *lines, ""]).encode()
    mine = {"NOTES.TXT": b"my notes\n" * 900, "PIC.G3P": os.urandom(70000), "CG100P.CFG": os.urandom(412)}
    kept = lambda: all(read(n) == d for n, d in mine.items())
    if os.path.isdir(BUILD + "/old"):
        with open(BUILD + "/mpm.bin", "rb") as f:
            loader = f.read()
    else:
        loader = subprocess.run(["zstd", "-dqc", ROOT + "/payload/menu-876.bin.zst"], capture_output=True).stdout
    old = v102("CGOS.g3a")
    def notes():
        """Games and apps: a subject of the notes brings eActivity; a page changed on the calculator stays and is named."""
        print("the notes for eActivity, twice")
        storage(BIG, {**mine, "mpm.bin": loader, "CGOS.g3a": files["CGOS.g3a"]})
        own = b"my own page"
        for go in ("notes", "notes-again"):
            attach()
            a = Hands(go, cache)
            a.until(lambda: "more" in a.lit("quiet"), "no button for 'Games and more'", 20)
            a.do("press", "more")
            a.until(lambda: "q-games" in a.lit("row"), "no 'Games and apps'", 20)
            a.do("press", "q-games")
            a.until(lambda: "notes" in a.lit("row"), "no notes on 'Games and apps'", 20)
            # By keys: the rows are below the window's edge. The press on "Games and apps" left them on the second.
            rows = a.lit("row")
            a.keys(*["Tab"] * (rows.index("notes") - rows.index("badapple")), "Return")
            for n in a.until(lambda: [n for n in a.lit("row") if n.startswith("notes-")], "no subjects", 20):
                a.keys("Tab", *["Return"] * (n != "notes-CHEM"))
            a.press("copy")
            a.wait("copy done, ejected")
            a.end()
            detach()
            there = sorted(os.listdir(drive + "/EACT"))
            name = next(n for n in sorted(os.listdir(drive + "/EACT/CHEM")) if n.startswith("01"))
            if go == "notes":
                check(f"notes: Chemistry is there and nothing else ({' '.join(there)}), and eActivity", there == ["CHEM"] and bool(read("EACT.g3a")) and bool(read("CGNOTES.INF")))
                with open(f"{drive}/EACT/CHEM/{name}", "wb") as f:
                    f.write(own)
            else:
                check("notes: the changed page stayed, and the app says so", read("EACT/CHEM/" + name) == own and "notes: 0 files copied, 1 pages left as they are" in a.log())
        check("notes: the person's files are untouched", kept())

    if os.environ.get("ONLY") == "os":
        return old_os()
    if os.environ.get("ONLY") == "notes":
        return notes()
    if HANDS:
        window(cache)
        notes()

    print("first install, stock calculator, 4.7 MB")
    storage(STOCK, mine)
    attach()
    a = Use("first", cache)
    a.press("get")
    at = a.ticks()
    a.click(*at["physics"])
    a.second_board(at["maths"])
    a.press("subjects")
    a.wait("files saved:")
    time.sleep(4)
    a.keep("3-to-os-update")
    detach()
    time.sleep(3)
    plug("os")
    a.press("write")
    a.wait("fake calculator: playing")
    time.sleep(8)
    a.keep("5-written")
    storage(BIG, {})
    time.sleep(3)
    attach()
    a.wait("copy done, ejected|every file read back")
    a.end()
    detach()
    check("first: what was ticked and the loader are on it, marked done", whole("maths", "physics", *EXTRAS) and read("mpm.bin") == loader)
    check("first: CG100+ is told the subjects and the board", told("maths=edexcel", "physics"))
    check("first: the person's files are back", kept())
    if os.environ.get("KEEP"):
        shutil.copytree(drive, os.environ["KEEP"])

    print("other subjects, later")
    os.remove(drive + "/CGSUBJ.TXT")    # CG100+ has read it
    attach()
    a = Use("later", cache)
    a.subjects()
    at = a.ticks()
    a.click(*at["physics"])
    a.click(*at["chemistry"])
    a.press("save")
    a.wait("copy done, ejected|every file read back")
    a.end()
    detach()
    check("later: Physics is off it, Chemistry on", whole("maths", "chemistry", *EXTRAS))
    check("later: CG100+ is told, the board stays", told("maths=edexcel", "chemistry"))
    check("later: the person's files are untouched", kept())

    print("update from an old CG100+")
    storage(BIG, {**mine, "mpm.bin": loader, "CGOS.g3a": old})
    attach()
    a = Use("update", cache)
    a.press("update")
    a.press("subjects")
    a.wait("copy done, ejected|every file read back")
    a.end()
    detach()
    check("update: whole and marked done", whole("maths", *EXTRAS))
    check("update: just pressing on takes A-level Maths with AQA", told("maths=aqa"))
    check("update: the person's files are untouched", kept())

    print("a cut-off update")
    cut = {n: files[n] for n in should("maths", *EXTRAS) if n != EXTRAS[0]}
    cut["CGOS.g3a"] = files["CGOS.g3a"][:500000]
    storage(BIG, {**mine, **cut, "mpm.bin": loader, "CGNEW01.TMP": b"x" * 9000, "CGPLUS.INF": (read("CGPLUS.INF") or b"").replace(b"done", b"writing")})
    attach()
    a = Use("cut", cache)
    a.press("repair")
    a.wait("copy done, ejected|every file read back")
    a.end()
    detach()
    check("cut: one press mended it", whole("maths", *EXTRAS) and read("CGNEW01.TMP") is None)
    check("cut: the person's files are untouched", kept())

    print("a download that fails, then doesn't")
    storage(BIG, {**mine, "mpm.bin": loader, "CGOS.g3a": old})
    attach()
    part = f"{kept_in}/{hashlib.sha256(files[EXTRAS[0]]).hexdigest()}"
    os.rename(part, part + ".away")
    a = Use("nonet", cache)
    a.press("update")
    a.press("subjects")
    time.sleep(3)
    check("nonet: nothing on the calculator has changed", read("CGOS.g3a") == old and kept())
    os.rename(part + ".away", part)
    a.press("again")
    a.wait("copy done, ejected|every file read back")
    a.end()
    detach()
    check("nonet: Try again carried on", whole("maths", *EXTRAS))

    print("a copy that breaks off, mended from the keyboard")
    storage(BIG, {**mine, "mpm.bin": loader, "CGOS.g3a": old})
    os.makedirs(f"{drive}/{EXTRAS[0]}/x")    # a folder where a file should go: the copy stops there
    attach()
    a = Use("stopped", cache)
    a.press("update")
    a.press("subjects")
    a.wait("copy failed, shown: The copy stopped")
    shutil.rmtree(f"{drive}/{EXTRAS[0]}")
    a.press("ok", keys=("Tab", "Tab", "Tab", "Tab", "Return"))    # Get help, Show log, More, then OK
    detach()
    time.sleep(2)
    attach()
    a.press("mend", keys=("Tab", "Return"))
    a.wait("copy done, ejected|every file read back")
    a.end()
    detach()
    check("stopped: the next press put it right", whole("maths", *EXTRAS))
    check("stopped: the person's files are untouched", kept())

    old_os()


try:
    main()
except SystemExit:
    pass
finally:
    for p in procs[::-1]:
        if p.poll() is None:
            p.terminate()
            p.wait()
    detach()
    shutil.rmtree(T, ignore_errors=True)
print("FAKE CALCULATOR " + ("FAILED: " + "; ".join(bad) if bad else "PASSED"))
sys.exit(bool(bad))
