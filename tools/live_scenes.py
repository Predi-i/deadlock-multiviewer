"""Local Scenes trial launcher. No input forwarding, recording or OBS control."""
import io
import ipaddress
import json
import math
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

BASE = Path(__file__).resolve().parent
QUIET = ("offline", "Нет свежего сигнала", 0)
COLORS = dict(switch="#ffc14a", possible="#79d6ff", prepare="#79d6ff",
              hold="#c5dad8", check="#e7e8ef", offline="#acb3bf")
MESSAGES = {
    "Open live match": "Нет выбранного Live-матча",
    "Waiting for SourceTV": "Ждём SourceTV",
    "Waiting for one spectator": "Ждём зрителя в Deadlock",
    "Waiting for hero camera": "Выбери героя в Deadlock",
    "Waiting for playable POV": "Выбери живого героя",
    "POV unconfirmed": "Камера не подтверждена",
    "Camera mismatch": "Проверь камеру",
    "Waiting for game clock": "Ждём часы игры",
    "Clock paused or out of sync": "Пауза или сбой часов",
    "Syncing game clock": "Сверяем часы",
    "Syncing grid": "Синхронизация",
    "Buffering history": "Накапливаем данные",
    "Short lead": "Мало опережения",
    "Incomplete views": "Нет обзора",
    "Incomplete events": "Нет данных о событиях",
    "Paused": "Пауза",
}


def game_copy(row):
    """Two glance fields: observed game POV, then advice. Neither is OBS Program."""
    state, pov, target = row["state"], row.get("pov"), row.get("target")
    def slot(n):
        return type(n) is int and 1 <= n <= 12

    verified = row.get("verified")
    if (not slot(pov) or type(verified) not in (int, float)
            or not math.isfinite(verified) or verified <= 0
            or row.get("confirmed", True) is not True):
        return None
    if state == "hold":
        if target is not None:
            return None
    elif not slot(target) or target == pov:
        return None
    parts = [part.strip() for part in row["text"].split("   ")]
    action, player = parts[:2]
    # The display string is legacy; the numeric fields are authoritative.
    # A partial rewrite/mismatched label must not advertise the wrong target.
    identity = player.partition(" ")[0]
    if identity != f"#{pov if state == 'hold' else target}":
        return None
    if (state, action) == ("hold", "HOLD") and len(parts) == 2:
        return "Камера игры", player
    current = f"Игра #{pov}"
    if (state, action) == ("switch", "SWITCH") and len(parts) == 2:
        return current, f"Переключи на {player}"
    if len(parts) != 3:
        return None
    when = parts[2]
    rough = state == "possible"
    digits = when.removeprefix("~")[:-1]
    if not (when.endswith("s") and when.startswith("~") == rough and digits.isascii() and digits.isdigit()):
        return None
    seconds = when[:-1] + "с"
    if (state, action) == ("possible", "WAIT"):
        return current, f"Возможен {player} · {seconds}"
    if (state, action) == ("prepare", "GET READY"):
        return current, f"Готовь {player} · {seconds}"
    if (state, action) == ("prepare", "HOLD T1"):
        return f"{current}: держи T1", f"Возможен {player} · {seconds}"
    return None


def fit_strip(text, measure, pixels):
    """Shorten only an overflowing hero name; keep verb, camera number and ETA."""
    if measure(text) <= pixels:
        return text
    label, dot, eta = text.partition(" · ")
    prefix, mark, who = label.partition("#")
    number, space, hero = who.partition(" ")
    if not (mark and space and number.isdigit()):
        return text
    basis = prefix + "#" + number
    timing = dot + eta
    for keep in range(len(hero) - 1, 0, -1):
        clipped = basis + " " + hero[:keep].rstrip() + "…" + timing
        if measure(clipped) <= pixels:
            return clipped
    return basis + timing


