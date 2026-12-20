"""First-run recovery for the packaged app. Only the operator's next child inherits the choice."""
from pathlib import Path
import os

# Reserved by this packaged launcher and the native Midtown file locator. No game is started.
MISSING_GAME_FILES = 43

def valid_game_root(folder):
    root = Path(folder)
    return all((root / rel).is_file() for rel in
               ("game/citadel/pak01_dir.vpk", "game/citadel/maps/dl_midtown.vpk"))

def select_game_root():
    from tkinter import filedialog, messagebox
    if not messagebox.askokcancel("Нужны файлы Deadlock",
            "Multiviewer не нашёл файлы карты Midtown. Игра должна быть установлена, но запускать её для реплея не нужно.\n\n"
            "Нажми ОК и выбери папку Deadlock в Steam (ту, внутри которой лежит game). "
            "Путь используется только в этом запуске. Для поиска живого матча по номеру нужен Steam."):
        return None
    while True:
        folder = filedialog.askdirectory(title="Выбери папку Deadlock, содержащую game", mustexist=True)
        if not folder:
            return None
        if valid_game_root(folder):
            return folder
        if not messagebox.askretrycancel("Папка не подходит",
                "В этой папке не найдены файлы Midtown. В Steam: Deadlock → Свойства → Установленные файлы → Обзор."):
            return None

def launch_with_recovery(run, popen, engine, sessions, report, pick=None):
    """Do not probe, delay or launch another process on a healthy start. One retry at most."""
    selected = None
    def child(*args, **kwargs):
        env = dict(kwargs.get("env", os.environ))
        env["DM_TOURNAMENT_LAUNCHER"] = "1"
        if selected is not None:
            env.pop("DEADLOCK_VPK", None)
            env["DEADLOCK_DIR"] = str(selected)
        return popen(*args, **{**kwargs, "env":env})
    def once():
        return run(engine_dir=engine, session_dir=sessions, popen=child,
                   session_closed=report, recover_missing_game=True)
    result = once()
    if result != MISSING_GAME_FILES:
        return result
    selected = (pick if pick is not None else select_game_root)()
    if selected is None:
        return MISSING_GAME_FILES
    result = once()
    if result == MISSING_GAME_FILES:
        from tkinter import messagebox
        messagebox.showerror("Не удалось открыть Midtown",
                             "Файлы карты не удалось прочитать. Проверь установленную игру в Steam, затем запусти Multiviewer снова.")
    return result
