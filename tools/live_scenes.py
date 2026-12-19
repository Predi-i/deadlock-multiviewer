"""Local Scenes trial launcher. No input forwarding, recording or OBS control."""
import io
import ipaddress
import json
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
    "Open live match": "Открой матч в Multiviewer",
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
        if not row.get("verified") or not row.get("pov"):
            return QUIET
        ttl = 600 - age
        if state == "switch":
            ttl = min(ttl, int(1000 * row["remaining"]) - age)
            if ttl <= 0:
                return QUIET
        if state != "hold" and not row.get("target"):
            return QUIET
        label, _, who = line.partition("   ")
        prefix = {"WAIT": "Готовься", "GET READY": "Готовься", "HOLD T1": "Держи T1",
                  "SWITCH": "Переключи", "HOLD": "Сейчас"}[label]
        return state, prefix + "   " + " ".join(who.split()), ttl
    except (OSError, ValueError, TypeError, IndexError, KeyError, AttributeError, OverflowError):
        return QUIET


PAGE = """<!doctype html><html lang="ru"><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Scenes</title>
<style>
body{background:#10141a;color:#cad3df;font:600 7vmin system-ui;display:grid;place-items:center;
height:100dvh;margin:0;text-align:center}main{max-width:96vw}b{display:block;font-size:12vmin}
small{font-size:4vmin;color:#96a1b0;font-weight:400}
</style><main><small>SCENES</small><div id="state">Ждём сигнал</div><b></b></main>
<script>
const key=location.hash.slice(1),title=document.querySelector('#state'),nameEl=document.querySelector('b');
let timer;
function clearCue(){title.textContent='Нет свежего сигнала';nameEl.textContent='';document.body.style.color='#96a1b0'}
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
  document.body.style.color=color;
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


def launch():
    import tkinter as tk
    from tkinter import messagebox, ttk

    win = tk.Tk()
    win.withdraw()
    win.title("Live Scenes")
    log_dir = BASE / "Live Sessions"
    try:
        log_dir.mkdir(exist_ok=True)
        path = log_dir / (time.strftime("%Y%m%d-%H%M%S-") + secrets.token_hex(3) + ".jsonl")
        viewer = subprocess.Popen([str(BASE / "Observer Live.exe")], cwd=BASE,
                                  creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                                  env=dict(os.environ, DM_LIVE_SCENES_LOG=str(path)))
    except OSError as exc:
        messagebox.showerror("Live Scenes", str(exc))
        return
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
    body = tk.Label(win, bg="#111820", font=("Segoe UI", 13, "bold"), anchor="w", width=33,
                    padx=10, pady=5)
    body.pack(side="left")
    phone = tk.Button(win, text="Телефон", command=connect, bg="#233344", fg="#d7e5ef",
                      relief="flat", padx=7)
    phone.pack(side="right", padx=4)
    win.bind("<ButtonPress-1>", lambda e: setattr(win, "origin", (e.x_root-win.winfo_x(), e.y_root-win.winfo_y())))
    body.bind("<B1-Motion>", lambda e: win.geometry(f"+{max(0,e.x_root-win.origin[0])}+{max(0,e.y_root-win.origin[1])}"))
    win.deiconify()

    def update():
        if viewer.poll() is not None:
            win.destroy()
            return
        state, text, ttl = latest(path)
        body.config(text=text if path.exists() else "Запуск Multiviewer…", fg=COLORS[state])
        win.after(max(10, min(55, ttl or 55)), update)

    try:
        update()
        win.mainloop()
    finally:
        if server:
            server.shutdown()
            server.server_close()


if __name__ == "__main__":
    launch()