def latest(path, now=None):
    """Newest complete record only. A stalled producer must never leave a gold cue."""
    try:
        with path.open("rb") as f:
            f.seek(max(0, f.seek(0, 2) - 4096))
            data = f.read()
        if not data.endswith(b"\n"):
            return QUIET
        row = json.loads(data.splitlines()[-1])
        age = (time.time_ns() // 1_000_000 if now is None else now) - row["ms"]
        state = row["state"]
        if not 0 <= age < 600 or state not in COLORS:
            return QUIET
        line = row["text"]
        if state == "check":
            # Never include the match ID in the phone display.
            return state, "Сверь матч на ПК", 600 - age
        if state == "offline":
            return state, MESSAGES.get(line, "Проверь Multiviewer"), 600 - age
        fields = game_copy(row)
        if fields is None:
            return QUIET
        ttl = 600 - age
        if state == "switch":
            remaining = row.get("remaining")
            if type(remaining) not in (int, float) or not 0 < remaining <= 2:
                return QUIET
            ttl = min(ttl, int(1000 * remaining) - age)
            if ttl <= 0:
                return QUIET
        return state, "   ".join(fields), ttl
    except (OSError, ValueError, TypeError, IndexError, KeyError, AttributeError, OverflowError):
        return QUIET


PAGE = """<!doctype html><html lang="ru"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Scenes</title>
<style>
body{background:#10141a;color:#cad3df;font:600 7vmin system-ui;display:grid;place-items:center;
height:100dvh;margin:0;text-align:center}main{max-width:96vw}b{display:block;font-size:12vmin}
small{font-size:4vmin;color:#96a1b0;font-weight:400}
</style><main><small>LIVE SCENES</small><div id="state">Ждём сигнал</div><b></b></main>
<script>
const key=location.hash.slice(1),title=document.querySelector('#state'),nameEl=document.querySelector('b');
let timer;
function clearCue(){title.textContent='Нет свежего сигнала';nameEl.textContent='';title.style.color='#96a1b0';nameEl.style.color=''}
document.addEventListener('visibilitychange',clearCue);
async function update(){
 const ac=new AbortController(),start=performance.now(),abort=setTimeout(()=>ac.abort(),450);
 try{
  const r=await fetch('/cue',{headers:{Authorization:'Bearer '+key},cache:'no-store',signal:ac.signal});
  if(!r.ok)throw Error();
  const [color,text,ttl]=await r.json(),left=ttl-(performance.now()-start);
  if(left<=0||document.hidden)throw Error();
  clearTimeout(timer);timer=setTimeout(clearCue,left);
  const a=text.split('   ');title.textContent=a[0];nameEl.textContent=a[1]||'';
  title.style.color=a[1]?'#cad3df':color;nameEl.style.color=color;
 }catch(e){clearCue()}finally{clearTimeout(abort);setTimeout(update,100)}
}
update();
</script></html>""".encode()


class Handler(BaseHTTPRequestHandler):
    timeout = 2

    def log_message(self, *_):
        pass

    def do_GET(self):
        if self.headers.get("Host") != self.server.authority:
            return self.send_error(403)
        if self.path == "/":
            kind, body = "text/html", PAGE
        elif self.path == "/cue" and secrets.compare_digest(
            self.headers.get("Authorization", "").encode(), self.server.authorization
        ):
            state, line, ttl = latest(self.server.path)
            kind = "application/json"
            body = json.dumps([COLORS[state], line, ttl]).encode()
        else:
            return self.send_error(403)
        self.send_response(200)
        for k, v in [("Content-Type", kind + "; charset=utf-8"), ("Cache-Control", "no-store"),
                     ("Content-Length", str(len(body))), ("Referrer-Policy", "no-referrer"),
                     ("Content-Security-Policy", "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'")]:
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)


def private_lan(address):
    ip = ipaddress.IPv4Address(address)
    return any(ip in ipaddress.ip_network(net) for net in
               ("10.0.0.0/8", "192.168.0.0/16", "172.16.0.0/12"))


def start_server(address, path):
    if address != "127.0.0.1" and not private_lan(address):
        raise ValueError("Укажи адрес домашней сети")
    server = ThreadingHTTPServer((address, 0), Handler)
    server.authority = f"{address}:{server.server_port}"
    server.path = path
    token = secrets.token_urlsafe(24)
    server.authorization = ("Bearer " + token).encode()
    threading.Thread(target=server.serve_forever, kwargs={"poll_interval": .1}, daemon=True).start()
    return server, f"http://{server.authority}/#{token}"


def qr_data(url):
    sys.path.insert(0, str(BASE / "phone_lib"))
    try:
        import segno
    finally:
        sys.path.pop(0)
    image = io.BytesIO()
    segno.make_qr(url).save(image, kind="png", scale=6)
    return image.getvalue()


def local_strip(path, cue, seen_row):
    """Desktop only: once a journal row arrived, stale/missing input stays visibly stale."""
    state, text, ttl = cue
    if not seen_row and ttl <= 0:
        try:
            # Even a row already stale at first paint means the engine did start.
            # A newly created/partially written file is not a report yet.
            with path.open("rb") as stream:
                seen_row = b"\n" in stream.read(4096)
        except OSError:
            pass
    seen_row = seen_row or ttl > 0
    if not seen_row:
        return False, ("offline", "Запускается Multiviewer", "После обновления: несколько минут")
    heading, _, subject = text.partition("   ")
    return True, (state, heading if subject else "LIVE SCENES", subject or heading)


def finish_session(status, path, session_closed, showerror):
    if status is not None and session_closed and path.is_file():
        try:
            session_closed(path)
        except (OSError, ValueError):
            pass  # The private journal is preserved for manual reporting.
    if status not in (None, 0):
        note = ("Есть журнал: " + str(path)) if path.is_file() else "Журнал ещё не был создан."
        showerror("Deadlock Multiviewer", f"Движок завершился с кодом {status}. {note}\n"
                  "Проверь целостность комплекта по инструкции «Начать.txt».")
    return status if status is not None else 0

def launch(*, engine_dir=None, session_dir=None, popen=None, session_closed=None):
    import tkinter as tk
    from tkinter import font as tkfont, messagebox, ttk

    win = tk.Tk()
    win.withdraw()
    win.title("Live Scenes")
    engine_dir = Path(engine_dir) if engine_dir is not None else BASE
    log_dir = Path(session_dir) if session_dir is not None else BASE / "Live Sessions"
    popen = subprocess.Popen if popen is None else popen
    try:
        log_dir.mkdir(exist_ok=True)
        path = log_dir / (time.strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(3) + ".jsonl")
        viewer = popen([str(engine_dir / "Observer Live.exe")], cwd=engine_dir,
                                  creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                                  env=dict(os.environ, DM_LIVE_SCENES_LOG=str(path)))
    except OSError as exc:
        messagebox.showerror("Live Scenes", str(exc))
        win.destroy()
        return 2
    server = None
    pairing = None

    def stop():
        nonlocal server, pairing
        if server:
            server.shutdown()
            server.server_close()
            server = None
        if pairing:
            pairing.destroy()
            pairing = None
        phone.config(text="Телефон")

    def connect():
        nonlocal server, pairing
        if server or pairing:
            stop()
            return
        pairing = tk.Toplevel(win)
        pairing.title("Подсказки на телефоне")
        pairing.attributes("-topmost", True)
        pairing.protocol("WM_DELETE_WINDOW", stop)
        addresses = sorted({a[4][0] for a in socket.getaddrinfo(socket.gethostname(), 0, socket.AF_INET)
                            if private_lan(a[4][0])})
        tk.Label(pairing, justify="left", padx=12, pady=10,
                 text="Телефон и ПК должны быть в одной домашней сети.\n"
                      "Только подсказки, без видео и управления. HTTP без шифрования.\n"
                      "Выбери адрес Wi-Fi или Ethernet на ПК. Не показывай QR в эфире.").pack()
        choice = ttk.Combobox(pairing, values=addresses, state="readonly")
        choice.pack()
        if addresses:
            choice.current(0)
        qr = tk.Label(pairing)
        qr.pack()

        def show():
            nonlocal server
            try:
                server, url = start_server(choice.get(), path)
                qr.image = tk.PhotoImage(data=qr_data(url))
                qr.config(image=qr.image)
            except Exception as exc:
                stop()
                messagebox.showerror("Телефон", str(exc), parent=win)
                return
            choice.config(state="disabled")
            phone.config(text="Откл.")
            enable.config(text="Скрыть QR", command=pairing.withdraw)
            tk.Button(pairing, text="Отключить телефон", command=stop).pack(pady=5)

        enable = tk.Button(pairing, text="Показать QR" if addresses else "Нет адреса домашней сети",
                           state="normal" if addresses else "disabled", command=show)
        enable.pack(pady=8)

    win.overrideredirect(True)
    win.attributes("-topmost", True)
    win.geometry("+18+155")
    win.configure(bg="#111820")
    # Keep both fields in a fixed footprint. Only the instruction gets the
    # switch colour; the observed game camera is never a tally for OBS.
    body = tk.Frame(win, bg="#111820", padx=8, pady=3)
    body.pack(side="left")
    context = tk.Label(body, bg="#111820", fg="#cad3df", font=("Segoe UI", 9),
                       anchor="w", width=33)
    detail = tk.Label(body, bg="#111820", font=("Segoe UI", 12, "bold"),
                      anchor="w", width=33)
    context.pack(fill="x")
    detail.pack(fill="x")
    detail_font = tkfont.Font(root=win, font=detail.cget("font"))
    detail_width = int(detail.cget("width")) * detail_font.measure("0")
    phone = tk.Button(win, text="Телефон", command=connect, bg="#233344", fg="#d7e5ef",
                      relief="flat", padx=7)
    phone.pack(side="right", padx=4)
    win.bind("<ButtonPress-1>", lambda e: setattr(win, "origin", (e.x_root-win.winfo_x(), e.y_root-win.winfo_y())))
    for widget in (body, context, detail):
        widget.bind("<B1-Motion>", lambda e: win.geometry(f"+{max(0,e.x_root-win.origin[0])}+{max(0,e.y_root-win.origin[1])}"))
    win.deiconify()

    previous = None
    seen_row = False

    def update():
        nonlocal previous, seen_row
        if viewer.poll() is not None:
            win.destroy()
            return
        cue = latest(path)
        ttl = cue[2]
        seen_row, display = local_strip(path, cue, seen_row)
        if display != previous:
            state, heading, line = display
            context.config(text=heading)
            detail.config(text=fit_strip(line, detail_font.measure, detail_width), fg=COLORS[state])
            previous = display
        win.after(max(10, min(55, ttl or 55)), update)

    try:
        update()
        win.mainloop()
    finally:
        if server:
            server.shutdown()
            server.server_close()
    return finish_session(viewer.poll(), path, session_closed, messagebox.showerror)


if __name__ == "__main__":
    launch()
